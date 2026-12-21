//! CR-005-P1B-006 integration & real OS process race tests:
//! - CR6-02: post-open forget immediately blocks read_byte_range() on both legacy and chunk_pool
//! - CR6-02: real OS child process racing forget + GC vs continuous reads (no wrong bytes, no wrong receipt)

use memlib2ai_core::chunk_pool::ChunkPoolStore;
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, ByteRange, SourceError, SourceStore};
use serde_json::json;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_cr6_int_{}_{}_{}",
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

#[test]
fn cr6_02_post_open_forget_blocks_read_on_legacy_and_chunk_pool() {
    let root = temp_dir("cr6_02_post_open");
    let store = SourceStore::open(&root);
    let auth = auth_for(&["pj-a"]);

    // 1. Legacy scoped
    let leg_body = "# Legacy Post Open\n\n## Prompt:\n\n0123456789abcdef\n";
    let r_leg = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "l.md", "content_utf8": leg_body, "scope_id": "pj-a", "memory_id": "l-1", "storage_mode": "legacy"}),
    )
    .unwrap();
    let doc_leg = store.source_by_memory_id("pj-a", r_leg["memory_id"].as_str().unwrap()).unwrap();
    store.forget_memory("pj-a", "l-1", "post-open forget").unwrap();
    assert!(matches!(
        doc_leg.read_byte_range(ByteRange::new(0, 8).unwrap()),
        Err(SourceError::SourceForgotten(_))
    ));

    // 2. Chunk pool
    let cp_body = "# CP Post Open\n\n## Prompt:\n\n".to_string() + &"chunk data 0123456789\n".repeat(100);
    let r_cp = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "c.md", "content_utf8": cp_body, "scope_id": "pj-a", "memory_id": "c-1", "storage_mode": "chunk_pool"}),
    )
    .unwrap();
    let doc_cp = store.source_by_memory_id("pj-a", r_cp["memory_id"].as_str().unwrap()).unwrap();
    store.forget_memory("pj-a", "c-1", "post-open forget").unwrap();
    assert!(doc_cp.read_byte_range(ByteRange::new(0, 16).unwrap()).is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr6_02_mp_race_reader_worker() {
    let Ok(root) = std::env::var("MLA_CR6_RACE_ROOT") else {
        return;
    };
    let expected_sha = std::env::var("MLA_CR6_RACE_SHA").unwrap();
    let store = SourceStore::open(&root);
    let doc_opt = store.source_by_memory_id("pj-race", "m-target").ok();
    for _ in 0..30 {
        match doc_opt.as_ref() {
            Some(doc) => match doc.read_byte_range(ByteRange::new(0, doc.byte_len()).unwrap()) {
                Ok(bytes) => {
                    // MUST never return bytes of a different original!
                    assert_eq!(sha256_hex(&bytes), expected_sha);
                }
                Err(_) => {
                    // Forgotten or GC'd -> consistent failure, stop reading.
                    break;
                }
            },
            None => break,
        }
        std::thread::yield_now();
    }
}

#[test]
fn cr6_02_real_multiprocess_forget_gc_vs_reader_race() {
    let root = temp_dir("cr6_02_mp_race");
    let store = SourceStore::open(&root);
    let auth = auth_for(&["pj-race"]);
    let body = "# Race Doc\n\n## Prompt:\n\n".to_string() + &"race payload 0123456789\n".repeat(120);
    let sha = sha256_hex(body.as_bytes());
    dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "race.md", "content_utf8": body, "scope_id": "pj-race", "memory_id": "m-target", "storage_mode": "chunk_pool"}),
    )
    .unwrap();

    let exe = std::env::current_exe().unwrap();
    let mut reader = Command::new(&exe)
        .arg("--exact")
        .arg("cr6_02_mp_race_reader_worker")
        .env("MLA_CR6_RACE_ROOT", &root)
        .env("MLA_CR6_RACE_SHA", &sha)
        .spawn()
        .unwrap();

    // Concurrently forget and run real GC
    store.forget_memory("pj-race", "m-target", "race forget").unwrap();
    let pool = ChunkPoolStore::open(&root);
    let _ = pool.gc_unreferenced_with_grace("pj-race", &HashSet::new(), 0, false).unwrap();

    assert!(reader.wait().unwrap().success());
    // After forget completes, new reads MUST be denied
    assert!(store.source_by_memory_id("pj-race", "m-target").is_err());

    let _ = fs::remove_dir_all(&root);
}
