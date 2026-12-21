//! CR-005-P1B-004 integration, collision isolation, startup cleanup, and HTTP tools/list schema tests.

use memlib2ai_core::mla::config::MlaConfig;
use memlib2ai_core::mla::http::serve_http_with_tokens;
use memlib2ai_core::mla::register::cleanup_stale_mla_tmp_with_age;
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{ByteRange, SourceStore};
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_cr4_int_{}_{}_{}",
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
fn cr4_01_cleanup_report_protects_fresh_and_live_files_and_reports_errors() {
    let root = temp_dir("cr4_01_cleanup");
    let tmp = root.join(".mla-tmp");
    fs::create_dir_all(&tmp).unwrap();

    // Fresh dead-PID file must be skipped when min_age_secs=60 (PID reuse safety)
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let dead_pid = child.id();
    let _ = child.wait();
    let dead_file = tmp.join(format!("reg-abc-{dead_pid}-0.md"));
    fs::write(&dead_file, b"orphan").unwrap();

    let rep_fresh = cleanup_stale_mla_tmp_with_age(&root, 60);
    assert_eq!(rep_fresh.removed, 0);
    assert_eq!(rep_fresh.skipped_unsafe, 1);
    assert!(dead_file.exists());

    // With min_age_secs=0 it is removed and counted
    let rep_now = cleanup_stale_mla_tmp_with_age(&root, 0);
    assert_eq!(rep_now.removed, 1);
    assert!(!dead_file.exists());

    // Live-PID file is never removed
    let live_file = tmp.join(format!("reg-xyz-{}-0.md", std::process::id()));
    fs::write(&live_file, b"live").unwrap();
    let rep_live = cleanup_stale_mla_tmp_with_age(&root, 0);
    assert_eq!(rep_live.removed, 0);
    assert_eq!(rep_live.skipped_unsafe, 1);
    assert!(live_file.exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr4_02_legacy_verified_open_and_range_read_perf() {
    let root = temp_dir("cr4_02_perf");
    let store = SourceStore::open(&root);
    let body = "# Perf\n\n## Prompt:\n\n".to_string() + &"0123456789abcdef\n".repeat(4000);
    let reg = dispatch_tool(
        &store,
        &auth_for(&["pj-a"]),
        "mla_register",
        json!({"path": "perf.md", "content_utf8": body, "scope_id": "pj-a", "storage_mode": "legacy"}),
    )
    .unwrap();
    let mid = reg["memory_id"].as_str().unwrap();

    let t_open = Instant::now();
    let doc = store.source_by_memory_id("pj-a", mid).unwrap();
    let open_us = t_open.elapsed().as_micros();

    let t_range = Instant::now();
    let slice = doc.read_byte_range(ByteRange::new(100, 200).unwrap()).unwrap();
    let range_us = t_range.elapsed().as_micros();

    assert_eq!(slice, &body.as_bytes()[100..200]);
    eprintln!("CR4-02 PERF: size={}B open_verified_us={open_us}us range_read_us={range_us}us", body.len());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr4_04_unscoped_legacy_does_not_hijack_scoped_record_and_rejects_conflict() {
    let root = temp_dir("cr4_04_scope");
    let store = SourceStore::open(&root);
    let body = "# Shared Legacy\n\n## Prompt:\n\nscoped vs unscoped\n";
    let body2 = "# Different\n\n## Prompt:\n\ndifferent content\n";

    // Register scoped legacy record
    let r_scoped = dispatch_tool(
        &store,
        &auth_for(&["pj-a"]),
        "mla_register",
        json!({"path": "scoped.md", "content_utf8": body, "scope_id": "pj-a", "memory_id": "leg-1", "storage_mode": "legacy"}),
    )
    .unwrap();
    let sha = r_scoped["source_sha256"].as_str().unwrap();

    // Register unscoped legacy record with same SHA -> must create its own unscoped record (not reuse pj-a)
    let r_unscoped = store
        .register_bytes_legacy_with_scope(body.as_bytes(), "md", Some("unscoped.md"), None, None)
        .unwrap();
    assert!(r_unscoped.1.scope_id.is_none());
    assert_eq!(store.find_records_by_sha(sha).unwrap().len(), 2);

    // Conflicting SHA on same (pj-a, leg-1) must be rejected
    let conflict = store.register_bytes_legacy_with_scope(
        body2.as_bytes(),
        "md",
        Some("conflict.md"),
        Some("pj-a"),
        Some("leg-1"),
    );
    assert!(conflict.is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr4_06_normalized_12char_prefix_collision_isolates_to_full_sha() {
    let root = temp_dir("cr4_06_collision");
    let store = SourceStore::open(&root);
    let body = "# Collision Test\n\n## Prompt:\n\nunique doc body\n";
    let sha = memlib2ai_core::source::sha256_hex(body.as_bytes());
    let prefix = &sha[..12];

    // Pre-populate a colliding 12-char directory belonging to a DIFFERENT source_sha256
    let colliding_dir = root.join("normalized").join(format!("mla-rust-{prefix}"));
    fs::create_dir_all(&colliding_dir).unwrap();
    let fake_sha = "f".repeat(64);
    let fake_map = json!({"source_sha256": fake_sha, "source_size": 1, "messages": []});
    fs::write(colliding_dir.join("source-map.json"), serde_json::to_vec(&fake_map).unwrap()).unwrap();

    // Register our doc -> must isolate into normalized/mla-rust-<full64> without overwriting colliding dir!
    let reg = dispatch_tool(
        &store,
        &auth_for(&["pj-a"]),
        "mla_register",
        json!({"path": "col.md", "content_utf8": body, "scope_id": "pj-a", "storage_mode": "chunk_pool"}),
    )
    .unwrap();
    let map_path = PathBuf::from(reg["source_map_path"].as_str().unwrap());
    assert!(
        map_path.to_string_lossy().contains(&format!("mla-rust-{sha}")),
        "CR4-06: colliding 12-char dir must isolate to full SHA dir, got {}",
        map_path.display()
    );
    // Original colliding file must remain intact
    let preserved: Value = serde_json::from_slice(&fs::read(colliding_dir.join("source-map.json")).unwrap()).unwrap();
    assert_eq!(preserved["source_sha256"], fake_sha);

    // source_map_path() must resolve our full-SHA source-map.json
    let doc = store.source_by_memory_id("pj-a", reg["memory_id"].as_str().unwrap()).unwrap();
    assert_eq!(doc.source_map_path().unwrap(), map_path);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr4_07_real_http_tools_list_exposes_memory_id_and_scope_id() {
    let root = temp_dir("cr4_07_http");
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
            Vec::new(),
            &MlaConfig::default(),
        );
    });
    for _ in 0..40 {
        if TcpStream::connect(&addr).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    let list = http_mcp_call(&addr, "tok-admin", 1, "tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 11);
    for name in [
        "mla_inspect",
        "mla_search",
        "mla_children",
        "mla_read",
        "mla_read_many",
        "mla_verify",
    ] {
        let t = tools.iter().find(|t| t["name"] == name).unwrap();
        let props = t["inputSchema"]["properties"].as_object().unwrap();
        assert!(props.contains_key("memory_id") && props.contains_key("scope_id"));
    }

    let _ = fs::remove_dir_all(&root);
}
