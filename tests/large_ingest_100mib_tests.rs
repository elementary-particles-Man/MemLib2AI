use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, SourceStore};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

fn auth() -> AuthContext {
    AuthContext { subject: "test".into(), permissions: vec![PermissionClass::Read, PermissionClass::Register], allowed_scopes: vec!["*".into()] }
}
fn vmhwm_kb() -> u64 {
    fs::read_to_string("/proc/self/status").unwrap()
        .lines().find(|l| l.starts_with("VmHWM:")).unwrap_or("VmHWM:\t0 kB")
        .split_whitespace().nth(1).unwrap_or("0").parse().unwrap_or(0)
}
fn b64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = ((c[0] as u32) << 16) | (( (*c.get(1).unwrap_or(&0)) as u32) << 8) | (*c.get(2).unwrap_or(&0) as u32);
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { A[n as usize & 63] as char } else { '=' });
    }
    out
}
#[test]
fn large_ingest_100mib_rss_bounded() {
    let root = std::env::temp_dir().join(format!("mla_li100_{}_{}", std::process::id(), SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&root).unwrap();
    let store = SourceStore::open(&root);
    let size = 100 * 1024 * 1024usize;
    let mut data = vec![0u8; size];
    let mut x: u64 = 0x9e3779b97f4a7c15;
    for b in data.iter_mut() { x ^= x << 13; x ^= x >> 17; x ^= x << 5; *b = (x >> 24) as u8; }
    let sha = sha256_hex(&data);
    let before = vmhwm_kb();
    let begin = dispatch_tool(&store, &auth(), "mla_register_begin",
        json!({"path": "big100.bin", "total_bytes": size, "expected_sha256": sha, "chunk_size_bytes": 1024*1024, "scope_id": "default", "memory_id": "li100"}))
        .expect("begin");
    let uid = begin["upload_id"].as_str().unwrap().to_string();
    let cs = 1024 * 1024;
    for i in 0..(size / cs) {
        dispatch_tool(&store, &auth(), "mla_register_chunk",
            json!({"upload_id": uid, "chunk_index": i, "content_base64": b64(&data[i*cs..(i+1)*cs])})).expect("chunk");
    }
    let commit = dispatch_tool(&store, &auth(), "mla_register_commit", json!({"upload_id": uid})).expect("commit");
    assert_eq!(commit["status"], "committed");
    assert_eq!(commit["byte_len"], size as u64);
    // Spot-check first and last 1MiB ranges via RAW readback.
    for (s, e) in [(0usize, cs), (size - cs, size)] {
        let r = dispatch_tool(&store, &auth(), "mla_read",
            json!({"sha": sha, "resolution": "RAW", "start": s, "end": e, "scope_id": "default", "memory_id": "li100"})).expect("read");
        let bytes: Vec<u8> = r["bytes"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as u8).collect();
        assert_eq!(bytes, data[s..e]);
    }
    let after = vmhwm_kb();
    eprintln!("LI100 VmHWM before={}kB after={}kB growth={}kB", before, after, after.saturating_sub(before));
    // The client-side `data` vector itself is 100MiB; the assertion guards server-side
    // growth beyond one full copy (commit must not add a second 100MiB copy).
    assert!(after < before + 150_000, "VmHWM growth too large: {}", after - before);
    let _ = fs::remove_dir_all(&root);
}
