//! CR-005-P1B-005 integration tests:
//! - CR5-02: scope_id=None, memory_id=Some(...) direct authorized-record retrieval
//! - CR5-04: internal temp-file recovery under exclusive catalog lock
//! - CR5-01: real HTTP MCP rejection for restricted token omitting scope_id

use memlib2ai_core::mla::config::MlaConfig;
use memlib2ai_core::mla::http::serve_http_with_tokens;
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, SourceStore};
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_cr5_int_{}_{}_{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn auth_for(scopes: &[&str]) -> AuthContext {
    AuthContext {
        subject: format!("sub-{}", scopes.join(",")),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: scopes.iter().map(|s| s.to_string()).collect(),
    }
}

fn http_mcp_call(addr: &str, token: &str, id: u64, method: &str, params: Value) -> Value {
    let body = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params
    })
    .to_string();
    let req = format!(
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = TcpStream::connect(addr).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    stream.write_all(req.as_bytes()).unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).unwrap();
    let (_, json_body) = resp.split_once("\r\n\r\n").expect("http response body");
    serde_json::from_str(json_body).expect("valid json-rpc response")
}

#[test]
fn cr5_02_unscoped_explicit_memory_id_opens_directly_from_record() {
    let root = temp_dir("cr5_02");
    let store = SourceStore::open(&root);
    let body = "# Unscoped Explicit\n\n## Prompt:\n\nexplicit memory id without scope\n";
    let sha = sha256_hex(body.as_bytes());
    let auth_sha = auth_for(&[&sha]);

    let reg = dispatch_tool(
        &store,
        &auth_sha,
        "mla_register",
        json!({"path": "u/exp.md", "content_utf8": body, "memory_id": "explicit-unscoped", "storage_mode": "legacy"}),
    )
    .unwrap();
    assert_eq!(reg["memory_id"], "explicit-unscoped");
    assert!(reg.get("scope_id").is_none());

    let gen = reg["source_generation"].as_str().unwrap();
    let read = dispatch_tool(
        &store,
        &auth_sha,
        "mla_read",
        json!({"sha": sha, "memory_id": "explicit-unscoped", "resolution": "RAW", "start": 0, "end": 16}),
    )
    .unwrap();
    let got: Vec<u8> = read["bytes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u8)
        .collect();
    assert_eq!(got, &body.as_bytes()[0..16]);

    let ver = dispatch_tool(
        &store,
        &auth_sha,
        "mla_verify",
        json!({"sha": sha, "memory_id": "explicit-unscoped", "expected_generation": gen}),
    )
    .unwrap();
    assert_eq!(ver["verified"], true);

    // Other restricted token is FORBIDDEN
    let err = dispatch_tool(
        &store,
        &auth_for(&["pj-other"]),
        "mla_read",
        json!({"sha": sha, "memory_id": "explicit-unscoped", "resolution": "RAW", "start": 0, "end": 8}),
    )
    .unwrap_err();
    assert_eq!(err.code, "FORBIDDEN");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr5_04_recover_internal_tmp_files_removes_dead_preserves_live_and_locks() {
    let root = temp_dir("cr5_04");
    let store = SourceStore::open(&root);
    fs::create_dir_all(root.join("sources/abc")).unwrap();
    fs::create_dir_all(root.join("catalog")).unwrap();
    fs::create_dir_all(root.join("scopes/s1/chunks/aa")).unwrap();

    let mut child = std::process::Command::new("true").spawn().unwrap();
    let dead = child.id();
    let _ = child.wait();
    let live = std::process::id();

    let dead_orig = root.join(format!("sources/abc/.original.tmp-{dead}-0"));
    let dead_chunk = root.join(format!("scopes/s1/chunks/aa/dead.tmp.{dead}.1"));
    let live_orig = root.join(format!("sources/abc/.original.tmp-{live}-0"));
    let lock_file = root.join("scopes/s1/.gc.lock");
    fs::write(&dead_orig, b"dead1").unwrap();
    fs::write(&dead_chunk, b"dead2").unwrap();
    fs::write(&live_orig, b"live1").unwrap();
    fs::write(&lock_file, b"").unwrap();

    let rep = store.recover_internal_tmp_files();
    assert_eq!(rep.removed, 2);
    assert_eq!(rep.skipped_unsafe, 1);
    assert!(rep.errors.is_empty());
    assert!(!dead_orig.exists());
    assert!(!dead_chunk.exists());
    assert!(live_orig.exists());
    assert!(lock_file.exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr5_01_http_restricted_token_denied_unscoped_legacy() {
    let root = temp_dir("cr5_01_http");
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = probe.local_addr().unwrap().to_string();
    drop(probe);

    let sr = root.clone();
    let sa = addr.clone();
    std::thread::spawn(move || {
        let _ = serve_http_with_tokens(
            sr,
            &sa,
            "tok-admin".into(),
            auth_for(&["*"]),
            vec![("tok-a".into(), auth_for(&["pj-a"]))],
            &MlaConfig::default(),
        );
    });
    for _ in 0..40 {
        if TcpStream::connect(&addr).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    let body = "# HTTP Unscoped\n\n## Prompt:\n\nrestricted must be denied\n";
    let denied = http_mcp_call(
        &addr,
        "tok-a",
        1,
        "tools/call",
        json!({"name": "mla_register", "arguments": {"path": "u.md", "content_utf8": body, "storage_mode": "legacy"}}),
    );
    assert!(denied["error"]["message"].as_str().unwrap_or("").contains("FORBIDDEN"));

    let ok = http_mcp_call(
        &addr,
        "tok-admin",
        2,
        "tools/call",
        json!({"name": "mla_register", "arguments": {"path": "u.md", "content_utf8": body, "storage_mode": "legacy"}}),
    );
    assert_eq!(ok["result"]["structuredContent"]["storage_backend"], "legacy");

    let _ = fs::remove_dir_all(&root);
}
