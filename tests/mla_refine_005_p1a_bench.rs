//! MLA-REFINE-005 / P1-A: Rust comparison prototype harness (isolated /tmp only).
//!
//! Compares on real disk storage (payload + manifest + index):
//! - whole_raw
//! - whole_zstd (level 3 baseline)
//! - fixed_4k_zstd
//! - fixed_16k_zstd
//! - cdc_4k_zstd (Gear-like FastCDC: min 2KiB / avg 4KiB / max 16KiB)
//! Plus verifies existing CompressionStore (BitOrder / valid_bit_len preservation).
//!
//! Does NOT touch production data or modify src/.

use memlib2ai_core::bits::{BitBuffer, BitOrder};
use memlib2ai_core::compression::{CompressionConfig, CompressionStore};
use memlib2ai_core::source::{sha256_hex, SourceIdentity};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

const FORMAT_VERSION: u32 = 1;
const PHYSICAL_LAYOUT_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ChunkRef {
    chunk_sha256: String,
    raw_len: usize,
    stored_len: usize,
    zstd_compressed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ObjectManifest {
    format_version: u32,
    physical_layout_version: u32,
    input_sha256: String,
    raw_len: usize,
    chunks: Vec<ChunkRef>,
}

fn dir_size(path: &Path) -> u64 {
    if !path.exists() {
        return 0;
    }
    let mut sum = 0u64;
    for entry in fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        let meta = entry.metadata().unwrap();
        if meta.is_dir() {
            sum += dir_size(&entry.path());
        } else {
            sum += meta.len();
        }
    }
    sum
}

fn read_vm_hwm_kb() -> u64 {
    let Ok(text) = fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            return rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        }
    }
    0
}

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mla_p1a_{}_{}", name, std::process::id()));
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
            "[2026-12-22T05:{:02}:{:02}Z] sec={} key=k{} id={:06} note=deterministic-memory-entry payload={:012x}\n",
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

fn make_random_bytes(seed: u64, size: usize) -> Vec<u8> {
    let mut rng = seed ^ 0xD1B5_4A32_D192_ED03;
    let mut out = Vec::with_capacity(size);
    while out.len() < size {
        out.extend_from_slice(&xorshift64(&mut rng).to_le_bytes());
    }
    out.truncate(size);
    out
}

fn gear_table() -> [u64; 256] {
    let mut tbl = [0u64; 256];
    let mut rng = 0x1234_5678_9ABC_DEF0u64;
    for slot in &mut tbl {
        *slot = xorshift64(&mut rng);
    }
    tbl
}

fn split_fixed(data: &[u8], chunk_size: usize) -> Vec<&[u8]> {
    data.chunks(chunk_size).collect()
}

fn split_cdc<'a>(data: &'a [u8], min_sz: usize, max_sz: usize, mask: u64, gear: &[u64; 256]) -> Vec<&'a [u8]> {
    let mut chunks = Vec::new();
    let n = data.len();
    let mut start = 0usize;
    while start < n {
        let mut end = (start + min_sz).min(n);
        let limit = (start + max_sz).min(n);
        let mut fp = 0u64;
        while end < limit {
            fp = (fp << 1).wrapping_add(gear[data[end] as usize]);
            end += 1;
            if (fp & mask) == 0 {
                break;
            }
        }
        chunks.push(&data[start..end]);
        start = end;
    }
    chunks
}

fn zstd_compress_if_smaller(raw: &[u8]) -> (Vec<u8>, bool) {
    let comp = zstd::bulk::compress(raw, 3).unwrap();
    if comp.len() < raw.len() {
        (comp, true)
    } else {
        (raw.to_vec(), false)
    }
}

fn restore_full(chunks_dir: &Path, manifest: &ObjectManifest) -> Vec<u8> {
    let mut out = Vec::with_capacity(manifest.raw_len);
    for cref in &manifest.chunks {
        let p = chunks_dir.join(&cref.chunk_sha256[..2]).join(&cref.chunk_sha256);
        let stored = fs::read(p).unwrap();
        let raw = if cref.zstd_compressed {
            zstd::bulk::decompress(&stored, cref.raw_len).unwrap()
        } else {
            stored
        };
        assert_eq!(sha256_hex(&raw), cref.chunk_sha256, "chunk sha mismatch");
        out.extend_from_slice(&raw);
    }
    assert_eq!(sha256_hex(&out), manifest.input_sha256, "full restore sha mismatch");
    out
}

fn restore_range(chunks_dir: &Path, manifest: &ObjectManifest, req_start: usize, req_end: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(req_end.saturating_sub(req_start));
    let mut off = 0usize;
    for cref in &manifest.chunks {
        let c_end = off + cref.raw_len;
        if c_end <= req_start {
            off = c_end;
            continue;
        }
        if off >= req_end {
            break;
        }
        let p = chunks_dir.join(&cref.chunk_sha256[..2]).join(&cref.chunk_sha256);
        let stored = fs::read(p).unwrap();
        let raw = if cref.zstd_compressed {
            zstd::bulk::decompress(&stored, cref.raw_len).unwrap()
        } else {
            stored
        };
        let s = req_start.saturating_sub(off);
        let e = (req_end - off).min(cref.raw_len);
        out.extend_from_slice(&raw[s..e]);
        off = c_end;
    }
    out
}

#[derive(Debug, Serialize)]
struct BenchRow {
    corpus: String,
    mode: String,
    docs: usize,
    raw_total_bytes: u64,
    unique_chunks: usize,
    chunk_bytes: u64,
    manifest_bytes: u64,
    index_bytes: u64,
    total_disk_bytes: u64,
    ratio_vs_raw: f64,
    ratio_vs_zstd: f64,
    reg_ms: f64,
    full_read_ms: f64,
    range_read_us: f64,
    vm_hwm_kb: u64,
}

fn run_whole(corpus: &str, docs: &[Vec<u8>], use_zstd: bool, base_zstd_bytes: Option<u64>) -> (BenchRow, u64) {
    let mode = if use_zstd { "whole_zstd" } else { "whole_raw" };
    let root = temp_dir(&format!("{corpus}_{mode}"));
    let data_dir = root.join("blobs");
    let man_dir = root.join("manifests");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&man_dir).unwrap();

    let raw_total: u64 = docs.iter().map(|d| d.len() as u64).sum();
    let mut manifests = Vec::with_capacity(docs.len());
    let mut seen: HashMap<String, (usize, bool)> = HashMap::new();

    let t0 = Instant::now();
    for d in docs {
        let sha = sha256_hex(d);
        let (stored_len, is_zstd) = if let Some(entry) = seen.get(&sha) {
            *entry
        } else {
            let (payload, z) = if use_zstd { zstd_compress_if_smaller(d) } else { (d.clone(), false) };
            let sub = data_dir.join(&sha[..2]);
            fs::create_dir_all(&sub).unwrap();
            fs::write(sub.join(&sha), &payload).unwrap();
            seen.insert(sha.clone(), (payload.len(), z));
            (payload.len(), z)
        };
        let man = ObjectManifest {
            format_version: FORMAT_VERSION,
            physical_layout_version: PHYSICAL_LAYOUT_VERSION,
            input_sha256: sha.clone(),
            raw_len: d.len(),
            chunks: vec![ChunkRef {
                chunk_sha256: sha.clone(),
                raw_len: d.len(),
                stored_len,
                zstd_compressed: is_zstd,
            }],
        };
        let mbytes = serde_json::to_vec(&man).unwrap();
        fs::write(man_dir.join(format!("{sha}.json")), &mbytes).unwrap();
        manifests.push(man);
    }
    let reg_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let mut idx_buf = Vec::new();
    for (sha, (slen, z)) in &seen {
        idx_buf.extend_from_slice(format!("{sha} {slen} {z}\n").as_bytes());
    }
    fs::write(root.join("index.txt"), &idx_buf).unwrap();

    // Full read verification
    let t_full = Instant::now();
    for (d, m) in docs.iter().zip(&manifests) {
        let got = restore_full(&data_dir, m);
        assert_eq!(&got, d);
    }
    let full_read_ms = t_full.elapsed().as_secs_f64() * 1000.0;

    // Cross-boundary range read (1500B around offset 4000)
    let target_idx = docs.len() - 1;
    let r_start = 4000.min(docs[target_idx].len().saturating_sub(1500));
    let r_end = (r_start + 1500).min(docs[target_idx].len());
    let t_range = Instant::now();
    let got_r = restore_range(&data_dir, &manifests[target_idx], r_start, r_end);
    let range_read_us = t_range.elapsed().as_secs_f64() * 1_000_000.0;
    assert_eq!(got_r, &docs[target_idx][r_start..r_end]);

    let chunk_bytes = dir_size(&data_dir);
    let manifest_bytes = dir_size(&man_dir);
    let index_bytes = fs::metadata(root.join("index.txt")).unwrap().len();
    let total_disk_bytes = chunk_bytes + manifest_bytes + index_bytes;
    let zstd_ref = base_zstd_bytes.unwrap_or(total_disk_bytes);

    let row = BenchRow {
        corpus: corpus.into(),
        mode: mode.into(),
        docs: docs.len(),
        raw_total_bytes: raw_total,
        unique_chunks: seen.len(),
        chunk_bytes,
        manifest_bytes,
        index_bytes,
        total_disk_bytes,
        ratio_vs_raw: (total_disk_bytes as f64 / raw_total as f64 * 10000.0).round() / 10000.0,
        ratio_vs_zstd: (total_disk_bytes as f64 / zstd_ref as f64 * 10000.0).round() / 10000.0,
        reg_ms: (reg_ms * 100.0).round() / 100.0,
        full_read_ms: (full_read_ms * 100.0).round() / 100.0,
        range_read_us: (range_read_us * 10.0).round() / 10.0,
        vm_hwm_kb: read_vm_hwm_kb(),
    };
    let _ = fs::remove_dir_all(&root);
    (row, total_disk_bytes)
}

fn run_chunked(
    corpus: &str,
    mode: &str,
    docs: &[Vec<u8>],
    zstd_ref: u64,
    splitter: impl Fn(&[u8]) -> Vec<&[u8]>,
) -> BenchRow {
    let root = temp_dir(&format!("{corpus}_{mode}"));
    let chunk_dir = root.join("chunks");
    let man_dir = root.join("manifests");
    fs::create_dir_all(&chunk_dir).unwrap();
    fs::create_dir_all(&man_dir).unwrap();

    let raw_total: u64 = docs.iter().map(|d| d.len() as u64).sum();
    let mut manifests = Vec::with_capacity(docs.len());
    let mut seen: HashMap<String, (usize, bool)> = HashMap::new();

    let t0 = Instant::now();
    for d in docs {
        let doc_sha = sha256_hex(d);
        let mut crefs = Vec::new();
        for c in splitter(d) {
            let csha = sha256_hex(c);
            let (stored_len, is_zstd) = if let Some(entry) = seen.get(&csha) {
                *entry
            } else {
                let (payload, z) = zstd_compress_if_smaller(c);
                let sub = chunk_dir.join(&csha[..2]);
                fs::create_dir_all(&sub).unwrap();
                fs::write(sub.join(&csha), &payload).unwrap();
                seen.insert(csha.clone(), (payload.len(), z));
                (payload.len(), z)
            };
            crefs.push(ChunkRef {
                chunk_sha256: csha,
                raw_len: c.len(),
                stored_len,
                zstd_compressed: is_zstd,
            });
        }
        let man = ObjectManifest {
            format_version: FORMAT_VERSION,
            physical_layout_version: PHYSICAL_LAYOUT_VERSION,
            input_sha256: doc_sha.clone(),
            raw_len: d.len(),
            chunks: crefs,
        };
        let mbytes = serde_json::to_vec(&man).unwrap();
        fs::write(man_dir.join(format!("{doc_sha}.json")), &mbytes).unwrap();
        manifests.push(man);
    }
    let reg_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let mut idx_buf = Vec::new();
    for (sha, (slen, z)) in &seen {
        idx_buf.extend_from_slice(format!("{sha} {slen} {z}\n").as_bytes());
    }
    fs::write(root.join("index.txt"), &idx_buf).unwrap();

    let t_full = Instant::now();
    for (d, m) in docs.iter().zip(&manifests) {
        let got = restore_full(&chunk_dir, m);
        assert_eq!(&got, d);
    }
    let full_read_ms = t_full.elapsed().as_secs_f64() * 1000.0;

    let target_idx = docs.len() - 1;
    let r_start = 4000.min(docs[target_idx].len().saturating_sub(1500));
    let r_end = (r_start + 1500).min(docs[target_idx].len());
    let t_range = Instant::now();
    let got_r = restore_range(&chunk_dir, &manifests[target_idx], r_start, r_end);
    let range_read_us = t_range.elapsed().as_secs_f64() * 1_000_000.0;
    assert_eq!(got_r, &docs[target_idx][r_start..r_end]);

    let chunk_bytes = dir_size(&chunk_dir);
    let manifest_bytes = dir_size(&man_dir);
    let index_bytes = fs::metadata(root.join("index.txt")).unwrap().len();
    let total_disk_bytes = chunk_bytes + manifest_bytes + index_bytes;

    let row = BenchRow {
        corpus: corpus.into(),
        mode: mode.into(),
        docs: docs.len(),
        raw_total_bytes: raw_total,
        unique_chunks: seen.len(),
        chunk_bytes,
        manifest_bytes,
        index_bytes,
        total_disk_bytes,
        ratio_vs_raw: (total_disk_bytes as f64 / raw_total as f64 * 10000.0).round() / 10000.0,
        ratio_vs_zstd: (total_disk_bytes as f64 / zstd_ref as f64 * 10000.0).round() / 10000.0,
        reg_ms: (reg_ms * 100.0).round() / 100.0,
        full_read_ms: (full_read_ms * 100.0).round() / 100.0,
        range_read_us: (range_read_us * 10.0).round() / 10.0,
        vm_hwm_kb: read_vm_hwm_kb(),
    };
    let _ = fs::remove_dir_all(&root);
    row
}

#[test]
fn p1a_compression_store_bit_order_preserved() {
    // Verify existing CompressionStore retains non-byte-aligned BitOrder / valid_bit_len
    let data = make_text_doc(7, 4096);
    let valid_bits = (data.len() * 8) as u64 - 3; // deliberately non-byte-aligned
    let bits = BitBuffer::from_bytes(data, valid_bits, BitOrder::Msb0).unwrap();
    let id = SourceIdentity {
        sha256: sha256_hex(&bits.bytes),
        byte_len: bits.bytes.len() as u64,
        valid_bit_len: bits.bit_len,
        bit_order: bits.order,
        source_generation: None,
    };
    let store = CompressionStore::compress(id, &bits, &CompressionConfig::default()).unwrap();
    let restored = store.restore_all().unwrap();
    assert_eq!(restored.bits.bit_len, valid_bits);
    assert_eq!(restored.bits.order, BitOrder::Msb0);
    assert_eq!(restored.bits.bytes, bits.bytes);
}

#[test]
#[ignore]
fn p1a_full_comparison_matrix() {
    let gear = gear_table();

    // 1. Cumulative conversation log (10 appends of 2KiB onto 128KiB base)
    let mut cum_docs = Vec::new();
    let mut cur = make_text_doc(101, 128 * 1024);
    cum_docs.push(cur.clone());
    for v in 1..10 {
        let append = make_text_doc(1000 + v, 2048);
        cur.extend_from_slice(&append);
        cum_docs.push(cur.clone());
    }

    // 2. Revised design docs (128KiB base + insertions/deletions/edits)
    let base_design = make_text_doc(202, 128 * 1024);
    let mut rev_docs = vec![base_design.clone()];
    for v in 1..10 {
        let pos = (v * 11_117) % (base_design.len() - 512);
        let mut d = Vec::with_capacity(base_design.len() + 256);
        d.extend_from_slice(&base_design[..pos]);
        d.extend_from_slice(format!("\n# REV {v} edit\n").as_bytes());
        let skip = if v % 2 == 0 { 64 } else { 0 }; // simulate deletion on even revisions
        d.extend_from_slice(&base_design[pos + skip..]);
        rev_docs.push(d);
    }

    // 3. Independent unrelated docs (10 x 128KiB)
    let indep_docs: Vec<Vec<u8>> = (0..10).map(|i| make_text_doc(500 + i, 128 * 1024)).collect();

    // 4. Already-compressed media / high-entropy (5 x 128KiB)
    let comp_docs: Vec<Vec<u8>> = (0..5).map(|i| make_random_bytes(900 + i, 128 * 1024)).collect();

    let corpora: Vec<(&str, Vec<Vec<u8>>)> = vec![
        ("cumulative_log", cum_docs),
        ("revised_design", rev_docs),
        ("independent_docs", indep_docs),
        ("compressed_media", comp_docs),
    ];

    let mut rows = Vec::new();
    for (name, docs) in &corpora {
        let (zstd_row, zstd_bytes) = run_whole(name, docs, true, None);
        let (raw_row, _) = run_whole(name, docs, false, Some(zstd_bytes));
        rows.push(raw_row);
        rows.push(zstd_row);
        rows.push(run_chunked(name, "fixed_4k_zstd", docs, zstd_bytes, |d| split_fixed(d, 4096)));
        rows.push(run_chunked(name, "fixed_16k_zstd", docs, zstd_bytes, |d| split_fixed(d, 16384)));
        rows.push(run_chunked(name, "cdc_4k_zstd", docs, zstd_bytes, |d| {
            split_cdc(d, 2048, 16384, 0x0FFF, &gear)
        }));
    }

    println!("{}", serde_json::to_string_pretty(&rows).unwrap());
}
