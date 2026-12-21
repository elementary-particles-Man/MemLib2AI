//! Pre-fix reproduction tests for MLA-REFINE-005 / CR-005-P1B-001.
//! These tests were written first to reproduce defects in commit 825c8ed
//! and must PASS after remediation.

use memlib2ai_core::chunk_pool::{
    ChunkPoolError, ChunkPoolStore, CompactManifest,
};
use memlib2ai_core::source::sha256_hex;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_cr_repro_{}_{}_{}",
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

fn make_text_block(seed: u64, target_bytes: usize) -> Vec<u8> {
    let mut x = seed ^ 0x9E37_79B9_7F4A_7C15;
    let mut out = Vec::with_capacity(target_bytes + 128);
    let mut i = 0usize;
    while out.len() < target_bytes {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let line = format!(
            "[2026-12-22T06:{:02}:{:02}Z] blk={} key=k{} id={:06} val={:012x}\n",
            i % 60,
            (i * 7) % 60,
            i / 16,
            i % 64,
            i,
            x & 0xFFFF_FFFF_FFFF
        );
        out.extend_from_slice(line.as_bytes());
        i += 1;
    }
    out.truncate(target_bytes);
    out
}

#[test]
fn cr01_gc_must_fail_closed_on_missing_or_corrupt_manifest() {
    let root = temp_dir("cr01");
    let pool = ChunkPoolStore::open(&root);
    let a = make_text_block(1, 24 * 1024);
    let r = pool.put("s1", "m1", None, "a.md", &a, None).unwrap();
    let man_path = root
        .join("scopes/s1/manifests")
        .join(format!("{}.mlac", r.input_sha256));

    // Delete manifest for live memory -> GC MUST abort with Err (never delete live chunks)
    let saved_manifest = fs::read(&man_path).unwrap();
    fs::remove_file(&man_path).unwrap();
    assert!(
        pool.gc_unreferenced("s1", &HashSet::new(), false).is_err(),
        "CR-01: GC must fail closed when live manifest is missing"
    );

    // Corrupt manifest for live memory -> GC MUST abort with Err
    fs::write(&man_path, b"CORRUPT").unwrap();
    assert!(
        pool.gc_unreferenced("s1", &HashSet::new(), false).is_err(),
        "CR-01: GC must fail closed when live manifest is corrupt"
    );

    // Restore valid manifest, corrupt memories.jsonl -> GC MUST abort with Err
    fs::write(&man_path, &saved_manifest).unwrap();
    let mem_path = root.join("scopes/s1/memories.jsonl");
    fs::write(&mem_path, b"{not-valid-json\n").unwrap();
    assert!(
        pool.gc_unreferenced("s1", &HashSet::new(), false).is_err(),
        "CR-01: GC must fail closed when catalog/memories.jsonl is corrupt"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr02_repeated_compressed_chunk_in_same_doc_roundtrips() {
    let root = temp_dir("cr02");
    let pool = ChunkPoolStore::open(&root);

    // Seed scope with a 256 KiB doc so Fixed16kZstd/Cdc4kZstd beats WholeZstd via chunk reuse.
    let seed_doc = make_text_block(7, 256 * 1024);
    let _ = pool.put("s1", "seed", None, "seed.md", &seed_doc, None).unwrap();
    // Put a second doc referencing seed_doc to populate chunked pool entries.
    let mut seed2 = seed_doc.clone();
    seed2.extend_from_slice(&make_text_block(9, 16 * 1024));
    let _ = pool.put("s1", "seed2", None, "seed2.md", &seed2, None).unwrap();

    // Build a document that starts with seed_doc (16 x 16 KiB chunks already in pool!)
    // and appends an identical 16 KiB compressible block repeated 2 times.
    let block = make_text_block(42, 16 * 1024);
    let mut repeated = Vec::with_capacity(seed_doc.len() + block.len() * 2);
    repeated.extend_from_slice(&seed_doc);
    repeated.extend_from_slice(&block);
    repeated.extend_from_slice(&block);
    let r = pool.put("s1", "rep", None, "rep.md", &repeated, None).unwrap();
    let man = pool.load_manifest("s1", &r.input_sha256).unwrap();

    assert!(
        man.chunks.len() >= 2,
        "CR-02 test setup: expected chunked mode with repeated chunks, got {:?}",
        man.mode
    );

    // If chunked mode selected, duplicate entries must have identical (raw_len, stored_len, zstd_compressed).
    for pair in man.chunks.windows(2) {
        if pair[0].chunk_sha256 == pair[1].chunk_sha256 {
            assert_eq!(pair[0].stored_len, pair[1].stored_len);
            assert_eq!(pair[0].zstd_compressed, pair[1].zstd_compressed);
        }
    }

    // Must restore identically without ChunkCorrupt.
    let restored = pool.restore_full("s1", "rep").unwrap();
    assert_eq!(restored, repeated);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr03_migration_preserves_multiple_logical_memories_with_same_sha() {
    let root = temp_dir("cr03");
    let pool = ChunkPoolStore::open(&root);
    let shared = make_text_block(55, 20 * 1024);
    let items = vec![
        ("mem-a".to_string(), "a.md".to_string(), shared.clone()),
        ("mem-b".to_string(), "b.md".to_string(), shared.clone()),
    ];
    let ckpt = root.join("ckpt.json");

    let rep1 = pool.migrate_batch("s1", &items, &ckpt, 1, false).unwrap();
    assert_eq!(rep1.processed, 1);
    assert_eq!(rep1.remaining, 1, "CR-03: second logical memory with same SHA must remain");

    let rep2 = pool.migrate_batch("s1", &items, &ckpt, 10, false).unwrap();
    assert_eq!(rep2.processed, 1, "CR-03: second logical memory must be migrated");
    assert_eq!(rep2.remaining, 0);

    assert_eq!(pool.restore_full("s1", "mem-a").unwrap(), shared);
    assert_eq!(pool.restore_full("s1", "mem-b").unwrap(), shared);

    // Checkpoint from another scope must be rejected
    let err = pool.migrate_batch("s2", &items, &ckpt, 10, false);
    assert!(err.is_err(), "CR-03: mismatched checkpoint scope_id must fail");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr04_gc_removes_unreferenced_manifest_and_allows_new_logical_id_reregister() {
    let root = temp_dir("cr04");
    let pool = ChunkPoolStore::open(&root);
    let data = make_text_block(88, 24 * 1024);
    let r = pool.put("s1", "m-old", None, "old.md", &data, None).unwrap();
    let man_path = root
        .join("scopes/s1/manifests")
        .join(format!("{}.mlac", r.input_sha256));

    pool.forget_logical("s1", "m-old", "cleanup").unwrap();
    let gc = pool.gc_unreferenced("s1", &HashSet::new(), false).unwrap();
    assert!(gc.removed_chunks >= 1);
    assert!(!man_path.exists(), "CR-04: unreferenced manifest must be deleted by GC");

    // Forgotten logical ID stays forbidden
    assert!(matches!(
        pool.put("s1", "m-old", None, "old.md", &data, None),
        Err(ChunkPoolError::MemoryForgotten(_))
    ));

    // A new distinct logical ID with the same bytes must succeed and restore cleanly
    pool.put("s1", "m-new", None, "new.md", &data, None).unwrap();
    assert_eq!(sha256_hex(&pool.restore_full("s1", "m-new").unwrap()), sha256_hex(&data));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr05_cr10_manifest_validation_and_layout_version() {
    let root = temp_dir("cr05");
    let pool = ChunkPoolStore::open(&root);
    let data = make_text_block(101, 20 * 1024);
    let r = pool.put("s1", "m1", None, "doc.md", &data, None).unwrap();
    let man_path = root
        .join("scopes/s1/manifests")
        .join(format!("{}.mlac", r.input_sha256));

    // CR-10: Unsupported physical_layout_version must be rejected
    let mut bad_layout = fs::read(&man_path).unwrap();
    bad_layout[6] = 99;
    bad_layout[7] = 0;
    assert!(
        CompactManifest::from_bytes(&bad_layout).is_err(),
        "CR-10: unsupported physical_layout_version must be rejected"
    );

    // CR-05: Crafted huge chunk count must NOT panic (checked arithmetic)
    let mut overflow_man = fs::read(&man_path).unwrap();
    overflow_man[49..53].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(
        CompactManifest::from_bytes(&overflow_man).is_err(),
        "CR-05: crafted count overflow must return Err without panic"
    );

    // CR-05: Replacing manifest with another valid manifest (different input_sha256) must fail restore
    let other = make_text_block(202, 20 * 1024);
    let r2 = pool.put("s1", "m2", None, "other.md", &other, None).unwrap();
    let other_man_bytes = fs::read(
        root.join("scopes/s1/manifests")
            .join(format!("{}.mlac", r2.input_sha256)),
    )
    .unwrap();
    fs::write(&man_path, &other_man_bytes).unwrap();
    assert!(
        pool.restore_full("s1", "m1").is_err(),
        "CR-05: replaced manifest SHA mismatch must fail full restore"
    );
    assert!(
        pool.restore_range("s1", "m1", 0, 100).is_err(),
        "CR-05: replaced manifest SHA mismatch must fail range restore"
    );

    let _ = fs::remove_dir_all(&root);
}
