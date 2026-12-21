//! CR-005-P1B-002 integration, real HTTP MCP E2E, full-store sizing, and real OS process tests.

use memlib2ai_core::chunk_pool::ChunkPoolStore;
use memlib2ai_core::mla::config::MlaConfig;
use memlib2ai_core::mla::http::serve_http_with_tokens;
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, SourceError, SourceStore};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_cr2_int_{}_{}_{}",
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

fn make_doc(seed: u64, target_bytes: usize) -> String {
    let mut x = seed ^ 0x9E37_79B9_7F4A_7C15;
    let mut out = String::with_capacity(target_bytes + 128);
    out.push_str("# Doc\n\n## Prompt:\n\n");
    let mut i = 0usize;
    while out.len() < target_bytes {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.push_str(&format!(
            "line-{i:05} seed={seed} val={:012x} tag=CR2_ITEM_{:03}\n",
            x & 0xFFFF_FFFF_FFFF,
            i % 100
        ));
        i += 1;
    }
    out.truncate(target_bytes);
    out
}

fn auth_for(scopes: &[&str]) -> AuthContext {
    AuthContext {
        subject: format!("sub-{}", scopes.join(",")),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: scopes.iter().map(|s| s.to_string()).collect(),
    }
}

/// Returns `(logical_bytes, disk_allocated_bytes)`.
fn store_size_full(root: &Path) -> (u64, u64) {
    let mut logical = 0u64;
    let mut disk = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(rd) = fs::read_dir(d) {
            for e in rd.flatten() {
                let p = e.path();
                if let Ok(m) = fs::symlink_metadata(&p) {
                    if m.is_dir() {
                        stack.push(p);
                    } else if m.is_file() {
                        logical += m.len();
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::MetadataExt;
                            disk += m.blocks() * 512;
                        }
                        #[cfg(not(unix))]
                        {
                            disk += m.len();
                        }
                    }
                }
            }
        }
    }
    (logical, disk)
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
fn cr2_01_02_independent_memory_id_ambiguity_rejection_and_logical_forget() {
    let root = temp_dir("cr2_01_02");
    let store = SourceStore::open(&root);
    let auth_a = auth_for(&["pj-a"]);
    let body = make_doc(21, 32 * 1024);

    let r1 = dispatch_tool(
        &store,
        &auth_a,
        "mla_register",
        json!({"path": "v1/copy1.md", "content_utf8": body, "scope_id": "pj-a", "storage_mode": "chunk_pool"}),
    )
    .unwrap();
    let r2 = dispatch_tool(
        &store,
        &auth_a,
        "mla_register",
        json!({"path": "v1/copy2.md", "content_utf8": body, "scope_id": "pj-a", "storage_mode": "chunk_pool"}),
    )
    .unwrap();

    let sha = r1["source_sha256"].as_str().unwrap();
    let gen = r1["source_generation"].as_str().unwrap();
    let mid1 = r1["memory_id"].as_str().unwrap();
    let mid2 = r2["memory_id"].as_str().unwrap();
    assert_eq!(sha, r2["source_sha256"].as_str().unwrap());
    assert_ne!(mid1, mid2);

    // Ambiguous bare SHA matching 2 authorized logical memories MUST return INVALID_INPUT (never pick first).
    let amb = dispatch_tool(&store, &auth_a, "mla_inspect", json!({"sha": sha})).unwrap_err();
    assert_eq!(amb.code, "INVALID_INPUT");

    // Explicit memory_id resolves cleanly.
    let insp1 = dispatch_tool(&store, &auth_a, "mla_inspect", json!({"sha": sha, "memory_id": mid1})).unwrap();
    assert_eq!(insp1["memory_id"], mid1);
    let insp2 = dispatch_tool(&store, &auth_a, "mla_inspect", json!({"sha": sha, "memory_id": mid2})).unwrap();
    assert_eq!(insp2["memory_id"], mid2);

    // CR2-02: Forget ONLY mid1 -> mid1 blocked, mid2 still readable & verifiable!
    store.forget_memory("pj-a", mid1, "logical forget only").unwrap();
    assert!(matches!(store.source_by_memory_id("pj-a", mid1), Err(SourceError::SourceForgotten(_))));
    let ver2 = dispatch_tool(
        &store,
        &auth_a,
        "mla_verify",
        json!({"sha": sha, "memory_id": mid2, "expected_generation": gen}),
    )
    .unwrap();
    assert_eq!(ver2["verified"], true);

    // mla_status and mla_list_sources show only 1 live memory (mid2)
    assert_eq!(dispatch_tool(&store, &auth_a, "mla_status", json!({})).unwrap()["source_count"], 1);
    assert_eq!(dispatch_tool(&store, &auth_a, "mla_list_sources", json!({})).unwrap()["sources"].as_array().unwrap().len(), 1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr2_03_all_register_failure_paths_leave_zero_temp_files() {
    let root = temp_dir("cr2_03_tmp");
    let store = SourceStore::open(&root);
    let auth_b = auth_for(&["pj-b"]);

    let cases = vec![
        json!({"path": "a.md", "content_utf8": "x", "scope_id": "pj-a", "storage_mode": "chunk_pool"}),
        json!({"path": "a.md", "content_utf8": "x", "storage_mode": "invalid_mode"}),
        json!({"path": "a.md", "source_name": "b.md", "content_utf8": "x"}),
        json!({"path": "a.md", "content_base64": "!!!"}),
        json!({"path": "a.md", "content_utf8": "x", "expected_sha256": "0".repeat(64)}),
        json!({"path": "a.md"}),
    ];
    for c in cases {
        assert!(dispatch_tool(&store, &auth_b, "mla_register", c).is_err());
    }
    let tmp_dir = root.join(".mla-tmp");
    let count = if tmp_dir.exists() {
        fs::read_dir(&tmp_dir).unwrap().count()
    } else {
        0
    };
    assert_eq!(count, 0, "CR2-03: no temp files may remain after any register failure");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr2_05_real_http_mcp_server_e2e_with_scoped_auth() {
    let root = temp_dir("cr2_05_http");
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = probe.local_addr().unwrap().to_string();
    drop(probe);

    let server_root = root.clone();
    let server_addr = addr.clone();
    std::thread::spawn(move || {
        let _ = serve_http_with_tokens(
            server_root,
            &server_addr,
            "tok-admin".into(),
            auth_for(&["*"]),
            vec![
                ("tok-a".into(), auth_for(&["pj-a"])),
                ("tok-b".into(), auth_for(&["pj-b"])),
            ],
            &MlaConfig::default(),
        );
    });
    // Wait briefly until listener is ready
    for _ in 0..40 {
        if TcpStream::connect(&addr).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    // initialize & tools/list
    let init = http_mcp_call(&addr, "tok-a", 1, "initialize", json!({"protocolVersion": "2026-07-28"}));
    assert_eq!(init["result"]["protocolVersion"], "2026-07-28");
    let list = http_mcp_call(&addr, "tok-a", 2, "tools/list", json!({}));
    assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 11);

    // Same content registered into two different scopes & paths over real HTTP
    let doc = make_doc(55, 24 * 1024);
    let reg_a = http_mcp_call(
        &addr,
        "tok-a",
        3,
        "tools/call",
        json!({"name": "mla_register", "arguments": {"path": "pj-a/shared.md", "content_utf8": doc, "scope_id": "pj-a", "storage_mode": "chunk_pool"}}),
    );
    let val_a = reg_a["result"]["structuredContent"].clone();
    let sha = val_a["source_sha256"].as_str().unwrap();
    let gen = val_a["source_generation"].as_str().unwrap();
    let mid_a = val_a["memory_id"].as_str().unwrap();

    let reg_b = http_mcp_call(
        &addr,
        "tok-b",
        4,
        "tools/call",
        json!({"name": "mla_register", "arguments": {"path": "pj-b/shared.md", "content_utf8": doc, "scope_id": "pj-b", "storage_mode": "chunk_pool"}}),
    );
    let val_b = reg_b["result"]["structuredContent"].clone();
    let mid_b = val_b["memory_id"].as_str().unwrap();
    assert_eq!(sha, val_b["source_sha256"].as_str().unwrap());
    assert_ne!(mid_a, mid_b);

    // Client B can inspect/read/verify its own memory
    let read_b = http_mcp_call(
        &addr,
        "tok-b",
        5,
        "tools/call",
        json!({"name": "mla_read", "arguments": {"sha": sha, "memory_id": mid_b, "resolution": "RAW", "start": 0, "end": 64}}),
    );
    let bytes: Vec<u8> = read_b["result"]["structuredContent"]["bytes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u8)
        .collect();
    assert_eq!(bytes, &doc.as_bytes()[0..64]);

    let ver_b = http_mcp_call(
        &addr,
        "tok-b",
        6,
        "tools/call",
        json!({"name": "mla_verify", "arguments": {"sha": sha, "memory_id": mid_b, "expected_generation": gen}}),
    );
    assert_eq!(ver_b["result"]["structuredContent"]["verified"], true);

    // Client B MUST be denied when targeting Client A's memory_id / scope_id
    let denied = http_mcp_call(
        &addr,
        "tok-b",
        7,
        "tools/call",
        json!({"name": "mla_inspect", "arguments": {"sha": sha, "memory_id": mid_a, "scope_id": "pj-a"}}),
    );
    assert!(
        denied["error"]["message"].as_str().unwrap_or("").contains("FORBIDDEN"),
        "CR2-05: cross-scope inspect over HTTP must return FORBIDDEN, got {denied}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr2_06_full_store_logical_and_disk_comparison() {
    let root_legacy = temp_dir("cr2_06_legacy");
    let root_pool = temp_dir("cr2_06_pool");
    let s_legacy = SourceStore::open(&root_legacy);
    let s_pool = SourceStore::open(&root_pool);
    let auth = auth_for(&["pj-a"]);

    let base = make_doc(101, 64 * 1024);
    let mut rev1 = base.clone();
    rev1.insert_str(2000, "\n# REV 1 INSERT\n");
    let mut rev2 = rev1.clone();
    rev2.insert_str(12000, "\n# REV 2 INSERT\n");

    let docs = vec![
        ("docs/base.md", base),
        ("docs/rev1.md", rev1),
        ("docs/rev2.md", rev2),
    ];
    let raw_total: u64 = docs.iter().map(|(_, d)| d.len() as u64).sum();

    for (path, content) in &docs {
        dispatch_tool(
            &s_legacy,
            &auth_for(&["*"]),
            "mla_register",
            json!({"path": path, "content_utf8": content, "storage_mode": "legacy"}),
        )
        .unwrap();
        dispatch_tool(
            &s_pool,
            &auth,
            "mla_register",
            json!({"path": path, "content_utf8": content, "scope_id": "pj-a", "storage_mode": "chunk_pool"}),
        )
        .unwrap();
    }

    let (leg_log, leg_disk) = store_size_full(&root_legacy);
    let (pool_log, pool_disk) = store_size_full(&root_pool);
    let mem_jsonl_len = fs::metadata(root_pool.join("scopes/pj-a/memories.jsonl"))
        .map(|m| m.len())
        .unwrap_or(0);
    let avg_mem_rec = mem_jsonl_len / docs.len() as u64;

    eprintln!(
        "CR2-06 FULL STORE: raw={raw_total}B | legacy_logical={leg_log}B legacy_disk={leg_disk}B | pool_logical={pool_log}B pool_disk={pool_disk}B | ratio_logical={:.3}x ratio_disk={:.3}x | avg_memories_jsonl_record={avg_mem_rec}B",
        pool_log as f64 / leg_log as f64,
        pool_disk as f64 / leg_disk as f64
    );
    assert!(pool_log < leg_log, "CR2-06: full chunk_pool store logical bytes must be < legacy");

    let _ = fs::remove_dir_all(&root_legacy);
    let _ = fs::remove_dir_all(&root_pool);
}

#[test]
fn cr2_07_multiprocess_gc_worker() {
    let Ok(store_root) = std::env::var("MLA_CR2_MP_ROOT") else {
        return;
    };
    let wid: u64 = std::env::var("MLA_CR2_MP_ID").unwrap().parse().unwrap();
    let pool = ChunkPoolStore::open(&store_root);
    let mid_keep = format!("keep-{wid}");
    let mid_drop = format!("drop-{wid}");
    let keep_body = make_doc(2000 + wid, 20 * 1024).into_bytes();
    let drop_body = make_doc(3000 + wid, 20 * 1024).into_bytes();
    pool.put("mp2", &mid_keep, None, &format!("k/{wid}.md"), &keep_body, None).unwrap();
    pool.put("mp2", &mid_drop, None, &format!("d/{wid}.md"), &drop_body, None).unwrap();
    pool.forget_logical("mp2", &mid_drop, "mp gc test").unwrap();
    // Real GC (dry_run=false, grace_secs=0) racing against sibling OS processes
    let _ = pool.gc_unreferenced_with_grace("mp2", &HashSet::new(), 0, false).unwrap();
    assert_eq!(sha256_hex(&pool.restore_full("mp2", &mid_keep).unwrap()), sha256_hex(&keep_body));
}

#[test]
fn cr2_07_real_multiprocess_register_forget_real_gc() {
    let root = temp_dir("cr2_07_mp_gc");
    let exe = std::env::current_exe().unwrap();
    let mut children = Vec::new();
    for wid in 1..=4u64 {
        children.push(
            Command::new(&exe)
                .arg("--exact")
                .arg("cr2_07_multiprocess_gc_worker")
                .arg("--nocapture")
                .env("MLA_CR2_MP_ROOT", &root)
                .env("MLA_CR2_MP_ID", wid.to_string())
                .spawn()
                .unwrap(),
        );
    }
    for mut c in children {
        assert!(c.wait().unwrap().success());
    }
    let pool = ChunkPoolStore::open(&root);
    for wid in 1..=4u64 {
        let expected = make_doc(2000 + wid, 20 * 1024).into_bytes();
        assert_eq!(pool.restore_full("mp2", &format!("keep-{wid}")).unwrap(), expected);
        assert!(pool.restore_full("mp2", &format!("drop-{wid}")).is_err());
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr2_07_sigkill_migration_child_worker() {
    let Ok(store_root) = std::env::var("MLA_CR2_SIGKILL_ROOT") else {
        return;
    };
    let ckpt = PathBuf::from(&store_root).join("mig-ckpt.json");
    let pool = ChunkPoolStore::open(&store_root);
    let items: Vec<(String, String, Vec<u8>)> = (0..120u64)
        .map(|i| (format!("km-{i:03}"), format!("km/{i}.md"), make_doc(5000 + i, 24 * 1024).into_bytes()))
        .collect();
    // Process in batches of 1 so SIGKILL can land mid-flight with a valid checkpoint.
    for _ in 0..120 {
        let rep = pool.migrate_batch("sigkill", &items, &ckpt, 1, false).unwrap();
        if rep.remaining == 0 {
            break;
        }
    }
}

#[test]
fn cr2_07_migration_sigkill_and_resume() {
    let root = temp_dir("cr2_07_sigkill");
    let exe = std::env::current_exe().unwrap();
    let mut child = Command::new(&exe)
        .arg("--exact")
        .arg("cr2_07_sigkill_migration_child_worker")
        .env("MLA_CR2_SIGKILL_ROOT", &root)
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(80));
    let _ = child.kill();
    let _ = child.wait();

    // Resume from whatever checkpoint survived SIGKILL
    let ckpt = root.join("mig-ckpt.json");
    let pool = ChunkPoolStore::open(&root);
    let items: Vec<(String, String, Vec<u8>)> = (0..120u64)
        .map(|i| (format!("km-{i:03}"), format!("km/{i}.md"), make_doc(5000 + i, 24 * 1024).into_bytes()))
        .collect();
    let rep = pool.migrate_batch("sigkill", &items, &ckpt, 200, false).unwrap();
    assert_eq!(rep.remaining, 0);

    for (mid, _, body) in &items {
        assert_eq!(sha256_hex(&pool.restore_full("sigkill", mid).unwrap()), sha256_hex(body));
    }
    let _ = fs::remove_dir_all(&root);
}
