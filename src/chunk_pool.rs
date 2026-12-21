//! MLA-REFINE-005 / P1-B: Hybrid lossless deduplicating chunk pool (scope-isolated).
//!
//! Design invariants:
//! - Three-layer identity separation: `memory_id` (logical), `input_sha256` (original),
//!   and `chunk_sha256` (physical chunk content).
//! - Scope isolation: chunks are strictly stored under `scopes/<scope_id>/chunks/`.
//!   Cross-scope sharing is prohibited unless separately approved.
//! - Deterministic candidate selection with a total-storage gain gate
//!   (chunks + compact binary manifest + metadata overhead) without unconditionally
//!   trying every strategy on every input.
//! - Logical forgetting (durable tombstone) is separated from physical GC
//!   (recomputed from live manifests under POSIX flock).
//! - Non-byte-aligned inputs (`valid_bit_len % 8 != 0`) are rejected here so callers
//!   continue using `CompressionStore` unchanged.
//! - Zero new compile-time dependencies and zero AI dependencies.

use crate::source::sha256_hex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const MANIFEST_MAGIC: &[u8; 4] = b"MLAC";
pub const FORMAT_VERSION: u16 = 1;
pub const PHYSICAL_LAYOUT_VERSION: u16 = 1;
pub const CHUNK_ENTRY_BYTES: usize = 41; // 32 (sha256) + 4 (raw_len) + 4 (stored_len) + 1 (flags)
pub const HEADER_BYTES: usize = 4 + 2 + 2 + 1 + 32 + 8 + 4; // 53 bytes
const SMALL_DOC_THRESHOLD: usize = 16 * 1024;
const CDC_MIN: usize = 2048;
const CDC_MAX: usize = 16384;
const CDC_MASK: u64 = 0x0FFF; // avg 4 KiB
const FIXED_16K: usize = 16384;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[repr(u8)]
#[serde(rename_all = "snake_case")]
pub enum StorageMode {
    Passthrough = 0,
    WholeZstd = 1,
    Fixed16kZstd = 2,
    Cdc4kZstd = 3,
}

impl StorageMode {
    fn from_u8(v: u8) -> Result<Self, ChunkPoolError> {
        match v {
            0 => Ok(Self::Passthrough),
            1 => Ok(Self::WholeZstd),
            2 => Ok(Self::Fixed16kZstd),
            3 => Ok(Self::Cdc4kZstd),
            _ => Err(ChunkPoolError::CorruptManifest(format!("unknown storage mode {v}"))),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChunkEntry {
    pub chunk_sha256: [u8; 32],
    pub raw_len: u32,
    pub stored_len: u32,
    pub zstd_compressed: bool,
}

/// Compact binary manifest (`MLAC` format: 53B header + 41B per chunk).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompactManifest {
    pub format_version: u16,
    pub physical_layout_version: u16,
    pub mode: StorageMode,
    pub input_sha256: [u8; 32],
    pub raw_len: u64,
    pub chunks: Vec<ChunkEntry>,
}

impl CompactManifest {
    pub fn encoded_len(&self) -> usize {
        HEADER_BYTES + self.chunks.len() * CHUNK_ENTRY_BYTES
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(self.encoded_len());
        buf.extend_from_slice(MANIFEST_MAGIC);
        buf.extend_from_slice(&self.format_version.to_le_bytes());
        buf.extend_from_slice(&self.physical_layout_version.to_le_bytes());
        buf.push(self.mode as u8);
        buf.extend_from_slice(&self.input_sha256);
        buf.extend_from_slice(&self.raw_len.to_le_bytes());
        buf.extend_from_slice(&(self.chunks.len() as u32).to_le_bytes());
        for c in &self.chunks {
            buf.extend_from_slice(&c.chunk_sha256);
            buf.extend_from_slice(&c.raw_len.to_le_bytes());
            buf.extend_from_slice(&c.stored_len.to_le_bytes());
            buf.push(u8::from(c.zstd_compressed));
        }
        buf
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ChunkPoolError> {
        if bytes.len() < HEADER_BYTES {
            return Err(ChunkPoolError::CorruptManifest("truncated header".into()));
        }
        if &bytes[0..4] != MANIFEST_MAGIC {
            return Err(ChunkPoolError::CorruptManifest("bad magic".into()));
        }
        let format_version = u16::from_le_bytes([bytes[4], bytes[5]]);
        let physical_layout_version = u16::from_le_bytes([bytes[6], bytes[7]]);
        if format_version != FORMAT_VERSION {
            return Err(ChunkPoolError::CorruptManifest(format!(
                "unsupported format_version {format_version}"
            )));
        }
        let mode = StorageMode::from_u8(bytes[8])?;
        let mut input_sha256 = [0u8; 32];
        input_sha256.copy_from_slice(&bytes[9..41]);
        let raw_len = u64::from_le_bytes(bytes[41..49].try_into().unwrap());
        let count = u32::from_le_bytes(bytes[49..53].try_into().unwrap()) as usize;
        let expected = HEADER_BYTES + count * CHUNK_ENTRY_BYTES;
        if bytes.len() != expected {
            return Err(ChunkPoolError::CorruptManifest(format!(
                "manifest length mismatch: expected {expected}, got {}",
                bytes.len()
            )));
        }
        let mut chunks = Vec::with_capacity(count);
        let mut off = HEADER_BYTES;
        for _ in 0..count {
            let mut chunk_sha256 = [0u8; 32];
            chunk_sha256.copy_from_slice(&bytes[off..off + 32]);
            let rlen = u32::from_le_bytes(bytes[off + 32..off + 36].try_into().unwrap());
            let slen = u32::from_le_bytes(bytes[off + 36..off + 40].try_into().unwrap());
            let flags = bytes[off + 40];
            chunks.push(ChunkEntry {
                chunk_sha256,
                raw_len: rlen,
                stored_len: slen,
                zstd_compressed: (flags & 1) != 0,
            });
            off += CHUNK_ENTRY_BYTES;
        }
        Ok(Self {
            format_version,
            physical_layout_version,
            mode,
            input_sha256,
            raw_len,
            chunks,
        })
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LogicalMemoryRecord {
    pub memory_id: String,
    pub scope_id: String,
    pub project_id: Option<String>,
    pub logical_path: String,
    pub input_sha256: String,
    pub mode: StorageMode,
    pub raw_len: u64,
    pub physical_layout_version: u16,
    pub forgotten: bool,
    #[serde(default)]
    pub tombstone_reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PoolPutReport {
    pub memory_id: String,
    pub scope_id: String,
    pub input_sha256: String,
    pub selected_mode: StorageMode,
    pub raw_len: u64,
    pub delta_stored_bytes: u64,
    pub manifest_bytes: u64,
    pub total_added_bytes: u64,
    pub reused_chunks: usize,
    pub new_chunks: usize,
    pub selection_elapsed_us: u128,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct GcReport {
    pub scope_id: String,
    pub dry_run: bool,
    pub live_referenced_chunks: usize,
    pub candidates_to_remove: usize,
    pub removed_chunks: usize,
    pub reclaimed_bytes: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MigrationCheckpoint {
    pub scope_id: String,
    pub completed_sha256: HashSet<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MigrationReport {
    pub dry_run: bool,
    pub processed: usize,
    pub skipped_already_done: usize,
    pub remaining: usize,
    pub estimated_or_written_bytes: u64,
}

#[derive(Debug)]
pub enum ChunkPoolError {
    Io(io::Error),
    Json(serde_json::Error),
    InvalidScope(String),
    InvalidMemoryId(String),
    NonByteAligned { valid_bit_len: u64 },
    MemoryNotFound(String),
    MemoryForgotten(String),
    CorruptManifest(String),
    ChunkMissing(String),
    ChunkCorrupt { expected: String, actual: String },
    InsufficientSpace { needed: u64, available: u64 },
    RangeOutOfBounds { start: u64, end: u64, len: u64 },
}

impl fmt::Display for ChunkPoolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "chunk pool I/O error: {e}"),
            Self::Json(e) => write!(f, "chunk pool JSON error: {e}"),
            Self::InvalidScope(s) => write!(f, "invalid scope_id: {s}"),
            Self::InvalidMemoryId(m) => write!(f, "invalid memory_id: {m}"),
            Self::NonByteAligned { valid_bit_len } => write!(
                f,
                "non-byte-aligned input ({valid_bit_len} bits); use CompressionStore"
            ),
            Self::MemoryNotFound(m) => write!(f, "memory not found: {m}"),
            Self::MemoryForgotten(m) => write!(f, "memory forgotten: {m}"),
            Self::CorruptManifest(msg) => write!(f, "corrupt manifest: {msg}"),
            Self::ChunkMissing(sha) => write!(f, "chunk missing: {sha}"),
            Self::ChunkCorrupt { expected, actual } => {
                write!(f, "chunk corrupt: expected {expected}, got {actual}")
            }
            Self::InsufficientSpace { needed, available } => {
                write!(f, "insufficient space: need {needed}B, have {available}B")
            }
            Self::RangeOutOfBounds { start, end, len } => {
                write!(f, "range [{start}, {end}) out of bounds for length {len}")
            }
        }
    }
}

impl std::error::Error for ChunkPoolError {}

impl From<io::Error> for ChunkPoolError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<serde_json::Error> for ChunkPoolError {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}

struct PoolFileLock {
    #[cfg(unix)]
    file: File,
}

impl PoolFileLock {
    fn acquire(lock_path: &Path) -> Result<Self, ChunkPoolError> {
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(lock_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            const LOCK_EX: i32 = 2;
            extern "C" {
                fn flock(fd: i32, operation: i32) -> i32;
            }
            if unsafe { flock(file.as_raw_fd(), LOCK_EX) } != 0 {
                return Err(ChunkPoolError::Io(io::Error::last_os_error()));
            }
            return Ok(Self { file });
        }
        #[cfg(not(unix))]
        {
            let _ = file;
            Ok(Self {})
        }
    }
}

#[cfg(unix)]
impl Drop for PoolFileLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        const LOCK_UN: i32 = 8;
        extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        unsafe {
            let _ = flock(self.file.as_raw_fd(), LOCK_UN);
        }
    }
}

fn validate_id(value: &str, is_scope: bool) -> Result<(), ChunkPoolError> {
    let ok = !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.');
    if !ok || value.contains("..") {
        if is_scope {
            return Err(ChunkPoolError::InvalidScope(value.to_string()));
        }
        return Err(ChunkPoolError::InvalidMemoryId(value.to_string()));
    }
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ChunkPoolError> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp.{}.{}", std::process::id(), seq));
    let res = File::create(&tmp).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(ChunkPoolError::Io(e));
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

fn hex_to_bytes32(hex: &str) -> Result<[u8; 32], ChunkPoolError> {
    if hex.len() != 64 {
        return Err(ChunkPoolError::CorruptManifest("invalid sha256 length".into()));
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)
            .map_err(|_| ChunkPoolError::CorruptManifest("invalid sha256 hex".into()))?;
    }
    Ok(out)
}

fn bytes32_to_hex(b: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for byte in b {
        s.push_str(&format!("{byte:02x}"));
    }
    s
}

fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

fn gear_table() -> &'static [u64; 256] {
    use std::sync::OnceLock;
    static TBL: OnceLock<[u64; 256]> = OnceLock::new();
    TBL.get_or_init(|| {
        let mut tbl = [0u64; 256];
        let mut rng = 0x1234_5678_9ABC_DEF0u64;
        for slot in &mut tbl {
            *slot = xorshift64(&mut rng);
        }
        tbl
    })
}

fn split_cdc(data: &[u8]) -> Vec<&[u8]> {
    let gear = gear_table();
    let mut chunks = Vec::new();
    let n = data.len();
    let mut start = 0usize;
    while start < n {
        let mut end = (start + CDC_MIN).min(n);
        let limit = (start + CDC_MAX).min(n);
        let mut fp = 0u64;
        while end < limit {
            fp = (fp << 1).wrapping_add(gear[data[end] as usize]);
            end += 1;
            if (fp & CDC_MASK) == 0 {
                break;
            }
        }
        chunks.push(&data[start..end]);
        start = end;
    }
    chunks
}

fn looks_compressed_or_high_entropy(data: &[u8]) -> bool {
    if data.len() >= 4 && &data[0..4] == &[0x28, 0xB5, 0x2F, 0xFD] {
        return true; // zstd
    }
    if data.len() >= 2 && &data[0..2] == &[0x1F, 0x8B] {
        return true; // gzip
    }
    if data.len() >= 4 && &data[0..4] == &[b'P', b'K', 0x03, 0x04] {
        return true; // zip
    }
    if data.len() >= 8 && &data[0..8] == &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return true; // png
    }
    if data.len() >= 3 && &data[0..3] == &[0xFF, 0xD8, 0xFF] {
        return true; // jpeg
    }
    if data.len() >= 12 && &data[4..8] == b"ftyp" {
        return true; // mp4/avif/heic
    }
    if data.len() >= 4 && (&data[0..4] == b"OggS" || &data[0..4] == b"fLaC") {
        return true;
    }
    if data.len() >= 4 && &data[0..4] == &[0x1A, 0x45, 0xDF, 0xA3] {
        return true; // mkv/webm
    }
    false
}

fn zstd_try(raw: &[u8]) -> (Vec<u8>, bool) {
    match zstd::bulk::compress(raw, 3) {
        Ok(comp) if comp.len() < raw.len() => (comp, true),
        _ => (raw.to_vec(), false),
    }
}

struct CandidatePlan {
    mode: StorageMode,
    chunks: Vec<(ChunkEntry, Option<Vec<u8>>)>, // None payload => already present in pool
    delta_bytes: u64,
    reused: usize,
    new_count: usize,
    manifest_bytes: u64,
}

impl CandidatePlan {
    fn total_added_bytes(&self) -> u64 {
        self.delta_bytes + self.manifest_bytes
    }
}

/// Scope-isolated hybrid lossless chunk pool store.
#[derive(Clone, Debug)]
pub struct ChunkPoolStore {
    root: PathBuf,
}

impl ChunkPoolStore {
    pub fn open(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn scope_dir(&self, scope_id: &str) -> PathBuf {
        self.root.join("scopes").join(scope_id)
    }

    fn chunks_dir(&self, scope_id: &str) -> PathBuf {
        self.scope_dir(scope_id).join("chunks")
    }

    fn manifests_dir(&self, scope_id: &str) -> PathBuf {
        self.scope_dir(scope_id).join("manifests")
    }

    fn memories_path(&self, scope_id: &str) -> PathBuf {
        self.scope_dir(scope_id).join("memories.jsonl")
    }

    fn tombstones_dir(&self, scope_id: &str) -> PathBuf {
        self.scope_dir(scope_id).join("tombstones")
    }

    fn memories_lock_path(&self, scope_id: &str) -> PathBuf {
        self.scope_dir(scope_id).join(".memories.lock")
    }

    fn gc_lock_path(&self, scope_id: &str) -> PathBuf {
        self.scope_dir(scope_id).join(".gc.lock")
    }

    fn chunk_path(&self, scope_id: &str, hex: &str) -> PathBuf {
        self.chunks_dir(scope_id).join(&hex[..2]).join(hex)
    }

    fn manifest_path(&self, scope_id: &str, input_sha256: &str) -> PathBuf {
        self.manifests_dir(scope_id).join(format!("{input_sha256}.mlac"))
    }

    fn has_any_chunks(&self, scope_id: &str) -> bool {
        let dir = self.chunks_dir(scope_id);
        let Ok(rd) = fs::read_dir(dir) else {
            return false;
        };
        rd.flatten().any(|e| e.file_type().is_ok_and(|t| t.is_dir()))
    }

    fn load_memories_unlocked(&self, scope_id: &str) -> Result<Vec<LogicalMemoryRecord>, ChunkPoolError> {
        let path = self.memories_path(scope_id);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for line in fs::read_to_string(path)?.lines() {
            if !line.trim().is_empty() {
                out.push(serde_json::from_str(line)?);
            }
        }
        Ok(out)
    }

    fn save_memories_unlocked(
        &self,
        scope_id: &str,
        records: &[LogicalMemoryRecord],
    ) -> Result<(), ChunkPoolError> {
        let mut buf = Vec::new();
        for r in records {
            serde_json::to_writer(&mut buf, r)?;
            buf.push(b'\n');
        }
        write_atomic(&self.memories_path(scope_id), &buf)
    }

    fn evaluate_slices(
        &self,
        scope_id: &str,
        mode: StorageMode,
        slices: &[&[u8]],
        compress: bool,
    ) -> CandidatePlan {
        let mut entries = Vec::with_capacity(slices.len());
        let mut seen_in_doc: HashSet<String> = HashSet::new();
        let mut delta = 0u64;
        let mut reused = 0usize;
        let mut new_count = 0usize;
        for slice in slices {
            let hex = sha256_hex(slice);
            let sha32 = hex_to_bytes32(&hex).unwrap();
            let exists_on_disk = self.chunk_path(scope_id, &hex).exists();
            let already_seen = exists_on_disk || seen_in_doc.contains(&hex);
            if already_seen {
                let stored_len = if exists_on_disk {
                    fs::metadata(self.chunk_path(scope_id, &hex))
                        .map(|m| m.len() as u32)
                        .unwrap_or(slice.len() as u32)
                } else {
                    slice.len() as u32
                };
                entries.push((
                    ChunkEntry {
                        chunk_sha256: sha32,
                        raw_len: slice.len() as u32,
                        stored_len,
                        zstd_compressed: compress && (stored_len as usize) < slice.len(),
                    },
                    None,
                ));
                reused += 1;
            } else {
                let (payload, z) = if compress {
                    zstd_try(slice)
                } else {
                    (slice.to_vec(), false)
                };
                delta += payload.len() as u64;
                new_count += 1;
                seen_in_doc.insert(hex);
                entries.push((
                    ChunkEntry {
                        chunk_sha256: sha32,
                        raw_len: slice.len() as u32,
                        stored_len: payload.len() as u32,
                        zstd_compressed: z,
                    },
                    Some(payload),
                ));
            }
        }
        let manifest_bytes = (HEADER_BYTES + entries.len() * CHUNK_ENTRY_BYTES) as u64;
        CandidatePlan {
            mode,
            chunks: entries,
            delta_bytes: delta,
            reused,
            new_count,
            manifest_bytes,
        }
    }

    /// Registers bytes under `(scope_id, memory_id)` using deterministic candidate
    /// selection and a total-storage gain gate.
    pub fn put(
        &self,
        scope_id: &str,
        memory_id: &str,
        project_id: Option<&str>,
        logical_path: &str,
        bytes: &[u8],
        valid_bit_len: Option<u64>,
    ) -> Result<PoolPutReport, ChunkPoolError> {
        validate_id(scope_id, true)?;
        validate_id(memory_id, false)?;
        if let Some(bits) = valid_bit_len {
            if bits != (bytes.len() as u64) * 8 || bits % 8 != 0 {
                return Err(ChunkPoolError::NonByteAligned { valid_bit_len: bits });
            }
        }

        let _mem_lock = PoolFileLock::acquire(&self.memories_lock_path(scope_id))?;
        let t_sel = std::time::Instant::now();

        let input_hex = sha256_hex(bytes);
        let input_sha32 = hex_to_bytes32(&input_hex)?;
        let tomb = self.tombstones_dir(scope_id).join(format!("{memory_id}.json"));
        if tomb.exists() {
            return Err(ChunkPoolError::MemoryForgotten(memory_id.to_string()));
        }

        let mut records = self.load_memories_unlocked(scope_id)?;
        if let Some(existing) = records.iter().find(|r| r.memory_id == memory_id) {
            if existing.forgotten {
                return Err(ChunkPoolError::MemoryForgotten(memory_id.to_string()));
            }
        }

        // Deterministic candidate selection (avoid trying all strategies unconditionally).
        let best = if looks_compressed_or_high_entropy(bytes) || bytes.is_empty() {
            self.evaluate_slices(scope_id, StorageMode::Passthrough, &[bytes], false)
        } else if bytes.len() < SMALL_DOC_THRESHOLD {
            let z = self.evaluate_slices(scope_id, StorageMode::WholeZstd, &[bytes], true);
            if z.total_added_bytes() < bytes.len() as u64 + HEADER_BYTES as u64 + CHUNK_ENTRY_BYTES as u64 {
                z
            } else {
                self.evaluate_slices(scope_id, StorageMode::Passthrough, &[bytes], false)
            }
        } else {
            let mut best = self.evaluate_slices(scope_id, StorageMode::WholeZstd, &[bytes], true);
            // Only evaluate chunking modes when the scope already has chunks to deduplicate against.
            if self.has_any_chunks(scope_id) {
                let fixed_slices: Vec<&[u8]> = bytes.chunks(FIXED_16K).collect();
                let fixed_plan =
                    self.evaluate_slices(scope_id, StorageMode::Fixed16kZstd, &fixed_slices, true);
                if fixed_plan.total_added_bytes() < best.total_added_bytes() {
                    best = fixed_plan;
                }
                let cdc_slices = split_cdc(bytes);
                let cdc_plan =
                    self.evaluate_slices(scope_id, StorageMode::Cdc4kZstd, &cdc_slices, true);
                if cdc_plan.total_added_bytes() < best.total_added_bytes() {
                    best = cdc_plan;
                }
            }
            best
        };
        let selection_elapsed_us = t_sel.elapsed().as_micros();

        // Persist new chunks atomically (never overwrite an existing valid chunk).
        let mut manifest_entries = Vec::with_capacity(best.chunks.len());
        for (entry, payload_opt) in best.chunks {
            let hex = bytes32_to_hex(&entry.chunk_sha256);
            let p = self.chunk_path(scope_id, &hex);
            if let Some(payload) = payload_opt {
                if !p.exists() {
                    write_atomic(&p, &payload)?;
                }
            }
            manifest_entries.push(entry);
        }

        let manifest = CompactManifest {
            format_version: FORMAT_VERSION,
            physical_layout_version: PHYSICAL_LAYOUT_VERSION,
            mode: best.mode,
            input_sha256: input_sha32,
            raw_len: bytes.len() as u64,
            chunks: manifest_entries,
        };
        let man_bytes = manifest.to_bytes();
        let man_path = self.manifest_path(scope_id, &input_hex);
        if !man_path.exists() {
            write_atomic(&man_path, &man_bytes)?;
        }

        // Update logical memory record without modifying physical originals.
        let rec = LogicalMemoryRecord {
            memory_id: memory_id.to_string(),
            scope_id: scope_id.to_string(),
            project_id: project_id.map(String::from),
            logical_path: logical_path.to_string(),
            input_sha256: input_hex.clone(),
            mode: best.mode,
            raw_len: bytes.len() as u64,
            physical_layout_version: PHYSICAL_LAYOUT_VERSION,
            forgotten: false,
            tombstone_reason: None,
        };
        if let Some(pos) = records.iter().position(|r| r.memory_id == memory_id) {
            records[pos] = rec;
        } else {
            records.push(rec);
        }
        self.save_memories_unlocked(scope_id, &records)?;

        Ok(PoolPutReport {
            memory_id: memory_id.to_string(),
            scope_id: scope_id.to_string(),
            input_sha256: input_hex,
            selected_mode: best.mode,
            raw_len: bytes.len() as u64,
            delta_stored_bytes: best.delta_bytes,
            manifest_bytes: man_bytes.len() as u64,
            total_added_bytes: best.delta_bytes + man_bytes.len() as u64,
            reused_chunks: best.reused,
            new_chunks: best.new_count,
            selection_elapsed_us,
        })
    }

    pub fn load_manifest(
        &self,
        scope_id: &str,
        input_sha256: &str,
    ) -> Result<CompactManifest, ChunkPoolError> {
        validate_id(scope_id, true)?;
        let bytes = fs::read(self.manifest_path(scope_id, input_sha256))?;
        CompactManifest::from_bytes(&bytes)
    }

    fn lookup_live_memory(
        &self,
        scope_id: &str,
        memory_id: &str,
    ) -> Result<LogicalMemoryRecord, ChunkPoolError> {
        let records = self.load_memories_unlocked(scope_id)?;
        let Some(rec) = records.into_iter().find(|r| r.memory_id == memory_id) else {
            return Err(ChunkPoolError::MemoryNotFound(memory_id.to_string()));
        };
        if rec.forgotten || self.tombstones_dir(scope_id).join(format!("{memory_id}.json")).exists() {
            return Err(ChunkPoolError::MemoryForgotten(memory_id.to_string()));
        }
        Ok(rec)
    }

    /// Reads and verifies the entire original bytes for a live logical memory.
    pub fn restore_full(&self, scope_id: &str, memory_id: &str) -> Result<Vec<u8>, ChunkPoolError> {
        validate_id(scope_id, true)?;
        validate_id(memory_id, false)?;
        let _mem_lock = PoolFileLock::acquire(&self.memories_lock_path(scope_id))?;
        let rec = self.lookup_live_memory(scope_id, memory_id)?;
        let man = self.load_manifest(scope_id, &rec.input_sha256)?;
        let mut out = Vec::with_capacity(man.raw_len as usize);
        for c in &man.chunks {
            let hex = bytes32_to_hex(&c.chunk_sha256);
            let cp = self.chunk_path(scope_id, &hex);
            if !cp.exists() {
                return Err(ChunkPoolError::ChunkMissing(hex));
            }
            let stored = fs::read(cp)?;
            let raw = if c.zstd_compressed {
                zstd::bulk::decompress(&stored, c.raw_len as usize)
                    .map_err(|e| ChunkPoolError::CorruptManifest(format!("zstd decode: {e}")))?
            } else {
                stored
            };
            let actual = sha256_hex(&raw);
            if actual != hex {
                return Err(ChunkPoolError::ChunkCorrupt {
                    expected: hex,
                    actual,
                });
            }
            out.extend_from_slice(&raw);
        }
        let full_sha = sha256_hex(&out);
        let expected = bytes32_to_hex(&man.input_sha256);
        if full_sha != expected {
            return Err(ChunkPoolError::ChunkCorrupt {
                expected,
                actual: full_sha,
            });
        }
        Ok(out)
    }

    /// Reads only the chunks intersecting `[start, end)` and verifies each read chunk.
    pub fn restore_range(
        &self,
        scope_id: &str,
        memory_id: &str,
        start: u64,
        end: u64,
    ) -> Result<Vec<u8>, ChunkPoolError> {
        validate_id(scope_id, true)?;
        validate_id(memory_id, false)?;
        let _mem_lock = PoolFileLock::acquire(&self.memories_lock_path(scope_id))?;
        let rec = self.lookup_live_memory(scope_id, memory_id)?;
        let man = self.load_manifest(scope_id, &rec.input_sha256)?;
        if end < start || end > man.raw_len {
            return Err(ChunkPoolError::RangeOutOfBounds {
                start,
                end,
                len: man.raw_len,
            });
        }
        let mut out = Vec::with_capacity((end - start) as usize);
        let mut off = 0u64;
        for c in &man.chunks {
            let c_end = off + c.raw_len as u64;
            if c_end <= start {
                off = c_end;
                continue;
            }
            if off >= end {
                break;
            }
            let hex = bytes32_to_hex(&c.chunk_sha256);
            let cp = self.chunk_path(scope_id, &hex);
            if !cp.exists() {
                return Err(ChunkPoolError::ChunkMissing(hex));
            }
            let stored = fs::read(cp)?;
            let raw = if c.zstd_compressed {
                zstd::bulk::decompress(&stored, c.raw_len as usize)
                    .map_err(|e| ChunkPoolError::CorruptManifest(format!("zstd decode: {e}")))?
            } else {
                stored
            };
            let actual = sha256_hex(&raw);
            if actual != hex {
                return Err(ChunkPoolError::ChunkCorrupt {
                    expected: hex,
                    actual,
                });
            }
            let s = start.saturating_sub(off) as usize;
            let e = (end - off).min(c.raw_len as u64) as usize;
            out.extend_from_slice(&raw[s..e]);
            off = c_end;
        }
        Ok(out)
    }

    /// Logical forget only: writes durable tombstone and marks memory forgotten.
    /// Does NOT delete shared physical chunks (physical reclamation is handled by `gc_unreferenced`).
    pub fn forget_logical(
        &self,
        scope_id: &str,
        memory_id: &str,
        reason: &str,
    ) -> Result<(), ChunkPoolError> {
        validate_id(scope_id, true)?;
        validate_id(memory_id, false)?;
        let _mem_lock = PoolFileLock::acquire(&self.memories_lock_path(scope_id))?;
        let mut records = self.load_memories_unlocked(scope_id)?;
        let Some(rec) = records.iter_mut().find(|r| r.memory_id == memory_id) else {
            return Err(ChunkPoolError::MemoryNotFound(memory_id.to_string()));
        };
        let tomb = serde_json::json!({
            "scope_id": scope_id,
            "memory_id": memory_id,
            "input_sha256": rec.input_sha256,
            "reason": reason,
        });
        write_atomic(
            &self.tombstones_dir(scope_id).join(format!("{memory_id}.json")),
            &serde_json::to_vec_pretty(&tomb)?,
        )?;
        rec.forgotten = true;
        rec.tombstone_reason = Some(reason.to_string());
        self.save_memories_unlocked(scope_id, &records)?;
        Ok(())
    }

    /// Recomputes live referenced chunk hashes directly from non-forgotten memories and their manifests.
    pub fn recompute_referenced_chunks(&self, scope_id: &str) -> Result<HashSet<String>, ChunkPoolError> {
        let records = self.load_memories_unlocked(scope_id)?;
        let mut refs = HashSet::new();
        for rec in records {
            if rec.forgotten
                || self
                    .tombstones_dir(scope_id)
                    .join(format!("{}.json", rec.memory_id))
                    .exists()
            {
                continue;
            }
            if let Ok(man) = self.load_manifest(scope_id, &rec.input_sha256) {
                for c in man.chunks {
                    refs.insert(bytes32_to_hex(&c.chunk_sha256));
                }
            }
        }
        Ok(refs)
    }

    /// Physical GC: lock order is strictly `memories.lock` -> `gc.lock`.
    /// Never removes chunks referenced by live manifests or `active_pins`.
    pub fn gc_unreferenced(
        &self,
        scope_id: &str,
        active_pins: &HashSet<String>,
        dry_run: bool,
    ) -> Result<GcReport, ChunkPoolError> {
        validate_id(scope_id, true)?;
        let _mem_lock = PoolFileLock::acquire(&self.memories_lock_path(scope_id))?;
        let _gc_lock = PoolFileLock::acquire(&self.gc_lock_path(scope_id))?;

        let mut live = self.recompute_referenced_chunks(scope_id)?;
        let live_count = live.len();
        for p in active_pins {
            live.insert(p.clone());
        }

        let mut candidates = 0usize;
        let mut removed = 0usize;
        let mut reclaimed = 0u64;
        let chunks_root = self.chunks_dir(scope_id);
        if chunks_root.exists() {
            for shard in fs::read_dir(&chunks_root)? {
                let shard = shard?;
                if !shard.file_type()?.is_dir() {
                    continue;
                }
                for entry in fs::read_dir(shard.path())? {
                    let entry = entry?;
                    if !entry.file_type()?.is_file() {
                        continue;
                    }
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.contains(".tmp.") || live.contains(&name) {
                        continue;
                    }
                    candidates += 1;
                    let sz = entry.metadata()?.len();
                    if !dry_run {
                        fs::remove_file(entry.path())?;
                        removed += 1;
                    }
                    reclaimed += sz;
                }
            }
        }

        Ok(GcReport {
            scope_id: scope_id.to_string(),
            dry_run,
            live_referenced_chunks: live_count,
            candidates_to_remove: candidates,
            removed_chunks: removed,
            reclaimed_bytes: reclaimed,
        })
    }

    /// Total physical disk usage inside a scope directory (chunks + manifests + memories + tombstones).
    pub fn scope_disk_usage(&self, scope_id: &str) -> HashMap<&'static str, u64> {
        let dir_sum = |p: PathBuf| -> u64 {
            if !p.exists() {
                return 0;
            }
            let mut total = 0u64;
            let mut stack = vec![p];
            while let Some(d) = stack.pop() {
                if let Ok(rd) = fs::read_dir(d) {
                    for e in rd.flatten() {
                        let path = e.path();
                        if path.is_dir() {
                            stack.push(path);
                        } else if let Ok(m) = e.metadata() {
                            total += m.len();
                        }
                    }
                }
            }
            total
        };
        let mut map = HashMap::new();
        map.insert("chunks", dir_sum(self.chunks_dir(scope_id)));
        map.insert("manifests", dir_sum(self.manifests_dir(scope_id)));
        map.insert(
            "memories",
            fs::metadata(self.memories_path(scope_id))
                .map(|m| m.len())
                .unwrap_or(0),
        );
        map.insert("tombstones", dir_sum(self.tombstones_dir(scope_id)));
        map
    }

    /// Resumable, dry-run-capable batch migration into the chunk pool.
    pub fn migrate_batch(
        &self,
        scope_id: &str,
        items: &[(String, String, Vec<u8>)], // (memory_id, logical_path, bytes)
        checkpoint_path: &Path,
        max_batch: usize,
        dry_run: bool,
    ) -> Result<MigrationReport, ChunkPoolError> {
        validate_id(scope_id, true)?;
        let mut ckpt: MigrationCheckpoint = if checkpoint_path.exists() {
            serde_json::from_slice(&fs::read(checkpoint_path)?)?
        } else {
            MigrationCheckpoint {
                scope_id: scope_id.to_string(),
                completed_sha256: HashSet::new(),
            }
        };

        let mut processed = 0usize;
        let mut skipped = 0usize;
        let mut bytes_accounted = 0u64;
        for (mem_id, lpath, bytes) in items {
            let sha = sha256_hex(bytes);
            if ckpt.completed_sha256.contains(&sha) {
                skipped += 1;
                continue;
            }
            if processed >= max_batch {
                break;
            }
            if dry_run {
                bytes_accounted += bytes.len() as u64;
            } else {
                let rep = self.put(scope_id, mem_id, None, lpath, bytes, None)?;
                bytes_accounted += rep.total_added_bytes;
                ckpt.completed_sha256.insert(sha);
                write_atomic(checkpoint_path, &serde_json::to_vec_pretty(&ckpt)?)?;
            }
            processed += 1;
        }

        let remaining = items
            .iter()
            .filter(|(_, _, b)| !ckpt.completed_sha256.contains(&sha256_hex(b)))
            .count()
            .saturating_sub(if dry_run { processed } else { 0 });

        Ok(MigrationReport {
            dry_run,
            processed,
            skipped_already_done: skipped,
            remaining,
            estimated_or_written_bytes: bytes_accounted,
        })
    }
}
