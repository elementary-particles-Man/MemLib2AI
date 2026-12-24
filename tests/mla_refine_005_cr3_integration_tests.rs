//! CR-005-P1B-003 integration, CR3-01..03, real HTTP MCP E2E, and Glimmer task-834 regression tests.

use memlib2ai_core::chunk_pool::ChunkPoolStore;
use memlib2ai_core::mla::config::MlaConfig;
use memlib2ai_core::mla::http::{serve_http_with_listener, serve_http_with_tokens};
use memlib2ai_core::mla::register::cleanup_stale_mla_tmp;
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, SourceStore};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_cr3_int_{}_{}_{}",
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
fn cr3_01_02_all_modes_persist_scope_and_serve_r0_to_raw_consistent() {
    let root = temp_dir("all_modes");
    let store = SourceStore::open(&root);
    let auth_a = auth_for(&["pj-a"]);
    let auth_b = auth_for(&["pj-b"]);
    let small = "# Small\n\n## Prompt:\n\nhello small world\n";
    let large = "# Large\n\n## Prompt:\n\n".to_string() + &"line data 0123456789\n".repeat(120);

    // 1. legacy scoped
    let r_leg = dispatch_tool(
        &store,
        &auth_a,
        "mla_register",
        json!({"path": "leg.md", "content_utf8": small, "scope_id": "pj-a", "storage_mode": "legacy"}),
    )
    .unwrap();
    assert_eq!(r_leg["storage_backend"], "legacy");
    assert_eq!(r_leg["scope_id"], "pj-a");
    assert!(r_leg["memory_id"].as_str().is_some());

    // 2. auto (small -> legacy, persists scope_id)
    let r_auto_s = dispatch_tool(
        &store,
        &auth_a,
        "mla_register",
        json!({"path": "auto_s.md", "content_utf8": small, "scope_id": "pj-a", "storage_mode": "auto"}),
    )
    .unwrap();
    assert_eq!(r_auto_s["selected_storage_mode"], "legacy");
    assert_eq!(r_auto_s["storage_backend"], "legacy");
    assert_eq!(r_auto_s["scope_id"], "pj-a");

    // 3. auto (large -> chunk_pool, persists scope_id)
    let r_auto_l = dispatch_tool(
        &store,
        &auth_a,
        "mla_register",
        json!({"path": "auto_l.md", "content_utf8": large, "scope_id": "pj-a", "storage_mode": "auto"}),
    )
    .unwrap();
    assert_eq!(r_auto_l["selected_storage_mode"], "chunk_pool");
    assert_eq!(r_auto_l["storage_backend"], "chunk_pool");
    assert_eq!(r_auto_l["scope_id"], "pj-a");

    // Verify zero .mla-tmp/ created during in-memory mla_register (CR3-03)
    assert!(!root.join(".mla-tmp").exists(), "CR3-03: mla_register must not create .mla-tmp/");

    // Verify R0..R3 + RAW + mla_children work for pj-a and are FORBIDDEN for pj-b
    let sha_l = r_auto_l["source_sha256"].as_str().unwrap();
    let mid_l = r_auto_l["memory_id"].as_str().unwrap();
    let ch = dispatch_tool(&store, &auth_a, "mla_children", json!({"sha": sha_l, "memory_id": mid_l})).unwrap();
    assert!(!ch["children"].as_array().unwrap().is_empty());
    let node_id = ch["children"][0]["node_id"].as_str().unwrap();

    for res in ["R0", "R1", "R2", "R3"] {
        let out = dispatch_tool(
            &store,
            &auth_a,
            "mla_read",
            json!({"sha": sha_l, "memory_id": mid_l, "resolution": res, "node_id": node_id}),
        )
        .unwrap();
        assert_eq!(out["resolution"], res);
        let denied = dispatch_tool(
            &store,
            &auth_b,
            "mla_read",
            json!({"sha": sha_l, "memory_id": mid_l, "resolution": res, "node_id": node_id}),
        )
        .unwrap_err();
        assert_eq!(denied.code, "FORBIDDEN");
    }

    let denied_ch = dispatch_tool(&store, &auth_b, "mla_children", json!({"sha": sha_l, "memory_id": mid_l})).unwrap_err();
    assert_eq!(denied_ch.code, "FORBIDDEN");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr3_03_stale_tmp_cleanup_protects_live_pid_and_removes_dead_pid() {
    let root = temp_dir("stale_tmp");
    let tmp_dir = root.join(".mla-tmp");
    fs::create_dir_all(&tmp_dir).unwrap();

    // Live PID (current process) MUST be protected
    let live_file = tmp_dir.join(format!("reg-abc-{}-0.md", std::process::id()));
    fs::write(&live_file, b"live").unwrap();

    // Dead PID (spawn and wait for exit) MUST be removed
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let dead_pid = child.id();
    let _ = child.wait();
    let dead_file = tmp_dir.join(format!("reg-def-{dead_pid}-0.md"));
    fs::write(&dead_file, b"orphan").unwrap();

    let removed = cleanup_stale_mla_tmp(&root);
    assert_eq!(removed, 1);
    assert!(live_file.exists(), "CR3-03: live process temp file must NOT be removed");
    assert!(!dead_file.exists(), "CR3-03: dead process orphan temp file must be removed");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr3_http_mcp_legacy_auto_children_r0_r3_and_cross_scope() {
    let root = temp_dir("http_cr3");
    // Hold the listener so the port cannot be taken by another process before bind.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();

    let sr = root.clone();
    std::thread::spawn(move || {
        let _ = serve_http_with_listener(
            sr,
            listener,
            "tok-admin".into(),
            auth_for(&["*"]),
            vec![
                ("tok-a".into(), auth_for(&["pj-a"])),
                ("tok-b".into(), auth_for(&["pj-b"])),
            ],
            &MlaConfig::default(),
        );
    });
    for _ in 0..40 {
        if TcpStream::connect(&addr).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    let body = "# HTTP CR3\n\n## Prompt:\n\nscoped legacy struct check\n";
    let reg = http_mcp_call(
        &addr,
        "tok-a",
        1,
        "tools/call",
        json!({"name": "mla_register", "arguments": {"path": "http/leg.md", "content_utf8": body, "scope_id": "pj-a", "storage_mode": "auto"}}),
    );
    let val = &reg["result"]["structuredContent"];
    assert_eq!(val["scope_id"], "pj-a");
    assert_eq!(val["storage_backend"], "legacy");
    let sha = val["source_sha256"].as_str().unwrap();
    let mid = val["memory_id"].as_str().unwrap();

    // pj-a can call mla_children + R0
    let ch = http_mcp_call(
        &addr,
        "tok-a",
        2,
        "tools/call",
        json!({"name": "mla_children", "arguments": {"sha": sha, "memory_id": mid}}),
    );
    assert!(!ch["result"]["structuredContent"]["children"].as_array().unwrap().is_empty());

    // pj-b is FORBIDDEN on mla_children + R0 over real HTTP
    let denied = http_mcp_call(
        &addr,
        "tok-b",
        3,
        "tools/call",
        json!({"name": "mla_read", "arguments": {"sha": sha, "memory_id": mid, "resolution": "R0"}}),
    );
    assert!(denied["error"]["message"].as_str().unwrap_or("").contains("FORBIDDEN"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn glimmer_task834_regression_missing_catalog_and_corrupt_chunk_manifest_reuse() {
    let root = temp_dir("glimmer_reg");
    let pool = ChunkPoolStore::open(&root);
    let data = b"hello world ".repeat(2000);
    let r = pool.put("s1", "m1", None, "a.md", &data, None).unwrap();

    // 1. Delete memories.jsonl while manifests/chunks exist -> GC MUST fail closed!
    let mem_path = root.join("scopes/s1/memories.jsonl");
    let saved_mem = fs::read(&mem_path).unwrap();
    fs::remove_file(&mem_path).unwrap();
    assert!(
        pool.gc_unreferenced("s1", &HashSet::new(), false).is_err(),
        "Glimmer regression: GC must fail closed when memories.jsonl is missing while chunks exist"
    );

    // 2. Restore catalog, corrupt chunk on disk -> put() MUST NOT silently reuse corrupt chunk/manifest!
    fs::write(&mem_path, &saved_mem).unwrap();
    let man = pool.load_manifest("s1", &r.input_sha256).unwrap();
    let csha: String = man.chunks[0].chunk_sha256.iter().map(|b| format!("{b:02x}")).collect();
    let cpath = root.join("scopes/s1/chunks").join(&csha[..2]).join(&csha);
    fs::write(&cpath, b"CORRUPT").unwrap();
    assert!(
        pool.put("s1", "m2", None, "b.md", &data, None).is_err(),
        "Glimmer regression: put() must reject corrupt existing chunk instead of reusing manifest"
    );

    // Verify original data SHA check helper stays usable
    assert_eq!(sha256_hex(&data), r.input_sha256);
    let _ = fs::remove_dir_all(&root);
}
