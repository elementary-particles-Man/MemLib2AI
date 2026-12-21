use memlib2ai_core::chunk_pool::{
    ChunkPoolError, ChunkPoolStore, CompactManifest, StorageMode, CHUNK_ENTRY_BYTES, HEADER_BYTES,
};
use memlib2ai_core::source::sha256_hex;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mla_p1b_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

fn make_text_doc(seed: u64, target_bytes: usize) -> Vec<u8> {
    let mut rng = seed ^ 0x9E37_79B9_7F4A_7C15;
    let mut out = Vec::with_capacity(target_bytes + 128);
    let mut i = 0usize;
    while out.len() < target_bytes {
        let v = xorshift64(&mut rng);
        let line = format!(
            "[2026-12-22T05:{:02}:{:02}Z] sec={} key=k{} id={:06} note=memory-record payload={:012x}\n",
            i % 60,
            (i * 7) % 60,
            i / 16,
            i % 64,
            i,
            v & 0xFFFF_FFFF_FFFF
        );
        out.extend_from_slice(line.as_bytes());
        i += 1;
    }
    out.truncate(target_bytes);
    out
}

#[test]
fn mopt_01_02_03_hybrid_selection_compact_manifest_and_range_read() {
    let root = temp_dir("hybrid_selection");
    let pool = ChunkPoolStore::open(&root);

    // First compressed media -> Passthrough
    let mut fake_zstd = vec![0x28, 0xB5, 0x2F, 0xFD];
    fake_zstd.extend_from_slice(&vec![0xAB; 32_768]);
    let r_comp = pool
        .put("pj-a", "mem-comp", Some("pj-a"), "blob.zst", &fake_zstd, None)
        .unwrap();
    assert_eq!(r_comp.selected_mode, StorageMode::Passthrough);

    // Small doc (< 16KiB) -> WholeZstd
    let small = make_text_doc(11, 2048);
    let r_small = pool
        .put("pj-a", "mem-small", Some("pj-a"), "small.md", &small, None)
        .unwrap();
    assert_eq!(r_small.selected_mode, StorageMode::WholeZstd);

    // First large text doc in scope -> WholeZstd (pool empty / avoid unconditional chunking)
    let base = make_text_doc(42, 128 * 1024);
    let r_base = pool
        .put("pj-a", "mem-v1", Some("pj-a"), "design/v1.md", &base, None)
        .unwrap();
    assert_eq!(r_base.selected_mode, StorageMode::WholeZstd);
    let man_base = pool.load_manifest("pj-a", &r_base.input_sha256).unwrap();
    assert_eq!(man_base.encoded_len(), HEADER_BYTES + man_base.chunks.len() * CHUNK_ENTRY_BYTES);

    // Second revised doc with insertion near beginning -> chunked dedup wins gain gate
    let mut rev = Vec::with_capacity(base.len() + 64);
    rev.extend_from_slice(&base[..5000]);
    rev.extend_from_slice(b"\n# INSERTED SECTION v2\n");
    rev.extend_from_slice(&base[5000..]);
    let r_rev = pool
        .put("pj-a", "mem-v2", Some("pj-a"), "design/v2.md", &rev, None)
        .unwrap();
    assert!(
        matches!(r_rev.selected_mode, StorageMode::Cdc4kZstd | StorageMode::Fixed16kZstd),
        "expected chunked mode, got {:?}",
        r_rev.selected_mode
    );
    assert!(r_rev.total_added_bytes < rev.len() as u64);

    // Exact same content under second logical memory_id shares physical chunks
    let r_alias = pool
        .put("pj-a", "mem-v2-alias", Some("pj-a"), "copy/v2-copy.md", &rev, None)
        .unwrap();
    assert_eq!(r_alias.input_sha256, r_rev.input_sha256);

    // Compact binary manifest roundtrip
    let man = pool.load_manifest("pj-a", &r_rev.input_sha256).unwrap();
    let roundtrip = CompactManifest::from_bytes(&man.to_bytes()).unwrap();
    assert_eq!(roundtrip, man);

    // Full restore & cross-boundary RAW range read
    assert_eq!(pool.restore_full("pj-a", "mem-v2").unwrap(), rev);
    let range = pool.restore_range("pj-a", "mem-v2", 4000, 9000).unwrap();
    assert_eq!(range, &rev[4000..9000]);

    // Non-byte-aligned input must be rejected (keep CompressionStore path)
    let err = pool
        .put("pj-a", "mem-bits", Some("pj-a"), "bits.bin", &small, Some(small.len() as u64 * 8 - 3))
        .unwrap_err();
    assert!(matches!(err, ChunkPoolError::NonByteAligned { .. }));

    let usage = pool.scope_disk_usage("pj-a");
    eprintln!(
        "P1-B selection_us: base={}us rev={}us mode={:?} reused={} new={} manifest={}B delta={}B scope_usage={:?}",
        r_base.selection_elapsed_us,
        r_rev.selection_elapsed_us,
        r_rev.selected_mode,
        r_rev.reused_chunks,
        r_rev.new_chunks,
        r_rev.manifest_bytes,
        r_rev.delta_stored_bytes,
        usage
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mopt_04_corrupt_chunk_detected_and_not_returned() {
    let root = temp_dir("corrupt_chunk");
    let pool = ChunkPoolStore::open(&root);
    let data = make_text_doc(99, 32 * 1024);
    let r = pool
        .put("pj-a", "mem-1", None, "doc.md", &data, None)
        .unwrap();
    let man = pool.load_manifest("pj-a", &r.input_sha256).unwrap();
    let csha = man.chunks[0].chunk_sha256;
    let hex: String = csha.iter().map(|b| format!("{b:02x}")).collect();
    let chunk_path = root.join("scopes/pj-a/chunks").join(&hex[..2]).join(&hex);

    // Corrupt chunk bytes on disk
    let mut stored = fs::read(&chunk_path).unwrap();
    let last = stored.len() - 1;
    stored[last] ^= 0xFF;
    fs::write(&chunk_path, &stored).unwrap();

    assert!(pool.restore_full("pj-a", "mem-1").is_err());
    assert!(pool.restore_range("pj-a", "mem-1", 0, 100).is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mopt_07_08_13_logical_forget_scope_isolation_and_gc() {
    let root = temp_dir("forget_gc_scope");
    let pool = ChunkPoolStore::open(&root);
    let shared = make_text_doc(123, 64 * 1024);

    let r1 = pool.put("scope-a", "m-1", None, "a.md", &shared, None).unwrap();
    let _r2 = pool.put("scope-a", "m-2", None, "b.md", &shared, None).unwrap();
    // Separate scope cannot see scope-a's memory
    assert!(matches!(
        pool.restore_full("scope-b", "m-1"),
        Err(ChunkPoolError::MemoryNotFound(_))
    ));

    // Forget only m-1: m-1 blocked, m-2 still fully recoverable
    pool.forget_logical("scope-a", "m-1", "user request").unwrap();
    assert!(matches!(
        pool.restore_full("scope-a", "m-1"),
        Err(ChunkPoolError::MemoryForgotten(_))
    ));
    // Re-registering forgotten memory_id is forbidden (no revival)
    assert!(matches!(
        pool.put("scope-a", "m-1", None, "a.md", &shared, None),
        Err(ChunkPoolError::MemoryForgotten(_))
    ));
    assert_eq!(pool.restore_full("scope-a", "m-2").unwrap(), shared);

    // GC while m-2 is still live removes 0 chunks
    let gc_live = pool.gc_unreferenced("scope-a", &HashSet::new(), false).unwrap();
    assert_eq!(gc_live.removed_chunks, 0);

    // Forget m-2, then protect chunk via active_pin -> still 0 removed
    let man = pool.load_manifest("scope-a", &r1.input_sha256).unwrap();
    let csha_hex: String = man.chunks[0].chunk_sha256.iter().map(|b| format!("{b:02x}")).collect();
    pool.forget_logical("scope-a", "m-2", "cleanup").unwrap();
    let mut pins = HashSet::new();
    pins.insert(csha_hex.clone());
    let gc_pinned = pool.gc_unreferenced("scope-a", &pins, false).unwrap();
    assert_eq!(gc_pinned.removed_chunks, 0);

    // Dry-run sees candidate, real GC removes it
    let gc_dry = pool.gc_unreferenced("scope-a", &HashSet::new(), true).unwrap();
    assert!(gc_dry.candidates_to_remove >= 1);
    assert_eq!(gc_dry.removed_chunks, 0);
    let gc_real = pool.gc_unreferenced("scope-a", &HashSet::new(), false).unwrap();
    assert_eq!(gc_real.removed_chunks, gc_dry.candidates_to_remove);
    assert!(gc_real.reclaimed_bytes > 0);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mopt_05_06_resumable_migration_and_concurrent_ops() {
    let root = temp_dir("migrate_conc");
    let pool = Arc::new(ChunkPoolStore::open(&root));

    let items: Vec<(String, String, Vec<u8>)> = (0..5)
        .map(|i| (format!("mig-{i}"), format!("mig/{i}.md"), make_text_doc(700 + i, 24 * 1024)))
        .collect();
    let ckpt = root.join("migration-ckpt.json");

    // Dry-run writes nothing
    let dry = pool.migrate_batch("mig", &items, &ckpt, 2, true).unwrap();
    assert_eq!(dry.processed, 2);
    assert_eq!(dry.remaining, 3);
    assert!(!ckpt.exists());

    // First batch of 2
    let b1 = pool.migrate_batch("mig", &items, &ckpt, 2, false).unwrap();
    assert_eq!(b1.processed, 2);
    assert_eq!(b1.remaining, 3);

    // Resume next batch of 10 -> finishes remaining 3
    let b2 = pool.migrate_batch("mig", &items, &ckpt, 10, false).unwrap();
    assert_eq!(b2.skipped_already_done, 2);
    assert_eq!(b2.processed, 3);
    assert_eq!(b2.remaining, 0);

    // Verify all 5 match original SHA-256
    for (mid, _, raw) in &items {
        assert_eq!(sha256_hex(&pool.restore_full("mig", mid).unwrap()), sha256_hex(raw));
    }

    // Concurrent puts + reads + GC stay consistent
    let handles: Vec<_> = (0..6)
        .map(|t| {
            let p = Arc::clone(&pool);
            thread::spawn(move || {
                let mid = format!("conc-{t}");
                let body = make_text_doc(900 + t, 20 * 1024);
                p.put("conc", &mid, None, &format!("c/{t}.md"), &body, None).unwrap();
                assert_eq!(p.restore_full("conc", &mid).unwrap(), body);
                let _ = p.gc_unreferenced("conc", &HashSet::new(), true).unwrap();
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }

    let _ = fs::remove_dir_all(&root);
}
