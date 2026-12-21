//! Comprehensive remediation verification tests for MLA-REFINE-005 / CR-005-P1B-001.
//! Covers:
//! - CR-06: Product path & MCP E2E integration (no duplicate original.*, dedup verified on disk)
//! - CR-07: GC grace period
//! - CR-08: Pre-migration free-space check (InsufficientSpace abort)
//! - CR-13: catalog/sources.idx rebuild does NOT revive forgotten sources
//! - CR-14: Real multi-process OS concurrency (spawned child processes via current_exe)
//! - CR-15: AuthContext scope isolation across MCP tools
//! - BitOrder / valid_bit_len exact preservation on chunk_pool-backed SourceDocument

use memlib2ai_core::bits::BitRange;
use memlib2ai_core::chunk_pool::{available_disk_bytes, ChunkPoolError, ChunkPoolStore};
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, SourceError, SourceStore};
use serde_json::json;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_cr_int_{}_{}_{}",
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
    out.push_str("# Doc Header\n\n## Prompt:\n\n");
    let mut i = 0usize;
    while out.len() < target_bytes {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.push_str(&format!(
            "line-{i:05} seed={seed} payload={:012x} marker=NEEDLE_{:03}\n",
            x & 0xFFFF_FFFF_FFFF,
            i % 100
        ));
        i += 1;
    }
    out.truncate(target_bytes);
    out
}

fn dir_size(path: &std::path::Path) -> u64 {
    if !path.exists() {
        return 0;
    }
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(rd) = fs::read_dir(d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if let Ok(m) = e.metadata() {
                    total += m.len();
                }
            }
        }
    }
    total
}

#[test]
fn cr06_cr15_mcp_e2e_chunk_pool_dedup_auth_and_bit_order() {
    let root = temp_dir("mcp_e2e");
    let store = SourceStore::open(&root);
    let auth_a = AuthContext {
        subject: "client-a".into(),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: vec!["pj-a".into()],
    };
    let auth_b = AuthContext {
        subject: "client-b".into(),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: vec!["pj-b".into()],
    };

    let base = make_doc(10, 64 * 1024);
    let mut rev = base.clone();
    rev.insert_str(4000, "\n# INSERTED REV2 SECTION\n");

    // Client B cannot register into pj-a
    let denied_reg = dispatch_tool(
        &store,
        &auth_b,
        "mla_register",
        json!({
            "path": "notes/v1.md",
            "content_utf8": base,
            "scope_id": "pj-a",
            "storage_mode": "chunk_pool"
        }),
    );
    assert!(denied_reg.is_err());
    assert_eq!(denied_reg.unwrap_err().code, "FORBIDDEN");

    // Client A registers v1 and revised v2 via MCP into chunk_pool
    let r1 = dispatch_tool(
        &store,
        &auth_a,
        "mla_register",
        json!({
            "path": "notes/v1.md",
            "content_utf8": base,
            "scope_id": "pj-a",
            "storage_mode": "chunk_pool"
        }),
    )
    .unwrap();
    let sha1 = r1["source_sha256"].as_str().unwrap().to_string();
    let mid1 = r1["memory_id"].as_str().unwrap().to_string();
    let gen1 = r1["source_generation"].as_str().unwrap().to_string();
    assert_eq!(r1["storage_backend"], "chunk_pool");
    assert_eq!(r1["scope_id"], "pj-a");
    // No duplicate original.* written under sources/<sha>/
    assert!(
        !root.join("sources").join(&sha1).exists(),
        "CR-06: chunk_pool registration must NOT duplicate sources/<sha>/original.*"
    );

    let r2 = dispatch_tool(
        &store,
        &auth_a,
        "mla_register",
        json!({
            "path": "notes/v2.md",
            "content_utf8": rev,
            "scope_id": "pj-a",
            "storage_mode": "chunk_pool"
        }),
    )
    .unwrap();
    let sha2 = r2["source_sha256"].as_str().unwrap().to_string();
    let gen2 = r2["source_generation"].as_str().unwrap().to_string();
    assert!(!root.join("sources").join(&sha2).exists());

    // Physical dedup check: scopes/pj-a must be strictly smaller than raw sum
    let pool_bytes = dir_size(&root.join("scopes/pj-a"));
    let raw_sum = (base.len() + rev.len()) as u64;
    assert!(
        pool_bytes < raw_sum,
        "CR-06: physical pool bytes ({pool_bytes}) must be < raw sum ({raw_sum})"
    );
    eprintln!(
        "CR-06 MCP E2E: raw_sum={raw_sum}B, scopes/pj-a={pool_bytes}B, ratio={:.3}x",
        pool_bytes as f64 / raw_sum as f64
    );

    // Client A can list, find, inspect, search, read (RAW range), verify
    let list_a = dispatch_tool(&store, &auth_a, "mla_list_sources", json!({})).unwrap();
    assert_eq!(list_a["sources"].as_array().unwrap().len(), 2);

    let find_a = dispatch_tool(&store, &auth_a, "mla_find_sources", json!({"query": "v2.md"})).unwrap();
    assert_eq!(find_a["sources"].as_array().unwrap().len(), 1);

    let insp_a = dispatch_tool(&store, &auth_a, "mla_inspect", json!({"sha": sha2})).unwrap();
    assert_eq!(insp_a["storage_backend"], "chunk_pool");
    assert_eq!(insp_a["scope_id"], "pj-a");

    let search_a = dispatch_tool(
        &store,
        &auth_a,
        "mla_search",
        json!({"sha": sha2, "needle_utf8": "INSERTED REV2 SECTION"}),
    )
    .unwrap();
    assert!(!search_a["matches"].as_array().unwrap().is_empty());

    let read_a = dispatch_tool(
        &store,
        &auth_a,
        "mla_read",
        json!({"sha": sha2, "resolution": "RAW", "start": 3990, "end": 4040}),
    )
    .unwrap();
    let read_bytes: Vec<u8> = read_a["bytes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u8)
        .collect();
    assert_eq!(read_bytes, &rev.as_bytes()[3990..4040]);

    let ver_a = dispatch_tool(
        &store,
        &auth_a,
        "mla_verify",
        json!({"sha": sha2, "expected_generation": gen2}),
    )
    .unwrap();
    assert_eq!(ver_a["verified"], true);

    // Exact BitOrder / valid_bit_len preserved through SourceDocument
    let doc2 = store.source(&sha2).unwrap();
    let bits = doc2.read_bit_range(BitRange::new(3, 19).unwrap()).unwrap();
    assert_eq!(bits.valid_bit_len(), 16);
    assert_eq!(bits.order, memlib2ai_core::BitOrder::Msb0);

    // CR-15: Client B (scope pj-b) MUST be denied across every read/inspect/verify tool
    let list_b = dispatch_tool(&store, &auth_b, "mla_list_sources", json!({})).unwrap();
    assert_eq!(list_b["sources"].as_array().unwrap().len(), 0);
    for (tool, args) in [
        ("mla_inspect", json!({"sha": sha1})),
        ("mla_search", json!({"sha": sha1, "needle_utf8": "Doc"})),
        ("mla_read", json!({"sha": sha1, "resolution": "RAW", "start": 0, "end": 16})),
        ("mla_verify", json!({"sha": sha1, "expected_generation": gen1})),
    ] {
        let err = dispatch_tool(&store, &auth_b, tool, args).unwrap_err();
        assert_eq!(err.code, "FORBIDDEN", "CR-15: {tool} must forbid cross-scope access");
    }

    // forget_source removes access AND marks ChunkPoolStore memory forgotten
    store.forget_source(&sha1, &[]).unwrap();
    assert!(matches!(store.source(&sha1), Err(SourceError::SourceForgotten(_))));
    let pool = ChunkPoolStore::open(&root);
    assert!(matches!(
        pool.restore_full("pj-a", &mid1),
        Err(ChunkPoolError::MemoryForgotten(_))
    ));
    // Re-registration stays blocked
    let rereg = dispatch_tool(
        &store,
        &auth_a,
        "mla_register",
        json!({
            "path": "notes/v1.md",
            "content_utf8": base,
            "scope_id": "pj-a",
            "storage_mode": "chunk_pool"
        }),
    );
    assert!(rereg.is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr07_gc_grace_period_preserves_recent_unreferenced_objects() {
    let root = temp_dir("cr07_grace");
    let pool = ChunkPoolStore::open(&root);
    let data = make_doc(77, 24 * 1024);
    pool.put("s1", "m1", None, "d.md", data.as_bytes(), None).unwrap();
    pool.forget_logical("s1", "m1", "test").unwrap();

    // Grace period of 3600s MUST skip newly forgotten chunks and manifests
    let rep_grace = pool
        .gc_unreferenced_with_grace("s1", &HashSet::new(), 3600, false)
        .unwrap();
    assert_eq!(rep_grace.removed_chunks, 0);
    assert_eq!(rep_grace.removed_manifests, 0);
    assert!(rep_grace.skipped_grace_chunks >= 1);
    assert!(rep_grace.skipped_grace_manifests >= 1);

    // Grace period of 0s removes them immediately
    let rep_now = pool
        .gc_unreferenced_with_grace("s1", &HashSet::new(), 0, false)
        .unwrap();
    assert!(rep_now.removed_chunks >= 1);
    assert!(rep_now.removed_manifests >= 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr08_migration_aborts_before_write_when_space_insufficient() {
    let root = temp_dir("cr08_space");
    let pool = ChunkPoolStore::open(&root);
    let avail = available_disk_bytes(&root).unwrap();
    assert!(avail > 0);
    let items = vec![(
        "m1".to_string(),
        "a.md".to_string(),
        make_doc(12, 8 * 1024).into_bytes(),
    )];
    let ckpt = root.join("ckpt.json");

    // Reserve more than available disk -> must abort with InsufficientSpace before writing anything
    let err = pool
        .migrate_batch_with_space_check("s1", &items, &ckpt, 10, false, avail.saturating_add(1_000_000))
        .unwrap_err();
    assert!(matches!(err, ChunkPoolError::InsufficientSpace { .. }));
    assert!(!ckpt.exists());
    assert!(!root.join("scopes/s1/memories.jsonl").exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr13_sources_idx_rebuild_never_revives_forgotten_source() {
    let root = temp_dir("cr13_idx");
    let store = SourceStore::open(&root);
    let input = root.join("secret.md");
    fs::write(&input, make_doc(31, 4096)).unwrap();
    let reg = store.register_file(&input).unwrap();
    store.forget_source(&reg.source_sha256, &[]).unwrap();

    // Delete and then corrupt catalog/sources.idx to force rebuild from sources.jsonl
    let idx = root.join("catalog/sources.idx");
    let _ = fs::remove_file(&idx);
    assert!(matches!(store.source(&reg.source_sha256), Err(SourceError::SourceForgotten(_))));
    fs::write(&idx, b"GARBAGE_INDEX").unwrap();
    assert!(matches!(store.source(&reg.source_sha256), Err(SourceError::SourceForgotten(_))));
    assert!(matches!(store.register_file(&input), Err(SourceError::SourceForgotten(_))));

    let _ = fs::remove_dir_all(&root);
}

/// Worker entry point for the real multi-process OS concurrency test below.
#[test]
fn cr14_multiprocess_child_worker() {
    let Ok(store_root) = std::env::var("MLA_MP_ROOT") else {
        return; // skipped when not invoked as child worker
    };
    let worker_id: u64 = std::env::var("MLA_MP_ID").unwrap().parse().unwrap();
    let pool = ChunkPoolStore::open(&store_root);
    for i in 0..4u64 {
        let mid = format!("proc-{worker_id}-{i}");
        let body = make_doc(1000 * worker_id + i, 20 * 1024).into_bytes();
        pool.put("mp", &mid, None, &format!("mp/{mid}.md"), &body, None).unwrap();
        let got = pool.restore_full("mp", &mid).unwrap();
        assert_eq!(sha256_hex(&got), sha256_hex(&body));
        let _ = pool.gc_unreferenced_with_grace("mp", &HashSet::new(), 60, false).unwrap();
    }
}

#[test]
fn cr14_real_multiprocess_concurrent_put_restore_gc() {
    let root = temp_dir("cr14_mp");
    let exe = std::env::current_exe().unwrap();
    let mut children = Vec::new();
    for wid in 1..=4u64 {
        let child = Command::new(&exe)
            .arg("--exact")
            .arg("cr14_multiprocess_child_worker")
            .arg("--nocapture")
            .env("MLA_MP_ROOT", &root)
            .env("MLA_MP_ID", wid.to_string())
            .spawn()
            .unwrap();
        children.push(child);
    }
    for mut c in children {
        let status = c.wait().unwrap();
        assert!(status.success(), "CR-14: child process failed: {status}");
    }
    let pool = ChunkPoolStore::open(&root);
    for wid in 1..=4u64 {
        for i in 0..4u64 {
            let mid = format!("proc-{wid}-{i}");
            let expected = make_doc(1000 * wid + i, 20 * 1024).into_bytes();
            assert_eq!(pool.restore_full("mp", &mid).unwrap(), expected);
        }
    }
    let _ = fs::remove_dir_all(&root);
}
