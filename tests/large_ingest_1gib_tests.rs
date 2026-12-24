use memlib2ai_core::source::{sha256_reader, SourceStore};
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::time::SystemTime;

fn vmhwm_kb() -> u64 {
    fs::read_to_string("/proc/self/status").unwrap()
        .lines().find(|l| l.starts_with("VmHWM:")).unwrap_or("VmHWM:\t0 kB")
        .split_whitespace().nth(1).unwrap_or("0").parse().unwrap_or(0)
}

#[test]
fn large_ingest_1gib_streaming_rss_bounded() {
    let root = std::env::temp_dir().join(format!("mla_li1g_{}_{}", std::process::id(), SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&root).unwrap();
    let path: PathBuf = root.join("big1g.bin");
    // Generate 1GiB deterministic file streaming (no full RAM load).
    let mut f = File::create(&path).unwrap();
    let mut x: u64 = 0x9e3779b97f4a7c15;
    let mut buf = vec![0u8; 1024 * 1024];
    for _ in 0..1024 {
        for b in buf.iter_mut() { x ^= x << 13; x ^= x >> 17; x ^= x << 5; *b = (x >> 24) as u8; }
        f.write_all(&buf).unwrap();
    }
    drop(f);
    let sha = sha256_reader(File::open(&path).unwrap()).unwrap();
    let store = SourceStore::open(&root);
    let before = vmhwm_kb();
    let (reg, rec) = store
        .register_streamed_file_in_chunk_pool_with_id(&path, Some("big1g.bin"), "default", Some("li1g"))
        .expect("streaming register");
    assert_eq!(reg.source_sha256, sha);
    assert_eq!(reg.byte_len, 1 << 30);
    let after = vmhwm_kb();
    eprintln!("LI1G VmHWM before={}kB after={}kB growth={}kB", before, after, after.saturating_sub(before));
    assert!(after < before + 100_000, "VmHWM growth too large: {}", after - before);
    // First 16KiB and last 16KiB readback via range restore.
    let doc = store.source_by_memory_id("default", "li1g").expect("source_by_memory_id");
    let first = doc.read_byte_range(memlib2ai_core::source::ByteRange::new(0, 16384).unwrap()).unwrap();
    let last = doc.read_byte_range(memlib2ai_core::source::ByteRange::new((1 << 30) - 16384, 1 << 30).unwrap()).unwrap();
    assert_eq!(first.len(), 16384);
    assert_eq!(last.len(), 16384);
    let _ = rec;
    let _ = fs::remove_dir_all(&root);
}
