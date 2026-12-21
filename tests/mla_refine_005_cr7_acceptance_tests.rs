//! CR-005-P1B-007 final acceptance tests:
//! - CR7-01: Synchronized real OS multi-process race tests for BOTH `legacy` and `chunk_pool`
//!   (barrier handshake confirms child opened Document and read pre-forget before parent forgets + GCs;
//!   reports exact ok_reads, denied_reads, and race_iterations).
//! - CR7-01: Real HTTP MCP receipt SHA & generation match after sibling logical forget + GC.
//! - CR7-02: `source_for_record()` rejects manifest input_sha256 / raw_len / layout mismatches
//!   WITHOUT decompressing chunks.

use memlib2ai_core::chunk_pool::ChunkPoolStore;
use memlib2ai_core::mla::config::MlaConfig;
use memlib2ai_core::mla::http::serve_http_with_tokens;
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, ByteRange, SourceStore};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_cr7_{}_{}_{}",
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
fn cr7_01_sync_race_worker() {
    let Ok(root) = std::env::var("MLA_CR7_ROOT") else {
        return;
    };
    let mode = std::env::var("MLA_CR7_MODE").unwrap();
    let expected_sha = std::env::var("MLA_CR7_SHA").unwrap();
    let ready_flag = PathBuf::from(std::env::var("MLA_CR7_READY").unwrap());
    let done_forget_flag = PathBuf::from(std::env::var("MLA_CR7_FORGET_DONE").unwrap());
    let stats_path = PathBuf::from(std::env::var("MLA_CR7_STATS").unwrap());

    let store = SourceStore::open(&root);
    let doc = store.source_by_memory_id("pj-sync", "m-victim").expect("victim must exist pre-forget");

    // Guaranteed pre-forget normal read
    let pre = doc.read_byte_range(ByteRange::new(0, doc.byte_len()).unwrap()).expect("pre-forget read must succeed");
    assert_eq!(sha256_hex(&pre), expected_sha);

    // Signal parent that Document handle is OPEN and pre-forget read succeeded
    fs::write(&ready_flag, b"ready").unwrap();

    let mut ok_reads = 1u64;
    let mut denied_reads = 0u64;
    let mut race_iters = 0u64;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        race_iters += 1;
        match doc.read_byte_range(ByteRange::new(0, doc.byte_len()).unwrap()) {
            Ok(bytes) => {
                assert_eq!(sha256_hex(&bytes), expected_sha, "{mode}: must never return wrong original");
                ok_reads += 1;
            }
            Err(_) => {
                denied_reads += 1;
                if done_forget_flag.exists() {
                    break;
                }
            }
        }
        std::thread::yield_now();
    }
    // Confirm post-forget denial on already-open handle
    if done_forget_flag.exists() {
        assert!(doc.read_byte_range(ByteRange::new(0, 16).unwrap()).is_err());
        denied_reads += 1;
    }
    fs::write(
        &stats_path,
        format!("{{\"mode\":\"{mode}\",\"ok_reads\":{ok_reads},\"denied_reads\":{denied_reads},\"race_iters\":{race_iters}}}"),
    )
    .unwrap();
}

fn run_sync_race_case(mode: &str) {
    let root = temp_dir(&format!("cr7_01_{mode}"));
    let store = SourceStore::open(&root);
    let auth = auth_for(&["pj-sync"]);
    let body = format!("# CR7 {mode}\n\n## Prompt:\n\n") + &"sync race line 0123456789\n".repeat(120);
    let sha = sha256_hex(body.as_bytes());

    // Register victim AND sibling sharing the exact same SHA
    let r_victim = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "v.md", "content_utf8": body, "scope_id": "pj-sync", "memory_id": "m-victim", "storage_mode": mode}),
    )
    .unwrap();
    let gen = r_victim["source_generation"].as_str().unwrap().to_string();
    dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "s.md", "content_utf8": body, "scope_id": "pj-sync", "memory_id": "m-sibling", "storage_mode": mode}),
    )
    .unwrap();

    let ready_flag = root.join("child.ready");
    let forget_done_flag = root.join("forget.done");
    let stats_path = root.join("stats.json");
    let exe = std::env::current_exe().unwrap();
    let mut child = Command::new(&exe)
        .arg("--exact")
        .arg("cr7_01_sync_race_worker")
        .env("MLA_CR7_ROOT", &root)
        .env("MLA_CR7_MODE", mode)
        .env("MLA_CR7_SHA", &sha)
        .env("MLA_CR7_READY", &ready_flag)
        .env("MLA_CR7_FORGET_DONE", &forget_done_flag)
        .env("MLA_CR7_STATS", &stats_path)
        .spawn()
        .unwrap();

    // Wait until child has opened Document and confirmed pre-forget read
    let wait_deadline = Instant::now() + Duration::from_secs(5);
    while !ready_flag.exists() {
        assert!(Instant::now() < wait_deadline, "{mode}: child failed to signal ready");
        std::thread::sleep(Duration::from_millis(5));
    }

    // Forget victim and run real GC (for chunk_pool)
    store.forget_memory("pj-sync", "m-victim", "cr7 sync forget").unwrap();
    if mode == "chunk_pool" {
        let pool = ChunkPoolStore::open(&root);
        let _ = pool.gc_unreferenced_with_grace("pj-sync", &HashSet::new(), 0, false).unwrap();
    }
    fs::write(&forget_done_flag, b"done").unwrap();
    assert!(child.wait().unwrap().success());

    let stats: Value = serde_json::from_slice(&fs::read(&stats_path).unwrap()).unwrap();
    eprintln!("CR7-01 SYNC RACE STATS: {stats}");
    assert!(stats["ok_reads"].as_u64().unwrap() >= 1);
    assert!(stats["denied_reads"].as_u64().unwrap() >= 1);

    // Post-forget new open of victim MUST fail; sibling MUST survive!
    assert!(store.source_by_memory_id("pj-sync", "m-victim").is_err());
    let sib = store.source_by_memory_id("pj-sync", "m-sibling").unwrap();
    let sib_bytes = sib.read_byte_range(ByteRange::new(0, sib.byte_len()).unwrap()).unwrap();
    assert_eq!(sha256_hex(&sib_bytes), sha);

    // Real HTTP MCP receipt SHA & generation verification on surviving sibling
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = probe.local_addr().unwrap().to_string();
    drop(probe);
    let sr = root.clone();
    let sa = addr.clone();
    std::thread::spawn(move || {
        let _ = serve_http_with_tokens(
            sr,
            &sa,
            "tok-sync".into(),
            auth_for(&["pj-sync"]),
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
    let read_http = http_mcp_call(
        &addr,
        "tok-sync",
        1,
        "tools/call",
        json!({"name": "mla_read", "arguments": {"sha": sha, "memory_id": "m-sibling", "scope_id": "pj-sync", "resolution": "RAW", "start": 0, "end": 32}}),
    );
    let receipt = &read_http["result"]["structuredContent"]["receipt"];
    assert_eq!(receipt["sha"], sha);
    assert_eq!(receipt["source_generation"], gen);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr7_01_sync_multiprocess_race_legacy() {
    run_sync_race_case("legacy");
}

#[test]
fn cr7_01_sync_multiprocess_race_chunk_pool() {
    run_sync_race_case("chunk_pool");
}

#[test]
fn cr7_02_chunk_pool_source_for_record_validates_manifest_header_only() {
    let root = temp_dir("cr7_02_hdr");
    let store = SourceStore::open(&root);
    let auth = auth_for(&["pj-a"]);
    let body = "# Header Check\n\n## Prompt:\n\n".to_string() + &"header check data\n".repeat(120);
    let reg = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "h.md", "content_utf8": body, "scope_id": "pj-a", "memory_id": "m-hdr", "storage_mode": "chunk_pool"}),
    )
    .unwrap();
    let sha = reg["source_sha256"].as_str().unwrap();
    let rec = store.find_record_by_memory_id("m-hdr").unwrap().unwrap();
    let man_path = root.join("scopes/pj-a/manifests").join(format!("{sha}.mlac"));
    let orig_man = fs::read(&man_path).unwrap();

    // Corrupt input_sha256 byte in manifest header -> MUST reject at open time
    let mut bad_sha = orig_man.clone();
    bad_sha[10] ^= 0xFF;
    fs::write(&man_path, &bad_sha).unwrap();
    assert!(store.source_for_record(&rec).is_err());

    // Corrupt physical_layout_version in manifest header -> MUST reject at open time
    let mut bad_layout = orig_man.clone();
    bad_layout[6] = 99;
    fs::write(&man_path, &bad_layout).unwrap();
    assert!(store.source_for_record(&rec).is_err());

    // Corrupt raw_len in manifest header -> MUST reject at open time
    let mut bad_len = orig_man.clone();
    bad_len[41] ^= 0x01;
    fs::write(&man_path, &bad_len).unwrap();
    assert!(store.source_for_record(&rec).is_err());

    // Restore valid manifest -> open succeeds and returns verified byte_len
    fs::write(&man_path, &orig_man).unwrap();
    let doc = store.source_for_record(&rec).unwrap();
    assert_eq!(doc.byte_len(), body.len() as u64);

    let _ = fs::remove_dir_all(&root);
}
