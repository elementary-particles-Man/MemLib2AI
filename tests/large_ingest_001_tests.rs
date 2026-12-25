use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, SourceStore};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

fn auth() -> AuthContext {
    AuthContext {
        subject: "test".into(),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: vec!["*".into()],
    }
}
fn temp_root(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mla_li001_{name}_{}_{}", std::process::id(), SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&d).unwrap();
    d
}
fn b64(data: &[u8]) -> String {
    const ALPHA: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = ((chunk[0] as u32) << 16) | (((*chunk.get(1).unwrap_or(&0)) as u32) << 8) | (*chunk.get(2).unwrap_or(&0) as u32);
        out.push(ALPHA[(n >> 18) as usize & 63] as char);
        out.push(ALPHA[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ALPHA[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHA[n as usize & 63] as char } else { '=' });
    }
    out
}
fn call(store: &SourceStore, name: &str, args: Value) -> Value {
    dispatch_tool(store, &auth(), name, args).unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn large_ingest_5mib_binary_out_of_order_duplicate_commit_idempotent_readback() {
    let root = temp_root("5mib");
    let store = SourceStore::open(&root);
    // Deterministic pseudo-random binary (high entropy, >4MiB).
    let mut data: Vec<u8> = Vec::with_capacity(5_242_880 + 123);
    let mut x: u32 = 0x1234_5678;
    for _ in 0..data.capacity() {
        x ^= x << 13; x ^= x >> 17; x ^= x << 5;
        data.push((x >> 24) as u8);
    }
    data.truncate(5_242_880 + 123);
    let sha = sha256_hex(&data);
    let begin = call(&store, "mla_register_begin", json!({
        "path": "test.bin", "total_bytes": data.len(), "expected_sha256": sha,
        "chunk_size_bytes": 1024 * 1024, "scope_id": "default", "memory_id": "li001-test"
    }));
    let upload_id = begin["upload_id"].as_str().unwrap().to_string();
    assert_eq!(begin["chunk_size_bytes"], 1024 * 1024);
    let chunk_size = 1024 * 1024usize;
    let n = (data.len() + chunk_size - 1) / chunk_size;
    // Out of order: send last chunk first, then 0..n-1, with one duplicate.
    let send = |idx: usize| -> Value {
        let s = idx * chunk_size;
        let e = (s + chunk_size).min(data.len());
        call(&store, "mla_register_chunk", json!({
            "upload_id": upload_id, "chunk_index": idx, "content_base64": b64(&data[s..e])
        }))
    };
    send(n - 1);
    for i in 0..n { send(i); }
    let dup = send(0);
    assert_eq!(dup["duplicate"], true);
    let status = call(&store, "mla_register_status", json!({"upload_id": upload_id}));
    assert_eq!(status["total_chunks"], n);
    assert!(status["next_chunk_index"].is_null());
    // Corrupt chunk (different bytes, same index) must be rejected.
    let bad = dispatch_tool(&store, &auth(), "mla_register_chunk",
        json!({"upload_id": upload_id, "chunk_index": 0, "content_base64": b64(&[1u8, 2, 3])})).unwrap_err();
    assert!(bad.to_string().contains("length mismatch") || bad.to_string().contains("duplicate"));
    let commit = call(&store, "mla_register_commit", json!({"upload_id": upload_id}));
    assert_eq!(commit["status"], "committed");
    assert_eq!(commit["source_sha256"], sha);
    assert_eq!(commit["byte_len"], data.len() as u64);
    // Idempotent second commit.
    let commit2 = call(&store, "mla_register_commit", json!({"upload_id": upload_id}));
    assert_eq!(commit2["status"], "committed");
    // Readback in 1MiB ranges; reassemble and verify SHA-256.
    let mut restored: Vec<u8> = Vec::new();
    let mut off = 0usize;
    while off < data.len() {
        let end = (off + 1024 * 1024).min(data.len());
        let r = call(&store, "mla_read", json!({"sha": sha, "resolution": "RAW", "start": off, "end": end, "scope_id": "default", "memory_id": "li001-test"}));
        let bytes: Vec<u8> = r["bytes"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as u8).collect();
        restored.extend_from_slice(&bytes);
        off = end;
    }
    assert_eq!(sha256_hex(&restored), sha);
    assert_eq!(restored, data);
    // Abort after commit must be rejected.
    assert!(dispatch_tool(&store, &auth(), "mla_register_abort", json!({"upload_id": upload_id})).is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn large_ingest_4mib_boundary() {
    // 4MiB boundary: 4MiB-1, 4MiB, 4MiB+1 all register as single originals.
    for size in [4_194_303usize, 4_194_304, 4_194_305] {
        let root = temp_root(&format!("4mib-{size}"));
        let store = SourceStore::open(&root);
        let data: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        let sha = sha256_hex(&data);
        let begin = call(&store, "mla_register_begin", json!({
            "path": "boundary.bin", "total_bytes": size, "expected_sha256": sha,
            "chunk_size_bytes": 1_048_576, "scope_id": "default", "memory_id": format!("li001-b-{size}")
        }));
        let upload_id = begin["upload_id"].as_str().unwrap().to_string();
        for i in 0..(size + 1_048_575) / 1_048_576 {
            let s = i * 1_048_576;
            let e = (s + 1_048_576).min(size);
            call(&store, "mla_register_chunk", json!({
                "upload_id": upload_id, "chunk_index": i, "content_base64": b64(&data[s..e])
            }));
        }
        let commit = call(&store, "mla_register_commit", json!({"upload_id": upload_id}));
        assert_eq!(commit["status"], "committed");
        assert_eq!(commit["byte_len"], size as u64);
        let _ = fs::remove_dir_all(&root);
    }
}

#[test]
fn large_ingest_abort_and_wrong_sha_commit_rejected() {
    let root = temp_root("abort");
    let store = SourceStore::open(&root);
    let data = vec![42u8; 100];
    let sha = sha256_hex(&data);
    let begin = call(&store, "mla_register_begin", json!({
        "path": "x.bin", "total_bytes": 100, "expected_sha256": sha, "chunk_size_bytes": 65536, "scope_id": "default", "memory_id": "li001-abort"
    }));
    let upload_id = begin["upload_id"].as_str().unwrap().to_string();
    call(&store, "mla_register_chunk", json!({"upload_id": upload_id, "chunk_index": 0, "content_base64": b64(&data)}));
    let aborted = call(&store, "mla_register_abort", json!({"upload_id": upload_id}));
    assert_eq!(aborted["status"], "aborted");
    assert!(dispatch_tool(&store, &auth(), "mla_register_status", json!({"upload_id": upload_id})).is_err());
    // Wrong expected SHA must fail at commit.
    let begin2 = call(&store, "mla_register_begin", json!({
        "path": "y.bin", "total_bytes": 100, "expected_sha256": "0".repeat(64), "chunk_size_bytes": 65536, "scope_id": "default", "memory_id": "li001-wrong"
    }));
    let uid2 = begin2["upload_id"].as_str().unwrap().to_string();
    call(&store, "mla_register_chunk", json!({"upload_id": uid2, "chunk_index": 0, "content_base64": b64(&data)}));
    assert!(dispatch_tool(&store, &auth(), "mla_register_commit", json!({"upload_id": uid2})).is_err());
    let _ = fs::remove_dir_all(&root);
}
