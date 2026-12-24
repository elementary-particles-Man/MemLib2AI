//! MLA-REFINE-005 / P1-B (CR-005-P1B-001 remediated):
//! Hybrid lossless deduplicating chunk pool (scope-isolated).
//!
//! Design invariants:
//! - Three-layer identity separation: `memory_id` (logical), `input_sha256` (original),
//!   and `chunk_sha256` (physical chunk content).
//! - Scope isolation: chunks are strictly stored under `scopes/<scope_id>/chunks/`.
//!   Cross-scope sharing is prohibited unless separately approved.
//! - Deterministic candidate selection with a total-storage gain gate
//!   (chunks + compact binary manifest + logical memory metadata overhead).
//! - Logical forgetting (durable tombstone) is separated from physical GC
//!   (fail-closed recomputation from live manifests + grace period + active pins).
//! - Strict unidirectional lock ordering matching `SourceStore`:
//!   1. `catalog/.sources.lock` (`LOCK_SH` for reads, `LOCK_EX` for writes/forget/GC)
//!   2. `scopes/<scope_id>/.gc.lock` (`LOCK_EX` for physical GC)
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
use std::time::{Duration, SystemTime};

pub const MANIFEST_MAGIC: &[u8; 4] = b"MLAC";
pub const FORMAT_VERSION: u16 = 1;
pub const PHYSICAL_LAYOUT_VERSION: u16 = 1;
pub const CHUNK_ENTRY_BYTES: usize = 41; // 32 (sha256) + 4 (raw_len) + 4 (stored_len) + 1 (flags)
pub const HEADER_BYTES: usize = 4 + 2 + 2 + 1 + 32 + 8 + 4; // 53 bytes
const MEMORY_RECORD_OVERHEAD_BYTES: u64 = 256;
const SMALL_DOC_THRESHOLD: usize = 16 * 1024;
const CDC_MIN: usize = 2048;
const CDC_MAX: usize = 16384;
const CDC_MASK: u64 = 0x0FFF; // avg 4 KiB
const FIXED_16K: usize = 16384;
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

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
            _ => Err(ChunkPoolError::CorruptManifest(format!(
                "unknown storage mode {v}"
            ))),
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
        if physical_layout_version != PHYSICAL_LAYOUT_VERSION {
            return Err(ChunkPoolError::CorruptManifest(format!(
                "unsupported physical_layout_version {physical_layout_version}"
            )));
        }
        let mode = StorageMode::from_u8(bytes[8])?;
        let mut input_sha256 = [0u8; 32];
        input_sha256.copy_from_slice(&bytes[9..41]);
        let raw_len = u64::from_le_bytes(bytes[41..49].try_into().unwrap());
        let count = u32::from_le_bytes(bytes[49..53].try_into().unwrap()) as usize;
        let entries_bytes = count
            .checked_mul(CHUNK_ENTRY_BYTES)
            .ok_or_else(|| ChunkPoolError::CorruptManifest("chunk count overflow".into()))?;
        let expected = HEADER_BYTES
            .checked_add(entries_bytes)
            .ok_or_else(|| ChunkPoolError::CorruptManifest("manifest size overflow".into()))?;
        if bytes.len() != expected {
            return Err(ChunkPoolError::CorruptManifest(format!(
                "manifest length mismatch: expected {expected}, got {}",
                bytes.len()
            )));
        }
        let mut chunks = Vec::with_capacity(count);
        let mut sum_raw_len = 0u64;
        let mut off = HEADER_BYTES;
        for _ in 0..count {
            let mut chunk_sha256 = [0u8; 32];
            chunk_sha256.copy_from_slice(&bytes[off..off + 32]);
            let rlen = u32::from_le_bytes(bytes[off + 32..off + 36].try_into().unwrap());
            let slen = u32::from_le_bytes(bytes[off + 36..off + 40].try_into().unwrap());
            let flags = bytes[off + 40];
            if (flags & !1u8) != 0 {
                return Err(ChunkPoolError::CorruptManifest(format!(
                    "unknown chunk flags 0x{flags:02x}"
                )));
            }
            sum_raw_len = sum_raw_len
                .checked_add(rlen as u64)
                .ok_or_else(|| ChunkPoolError::CorruptManifest("chunk raw_len sum overflow".into()))?;
            chunks.push(ChunkEntry {
                chunk_sha256,
                raw_len: rlen,
                stored_len: slen,
                zstd_compressed: (flags & 1) != 0,
            });
            off += CHUNK_ENTRY_BYTES;
        }
        if sum_raw_len != raw_len {
            return Err(ChunkPoolError::CorruptManifest(format!(
                "manifest raw_len mismatch: header={raw_len}, sum(chunks)={sum_raw_len}"
            )));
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
    pub metadata_overhead_bytes: u64,
    pub total_added_bytes: u64,
    pub reused_chunks: usize,
    pub new_chunks: usize,
    pub selection_elapsed_us: u128,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct GcReport {
    pub scope_id: String,
    pub dry_run: bool,
    pub grace_secs: u64,
    pub live_referenced_chunks: usize,
    pub candidates_to_remove: usize,
    pub removed_chunks: usize,
    pub skipped_grace_chunks: usize,
    pub removed_manifests: usize,
    pub skipped_grace_manifests: usize,
    pub reclaimed_bytes: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MigrationCheckpoint {
    pub scope_id: String,
    #[serde(default)]
    pub completed_memory_ids: HashSet<String>,
    /// Legacy field kept only to detect pre-CR-03 checkpoints and avoid silently skipping logical memories.
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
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
    MemoryIdConflict { memory_id: String, existing_sha256: String, new_sha256: String },
    NonByteAligned { valid_bit_len: u64 },
    MemoryNotFound(String),
    MemoryForgotten(String),
    CatalogCorrupt(String),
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
            Self::MemoryIdConflict { memory_id, existing_sha256, new_sha256 } => write!(
                f,
                "memory_id conflict for '{memory_id}': existing sha256={existing_sha256}, new sha256={new_sha256}"
            ),
            Self::NonByteAligned { valid_bit_len } => write!(
                f,
                "non-byte-aligned input ({valid_bit_len} bits); use CompressionStore"
            ),
            Self::MemoryNotFound(m) => write!(f, "memory not found: {m}"),
            Self::MemoryForgotten(m) => write!(f, "memory forgotten: {m}"),
            Self::CatalogCorrupt(msg) => write!(f, "catalog corrupt: {msg}"),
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
    #[cfg(not(unix))]
    lock_path: PathBuf,
}

impl PoolFileLock {
    fn acquire(lock_path: &Path, exclusive: bool) -> Result<Self, ChunkPoolError> {
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent)?;
        }
        #[cfg(unix)]
        {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .open(lock_path)?;
            use std::os::unix::io::AsRawFd;
            const LOCK_SH: i32 = 1;
            const LOCK_EX: i32 = 2;
            extern "C" {
                fn flock(fd: i32, operation: i32) -> i32;
            }
            let op = if exclusive { LOCK_EX } else { LOCK_SH };
            if unsafe { flock(file.as_raw_fd(), op) } != 0 {
                return Err(ChunkPoolError::Io(io::Error::last_os_error()));
            }
            return Ok(Self { file });
        }
        #[cfg(not(unix))]
        {
            // CR-11: real exclusive lock file fallback on non-Unix platforms (fail-closed on timeout).
            let _ = exclusive;
            let guard_path = lock_path.with_extension("held");
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            loop {
                match OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&guard_path)
                {
                    Ok(mut f) => {
                        let _ = write!(f, "{}", std::process::id());
                        let _ = f.sync_all();
                        return Ok(Self {
                            lock_path: guard_path,
                        });
                    }
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        if std::time::Instant::now() >= deadline {
                            return Err(ChunkPoolError::Io(io::Error::new(
                                io::ErrorKind::TimedOut,
                                format!("timed out acquiring lock {}", guard_path.display()),
                            )));
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => return Err(ChunkPoolError::Io(e)),
                }
            }
        }
    }
}

impl Drop for PoolFileLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            const LOCK_UN: i32 = 8;
            extern "C" {
                fn flock(fd: i32, operation: i32) -> i32;
            }
            unsafe {
                let _ = flock(self.file.as_raw_fd(), LOCK_UN);
            }
        }
        #[cfg(not(unix))]
        {
            let _ = fs::remove_file(&self.lock_path);
        }
    }
}

pub fn available_disk_bytes(path: &Path) -> Result<u64, ChunkPoolError> {
    let mut check = path;
    while !check.exists() {
        match check.parent() {
            Some(p) if !p.as_os_str().is_empty() => check = p,
            _ => {
                check = Path::new(".");
                break;
            }
        }
    }
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        #[repr(C)]
        struct StatVfs {
            f_bsize: LibcUlong,
            f_frsize: LibcUlong,
            f_blocks: u64,
            f_bfree: u64,
            f_bavail: u64,
            f_files: u64,
            f_ffree: u64,
            f_favail: u64,
            f_fsid: LibcUlong,
            f_flag: LibcUlong,
            f_namemax: LibcUlong,
            __f_spare: [i32; 6],
        }
        #[cfg(target_pointer_width = "64")]
        type LibcUlong = u64;
        #[cfg(target_pointer_width = "32")]
        type LibcUlong = u32;
        extern "C" {
            fn statvfs(path: *const std::ffi::c_char, buf: *mut StatVfs) -> i32;
        }
        let c_path = CString::new(check.as_os_str().as_bytes())
            .map_err(|_| ChunkPoolError::Io(io::Error::new(io::ErrorKind::InvalidInput, "nul in path")))?;
        let mut st = std::mem::MaybeUninit::<StatVfs>::zeroed();
        let rc = unsafe { statvfs(c_path.as_ptr(), st.as_mut_ptr()) };
        if rc != 0 {
            return Err(ChunkPoolError::Io(io::Error::last_os_error()));
        }
        let st = unsafe { st.assume_init() };
        Ok(st.f_bavail.saturating_mul(st.f_frsize as u64))
    }
    #[cfg(not(unix))]
    {
        Err(ChunkPoolError::Io(io::Error::new(
            io::ErrorKind::Unsupported,
            "statvfs not available on this platform",
        )))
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

/// CR-09: Power-loss-safe atomic write:
/// `create_new` -> `write_all` -> `sync_all` -> `rename` -> parent dir `sync_all`.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ChunkPoolError> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| ChunkPoolError::CorruptManifest("invalid target filename".into()))?;
    let tmp = parent.join(format!(".{fname}.tmp.{}.{}", std::process::id(), seq));
    let res = (|| -> io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        File::open(parent)?.sync_all()
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(ChunkPoolError::Io(e));
    }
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
    if data.len() >= 4 && &data[0..4] == &ZSTD_MAGIC {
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

fn dir_has_entries(dir: &Path) -> Result<bool, ChunkPoolError> {
    match fs::read_dir(dir) {
        Ok(mut rd) => Ok(rd.next().transpose()?.is_some()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(ChunkPoolError::Io(e)),
    }
}

fn is_within_grace(path: &Path, now: SystemTime, grace_secs: u64) -> bool {
    if grace_secs == 0 {
        return false;
    }
    let Ok(meta) = fs::metadata(path) else {
        return true; // fail safe: keep if metadata unreadable
    };
    let Ok(modified) = meta.modified() else {
        return true;
    };
    now.duration_since(modified)
        .map(|age| age < Duration::from_secs(grace_secs))
        .unwrap_or(true)
}

fn decode_and_verify_chunk(
    chunk_path: &Path,
    entry: &ChunkEntry,
) -> Result<Vec<u8>, ChunkPoolError> {
    let hex = bytes32_to_hex(&entry.chunk_sha256);
    if !chunk_path.is_file() {
        return Err(ChunkPoolError::ChunkMissing(hex));
    }
    let stored = fs::read(chunk_path)?;
    if stored.len() != entry.stored_len as usize {
        return Err(ChunkPoolError::CorruptManifest(format!(
            "chunk {hex} stored_len mismatch: expected {}, got {}",
            entry.stored_len,
            stored.len()
        )));
    }
    let raw = if entry.zstd_compressed {
        zstd::bulk::decompress(&stored, entry.raw_len as usize)
            .map_err(|e| ChunkPoolError::CorruptManifest(format!("zstd decode {hex}: {e}")))?
    } else {
        stored
    };
    if raw.len() != entry.raw_len as usize {
        return Err(ChunkPoolError::CorruptManifest(format!(
            "chunk {hex} raw_len mismatch: expected {}, got {}",
            entry.raw_len,
            raw.len()
        )));
    }
    let actual = sha256_hex(&raw);
    if actual != hex {
        return Err(ChunkPoolError::ChunkCorrupt {
            expected: hex,
            actual,
        });
    }
    Ok(raw)
}

fn inspect_existing_chunk(
    chunk_path: &Path,
    expected_hex: &str,
    expected_raw_len: usize,
) -> Result<(u32, bool), ChunkPoolError> {
    let stored = fs::read(chunk_path)?;
    // Try raw match first (exact passthrough/incompressible chunk).
    if stored.len() == expected_raw_len && sha256_hex(&stored) == expected_hex {
        return Ok((stored.len() as u32, false));
    }
    // Otherwise try Zstd decompression when header matches Zstd magic.
    if stored.len() >= 4 && stored[0..4] == ZSTD_MAGIC {
        let decoded = zstd::bulk::decompress(&stored, expected_raw_len).map_err(|e| {
            ChunkPoolError::ChunkCorrupt {
                expected: expected_hex.to_string(),
                actual: format!("zstd-decode-error:{e}"),
            }
        })?;
        let actual = sha256_hex(&decoded);
        if decoded.len() == expected_raw_len && actual == expected_hex {
            return Ok((stored.len() as u32, true));
        }
        return Err(ChunkPoolError::ChunkCorrupt {
            expected: expected_hex.to_string(),
            actual,
        });
    }
    let actual = sha256_hex(&stored);
    Err(ChunkPoolError::ChunkCorrupt {
        expected: expected_hex.to_string(),
        actual,
    })
}

fn validate_manifest_for_record(
    rec: &LogicalMemoryRecord,
    man: &CompactManifest,
) -> Result<(), ChunkPoolError> {
    if man.format_version != FORMAT_VERSION {
        return Err(ChunkPoolError::CorruptManifest(format!(
            "unsupported format_version {}",
            man.format_version
        )));
    }
    if man.physical_layout_version != PHYSICAL_LAYOUT_VERSION
        || man.physical_layout_version != rec.physical_layout_version
    {
        return Err(ChunkPoolError::CorruptManifest(format!(
            "physical_layout_version mismatch: record={}, manifest={}, supported={}",
            rec.physical_layout_version, man.physical_layout_version, PHYSICAL_LAYOUT_VERSION
        )));
    }
    let man_hex = bytes32_to_hex(&man.input_sha256);
    if man_hex != rec.input_sha256 {
        return Err(ChunkPoolError::CorruptManifest(format!(
            "manifest input_sha256 mismatch: record={}, manifest={man_hex}",
            rec.input_sha256
        )));
    }
    if man.raw_len != rec.raw_len {
        return Err(ChunkPoolError::CorruptManifest(format!(
            "manifest raw_len mismatch: record={}, manifest={}",
            rec.raw_len, man.raw_len
        )));
    }
    if man.mode != rec.mode {
        return Err(ChunkPoolError::CorruptManifest(format!(
            "manifest mode mismatch: record={:?}, manifest={:?}",
            rec.mode, man.mode
        )));
    }
    Ok(())
}

struct CandidatePlan {
    mode: StorageMode,
    chunks: Vec<(ChunkEntry, Option<Vec<u8>>)>, // None payload => already present in pool or earlier in doc
    delta_bytes: u64,
    reused: usize,
    new_count: usize,
    manifest_bytes: u64,
    metadata_overhead_bytes: u64,
}

impl CandidatePlan {
    fn total_added_bytes(&self) -> u64 {
        self.delta_bytes + self.manifest_bytes + self.metadata_overhead_bytes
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

    pub fn root(&self) -> &Path {
        &self.root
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

    /// Unified unidirectional lock level 1 (shared with `SourceStore`).
    fn catalog_lock_path(&self) -> PathBuf {
        self.root.join("catalog/.sources.lock")
    }

    /// Unified unidirectional lock level 2 (GC only, acquired after `catalog/.sources.lock`).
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

    fn load_memories_unlocked(
        &self,
        scope_id: &str,
    ) -> Result<Vec<LogicalMemoryRecord>, ChunkPoolError> {
        let path = self.memories_path(scope_id);
        if !path.exists() {
            // CR-01: fail closed if manifests or chunks exist without catalog.
            if dir_has_entries(&self.manifests_dir(scope_id))?
                || dir_has_entries(&self.chunks_dir(scope_id))?
            {
                return Err(ChunkPoolError::CatalogCorrupt(format!(
                    "memories.jsonl missing for scope '{scope_id}' while manifests/chunks exist"
                )));
            }
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for (line_no, line) in fs::read_to_string(path)?.lines().enumerate() {
            if !line.trim().is_empty() {
                let rec: LogicalMemoryRecord = serde_json::from_str(line).map_err(|e| {
                    ChunkPoolError::CatalogCorrupt(format!(
                        "invalid memories.jsonl line {}: {e}",
                        line_no + 1
                    ))
                })?;
                if rec.scope_id != scope_id {
                    return Err(ChunkPoolError::CatalogCorrupt(format!(
                        "scope mismatch in memories.jsonl line {}: expected {scope_id}, got {}",
                        line_no + 1,
                        rec.scope_id
                    )));
                }
                out.push(rec);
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
        metadata_overhead_bytes: u64,
    ) -> Result<CandidatePlan, ChunkPoolError> {
        let mut entries = Vec::with_capacity(slices.len());
        // CR-02: track actual (stored_len, zstd_compressed) for in-document duplicates.
        let mut seen_in_doc: HashMap<String, (u32, bool)> = HashMap::new();
        let mut delta = 0u64;
        let mut reused = 0usize;
        let mut new_count = 0usize;
        for slice in slices {
            let hex = sha256_hex(slice);
            let sha32 = hex_to_bytes32(&hex)?;
            if let Some(&(stored_len, zstd_compressed)) = seen_in_doc.get(&hex) {
                entries.push((
                    ChunkEntry {
                        chunk_sha256: sha32,
                        raw_len: slice.len() as u32,
                        stored_len,
                        zstd_compressed,
                    },
                    None,
                ));
                reused += 1;
                continue;
            }
            let cpath = self.chunk_path(scope_id, &hex);
            if cpath.is_file() {
                // CR-02: verify existing on-disk chunk instead of guessing from size.
                let (stored_len, zstd_compressed) =
                    inspect_existing_chunk(&cpath, &hex, slice.len())?;
                seen_in_doc.insert(hex, (stored_len, zstd_compressed));
                entries.push((
                    ChunkEntry {
                        chunk_sha256: sha32,
                        raw_len: slice.len() as u32,
                        stored_len,
                        zstd_compressed,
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
                let stored_len = payload.len() as u32;
                delta += payload.len() as u64;
                new_count += 1;
                seen_in_doc.insert(hex, (stored_len, z));
                entries.push((
                    ChunkEntry {
                        chunk_sha256: sha32,
                        raw_len: slice.len() as u32,
                        stored_len,
                        zstd_compressed: z,
                    },
                    Some(payload),
                ));
            }
        }
        let manifest_bytes = (HEADER_BYTES + entries.len() * CHUNK_ENTRY_BYTES) as u64;
        Ok(CandidatePlan {
            mode,
            chunks: entries,
            delta_bytes: delta,
            reused,
            new_count,
            manifest_bytes,
            metadata_overhead_bytes,
        })
    }

    fn put_unlocked(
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
            if existing.input_sha256 != input_hex {
                return Err(ChunkPoolError::MemoryIdConflict {
                    memory_id: memory_id.to_string(),
                    existing_sha256: existing.input_sha256.clone(),
                    new_sha256: input_hex,
                });
            }
        }

        let metadata_overhead = MEMORY_RECORD_OVERHEAD_BYTES + logical_path.len() as u64;

        // Deterministic candidate selection with total-storage gain gate (CR-12).
        let best = if looks_compressed_or_high_entropy(bytes) || bytes.is_empty() {
            self.evaluate_slices(scope_id, StorageMode::Passthrough, &[bytes], false, metadata_overhead)?
        } else if bytes.len() < SMALL_DOC_THRESHOLD {
            let z = self.evaluate_slices(scope_id, StorageMode::WholeZstd, &[bytes], true, metadata_overhead)?;
            let raw = self.evaluate_slices(scope_id, StorageMode::Passthrough, &[bytes], false, metadata_overhead)?;
            if z.total_added_bytes() < raw.total_added_bytes() {
                z
            } else {
                raw
            }
        } else {
            let mut best =
                self.evaluate_slices(scope_id, StorageMode::WholeZstd, &[bytes], true, metadata_overhead)?;
            if self.has_any_chunks(scope_id) {
                let fixed_slices: Vec<&[u8]> = bytes.chunks(FIXED_16K).collect();
                let fixed_plan = self.evaluate_slices(
                    scope_id,
                    StorageMode::Fixed16kZstd,
                    &fixed_slices,
                    true,
                    metadata_overhead,
                )?;
                if fixed_plan.total_added_bytes() < best.total_added_bytes() {
                    best = fixed_plan;
                }
                let cdc_slices = split_cdc(bytes);
                let cdc_plan = self.evaluate_slices(
                    scope_id,
                    StorageMode::Cdc4kZstd,
                    &cdc_slices,
                    true,
                    metadata_overhead,
                )?;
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

        // CR-04: if an existing manifest is present for this input_sha256, keep it only if valid
        // AND all its chunks exist; otherwise write the freshly built manifest atomically.
        let new_manifest = CompactManifest {
            format_version: FORMAT_VERSION,
            physical_layout_version: PHYSICAL_LAYOUT_VERSION,
            mode: best.mode,
            input_sha256: input_sha32,
            raw_len: bytes.len() as u64,
            chunks: manifest_entries,
        };
        let man_path = self.manifest_path(scope_id, &input_hex);
        let mut final_mode = new_manifest.mode;
        let mut final_manifest_bytes = new_manifest.encoded_len() as u64;
        let reuse_existing_manifest = if man_path.is_file() {
            match fs::read(&man_path).ok().and_then(|b| CompactManifest::from_bytes(&b).ok()) {
                Some(existing_man)
                    if existing_man.input_sha256 == input_sha32
                        && existing_man.raw_len == bytes.len() as u64
                        && existing_man.chunks.iter().all(|c| {
                            let h = bytes32_to_hex(&c.chunk_sha256);
                            decode_and_verify_chunk(&self.chunk_path(scope_id, &h), c).is_ok()
                        }) =>
                {
                    final_mode = existing_man.mode;
                    final_manifest_bytes = existing_man.encoded_len() as u64;
                    true
                }
                _ => false,
            }
        } else {
            false
        };
        if !reuse_existing_manifest {
            let man_bytes = new_manifest.to_bytes();
            write_atomic(&man_path, &man_bytes)?;
        }

        // Update logical memory record without modifying physical originals.
        let rec = LogicalMemoryRecord {
            memory_id: memory_id.to_string(),
            scope_id: scope_id.to_string(),
            project_id: project_id.map(String::from),
            logical_path: logical_path.to_string(),
            input_sha256: input_hex.clone(),
            mode: final_mode,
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
            selected_mode: final_mode,
            raw_len: bytes.len() as u64,
            delta_stored_bytes: best.delta_bytes,
            manifest_bytes: final_manifest_bytes,
            metadata_overhead_bytes: metadata_overhead,
            total_added_bytes: best.delta_bytes + final_manifest_bytes + metadata_overhead,
            reused_chunks: best.reused,
            new_chunks: best.new_count,
            selection_elapsed_us,
        })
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
        let _cat_lock = PoolFileLock::acquire(&self.catalog_lock_path(), true)?;
        self.put_unlocked(scope_id, memory_id, project_id, logical_path, bytes, valid_bit_len)
    }

    /// Caller already holds exclusive `catalog/.sources.lock`.
    pub(crate) fn put_with_catalog_lock(
        &self,
        scope_id: &str,
        memory_id: &str,
        project_id: Option<&str>,
        logical_path: &str,
        bytes: &[u8],
        valid_bit_len: Option<u64>,
    ) -> Result<PoolPutReport, ChunkPoolError> {
        self.put_unlocked(scope_id, memory_id, project_id, logical_path, bytes, valid_bit_len)
    }

    /// Streaming Passthrough put for large originals (MLA-REFINE-LARGE-INGEST-001).
    /// Two passes over `reader` (File): pass 1 hashes only (no writes) so an
    /// existing memory_id conflict is rejected before any chunk is written;
    /// pass 2 writes 16KiB slices with read_exact. Caller holds the exclusive
    /// catalog lock and must have seeked `reader` to the start.
    pub(crate) fn put_streaming_unlocked(
        &self,
        scope_id: &str,
        memory_id: &str,
        project_id: Option<&str>,
        logical_path: &str,
        reader: &mut File,
    ) -> Result<PoolPutReport, ChunkPoolError> {
        use sha2::{Digest, Sha256};
        use std::io::{Read, Seek, SeekFrom};
        validate_id(scope_id, true)?;
        validate_id(memory_id, false)?;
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
        // Pass 1: hash only.
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; FIXED_16K];
        let mut raw_len: u64 = 0;
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => { hasher.update(&buf[..n]); raw_len += n as u64; }
                Err(e) => return Err(ChunkPoolError::Io(e)),
            }
        }
        let input_hex: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if let Some(existing) = records.iter().find(|r| r.memory_id == memory_id) {
            if existing.input_sha256 == input_hex && existing.raw_len == raw_len {
                return Ok(PoolPutReport {
                    memory_id: memory_id.to_string(),
                    scope_id: scope_id.to_string(),
                    input_sha256: input_hex,
                    selected_mode: StorageMode::Passthrough,
                    raw_len,
                    delta_stored_bytes: 0,
                    manifest_bytes: HEADER_BYTES as u64 + (raw_len / FIXED_16K as u64 + u64::from(raw_len % FIXED_16K as u64 != 0)) * CHUNK_ENTRY_BYTES as u64,
                    metadata_overhead_bytes: MEMORY_RECORD_OVERHEAD_BYTES + logical_path.len() as u64,
                    total_added_bytes: 0,
                    reused_chunks: (raw_len / FIXED_16K as u64 + u64::from(raw_len % FIXED_16K as u64 != 0)) as usize,
                    new_chunks: 0,
                    selection_elapsed_us: 0,
                });
            }
            if existing.input_sha256 != input_hex {
                return Err(ChunkPoolError::MemoryIdConflict {
                    memory_id: memory_id.to_string(),
                    existing_sha256: existing.input_sha256.clone(),
                    new_sha256: input_hex,
                });
            }
        }
        // Pass 2: write 16KiB slices.
        reader.seek(SeekFrom::Start(0)).map_err(|e| ChunkPoolError::Io(e))?;
        let mut entries: Vec<ChunkEntry> = Vec::new();
        let mut seen: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
        let mut delta: u64 = 0;
        let mut reused = 0usize;
        let mut new_count = 0usize;
        loop {
            let start_pos = reader.stream_position().map_err(|e| ChunkPoolError::Io(e))?;
            let n = match reader.read_exact(&mut buf) {
                Ok(()) => buf.len(),
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    let end_pos = reader.stream_position().map_err(|e| ChunkPoolError::Io(e))?;
                    let n = (end_pos - start_pos) as usize;
                    if n == 0 { break; }
                    n
                }
                Err(e) => return Err(ChunkPoolError::Io(e)),
            };
            let slice = &buf[..n];
            let hex = sha256_hex(slice);
            let sha32 = hex_to_bytes32(&hex)?;
            let p = self.chunk_path(scope_id, &hex);
            if !seen.contains_key(&hex) && !p.is_file() {
                write_atomic(&p, slice)?;
                new_count += 1;
                delta += n as u64;
            } else {
                reused += 1;
            }
            seen.insert(hex, true);
            entries.push(ChunkEntry { chunk_sha256: sha32, raw_len: n as u32, stored_len: n as u32, zstd_compressed: false });
        }
        let input_sha32 = hex_to_bytes32(&input_hex)?;
        let manifest = CompactManifest {
            format_version: FORMAT_VERSION,
            physical_layout_version: PHYSICAL_LAYOUT_VERSION,
            mode: StorageMode::Passthrough,
            input_sha256: input_sha32,
            raw_len,
            chunks: entries,
        };
        write_atomic(&self.manifest_path(scope_id, &input_hex), &manifest.to_bytes())?;
        let rec = LogicalMemoryRecord {
            memory_id: memory_id.to_string(),
            scope_id: scope_id.to_string(),
            project_id: project_id.map(String::from),
            logical_path: logical_path.to_string(),
            input_sha256: input_hex.clone(),
            mode: StorageMode::Passthrough,
            raw_len,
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
            selected_mode: StorageMode::Passthrough,
            raw_len,
            delta_stored_bytes: delta,
            manifest_bytes: manifest.encoded_len() as u64,
            metadata_overhead_bytes: MEMORY_RECORD_OVERHEAD_BYTES + logical_path.len() as u64,
            total_added_bytes: delta + manifest.encoded_len() as u64 + MEMORY_RECORD_OVERHEAD_BYTES + logical_path.len() as u64,
            reused_chunks: reused,
            new_chunks: new_count,
            selection_elapsed_us: 0,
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
        if rec.forgotten
            || self
                .tombstones_dir(scope_id)
                .join(format!("{memory_id}.json"))
                .exists()
        {
            return Err(ChunkPoolError::MemoryForgotten(memory_id.to_string()));
        }
        Ok(rec)
    }

    fn restore_full_unlocked(
        &self,
        scope_id: &str,
        memory_id: &str,
    ) -> Result<Vec<u8>, ChunkPoolError> {
        validate_id(scope_id, true)?;
        validate_id(memory_id, false)?;
        let rec = self.lookup_live_memory(scope_id, memory_id)?;
        let man = self.load_manifest(scope_id, &rec.input_sha256)?;
        validate_manifest_for_record(&rec, &man)?;
        let mut out = Vec::with_capacity(man.raw_len as usize);
        for c in &man.chunks {
            let hex = bytes32_to_hex(&c.chunk_sha256);
            let cp = self.chunk_path(scope_id, &hex);
            let raw = decode_and_verify_chunk(&cp, c)?;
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

    /// Reads and verifies the entire original bytes for a live logical memory.
    pub fn restore_full(&self, scope_id: &str, memory_id: &str) -> Result<Vec<u8>, ChunkPoolError> {
        let _cat_lock = PoolFileLock::acquire(&self.catalog_lock_path(), false)?;
        self.restore_full_unlocked(scope_id, memory_id)
    }

    /// Caller already holds shared or exclusive `catalog/.sources.lock`.
    pub(crate) fn restore_full_with_catalog_lock(
        &self,
        scope_id: &str,
        memory_id: &str,
    ) -> Result<Vec<u8>, ChunkPoolError> {
        self.restore_full_unlocked(scope_id, memory_id)
    }

    fn restore_range_unlocked(
        &self,
        scope_id: &str,
        memory_id: &str,
        start: u64,
        end: u64,
    ) -> Result<Vec<u8>, ChunkPoolError> {
        validate_id(scope_id, true)?;
        validate_id(memory_id, false)?;
        let rec = self.lookup_live_memory(scope_id, memory_id)?;
        let man = self.load_manifest(scope_id, &rec.input_sha256)?;
        validate_manifest_for_record(&rec, &man)?;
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
            let raw = decode_and_verify_chunk(&cp, c)?;
            let s = start.saturating_sub(off) as usize;
            let e = (end - off).min(c.raw_len as u64) as usize;
            out.extend_from_slice(&raw[s..e]);
            off = c_end;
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
        let _cat_lock = PoolFileLock::acquire(&self.catalog_lock_path(), false)?;
        self.restore_range_unlocked(scope_id, memory_id, start, end)
    }

    fn forget_logical_unlocked(
        &self,
        scope_id: &str,
        memory_id: &str,
        reason: &str,
    ) -> Result<(), ChunkPoolError> {
        validate_id(scope_id, true)?;
        validate_id(memory_id, false)?;
        let mut records = self.load_memories_unlocked(scope_id)?;
        let Some(rec) = records.iter_mut().find(|r| r.memory_id == memory_id) else {
            return Err(ChunkPoolError::MemoryNotFound(memory_id.to_string()));
        };
        let tomb = serde_json::json!({
            "contract_version": 1,
            "state": "forgotten",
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

    /// Logical forget only: writes durable tombstone and marks memory forgotten.
    /// Does NOT delete shared physical chunks (physical reclamation is handled by `gc_unreferenced`).
    pub fn forget_logical(
        &self,
        scope_id: &str,
        memory_id: &str,
        reason: &str,
    ) -> Result<(), ChunkPoolError> {
        let _cat_lock = PoolFileLock::acquire(&self.catalog_lock_path(), true)?;
        self.forget_logical_unlocked(scope_id, memory_id, reason)
    }

    /// Caller already holds exclusive `catalog/.sources.lock`.
    pub(crate) fn forget_logical_with_catalog_lock(
        &self,
        scope_id: &str,
        memory_id: &str,
        reason: &str,
    ) -> Result<(), ChunkPoolError> {
        self.forget_logical_unlocked(scope_id, memory_id, reason)
    }

    /// CR-01: fail-closed recomputation of live chunk hashes AND live manifest SHAs.
    /// Any missing/corrupt manifest or corrupt catalog aborts immediately with `Err`.
    pub fn recompute_referenced_state(
        &self,
        scope_id: &str,
    ) -> Result<(HashSet<String>, HashSet<String>), ChunkPoolError> {
        let records = self.load_memories_unlocked(scope_id)?;
        let mut live_chunks = HashSet::new();
        let mut live_manifests = HashSet::new();
        for rec in records {
            if rec.forgotten
                || self
                    .tombstones_dir(scope_id)
                    .join(format!("{}.json", rec.memory_id))
                    .exists()
            {
                continue;
            }
            let man = self.load_manifest(scope_id, &rec.input_sha256)?;
            validate_manifest_for_record(&rec, &man)?;
            live_manifests.insert(rec.input_sha256.clone());
            for c in man.chunks {
                live_chunks.insert(bytes32_to_hex(&c.chunk_sha256));
            }
        }
        Ok((live_chunks, live_manifests))
    }

    /// Backward-compatible wrapper returning only live chunk SHA-256 set.
    pub fn recompute_referenced_chunks(
        &self,
        scope_id: &str,
    ) -> Result<HashSet<String>, ChunkPoolError> {
        self.recompute_referenced_state(scope_id)
            .map(|(chunks, _)| chunks)
    }

    /// Physical GC with grace period (CR-01, CR-04, CR-07, CR-14).
    /// Lock order is strictly `catalog/.sources.lock` -> `scopes/<scope_id>/.gc.lock`.
    /// Never removes chunks or manifests referenced by live memories, `active_pins`, or within `grace_secs`.
    pub fn gc_unreferenced_with_grace(
        &self,
        scope_id: &str,
        active_pins: &HashSet<String>,
        grace_secs: u64,
        dry_run: bool,
    ) -> Result<GcReport, ChunkPoolError> {
        validate_id(scope_id, true)?;
        let _cat_lock = PoolFileLock::acquire(&self.catalog_lock_path(), true)?;
        let _gc_lock = PoolFileLock::acquire(&self.gc_lock_path(scope_id), true)?;

        let (mut live_chunks, live_manifests) = self.recompute_referenced_state(scope_id)?;
        let live_count = live_chunks.len();
        for p in active_pins {
            live_chunks.insert(p.clone());
        }

        let now = SystemTime::now();
        let mut candidates = 0usize;
        let mut removed = 0usize;
        let mut skipped_grace_chunks = 0usize;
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
                    if name.contains(".tmp.") || live_chunks.contains(&name) {
                        continue;
                    }
                    if is_within_grace(&entry.path(), now, grace_secs) {
                        skipped_grace_chunks += 1;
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

        // CR-04: also remove unreferenced `.mlac` manifests outside grace period and active_pins.
        let mut removed_manifests = 0usize;
        let mut skipped_grace_manifests = 0usize;
        let manifests_root = self.manifests_dir(scope_id);
        if manifests_root.exists() {
            for entry in fs::read_dir(&manifests_root)? {
                let entry = entry?;
                if !entry.file_type()?.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                let Some(sha) = name.strip_suffix(".mlac") else {
                    continue;
                };
                if name.contains(".tmp.")
                    || live_manifests.contains(sha)
                    || active_pins.contains(sha)
                {
                    continue;
                }
                if is_within_grace(&entry.path(), now, grace_secs) {
                    skipped_grace_manifests += 1;
                    continue;
                }
                let sz = entry.metadata()?.len();
                if !dry_run {
                    fs::remove_file(entry.path())?;
                    removed_manifests += 1;
                }
                reclaimed += sz;
            }
        }

        Ok(GcReport {
            scope_id: scope_id.to_string(),
            dry_run,
            grace_secs,
            live_referenced_chunks: live_count,
            candidates_to_remove: candidates,
            removed_chunks: removed,
            skipped_grace_chunks,
            removed_manifests,
            skipped_grace_manifests,
            reclaimed_bytes: reclaimed,
        })
    }

    /// Physical GC with zero grace period (backward-compatible wrapper).
    pub fn gc_unreferenced(
        &self,
        scope_id: &str,
        active_pins: &HashSet<String>,
        dry_run: bool,
    ) -> Result<GcReport, ChunkPoolError> {
        self.gc_unreferenced_with_grace(scope_id, active_pins, 0, dry_run)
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

    /// CR-03 / CR-08: Resumable, dry-run-capable batch migration keyed by logical `memory_id`,
    /// with checkpoint scope validation and pre-flight free-space check.
    pub fn migrate_batch_with_space_check(
        &self,
        scope_id: &str,
        items: &[(String, String, Vec<u8>)], // (memory_id, logical_path, bytes)
        checkpoint_path: &Path,
        max_batch: usize,
        dry_run: bool,
        min_free_reserve_bytes: u64,
    ) -> Result<MigrationReport, ChunkPoolError> {
        validate_id(scope_id, true)?;
        let mut ckpt: MigrationCheckpoint = if checkpoint_path.exists() {
            let loaded: MigrationCheckpoint = serde_json::from_slice(&fs::read(checkpoint_path)?)?;
            if loaded.scope_id != scope_id {
                return Err(ChunkPoolError::InvalidScope(format!(
                    "checkpoint scope mismatch: expected '{scope_id}', got '{}'",
                    loaded.scope_id
                )));
            }
            loaded
        } else {
            MigrationCheckpoint {
                scope_id: scope_id.to_string(),
                completed_memory_ids: HashSet::new(),
                completed_sha256: HashSet::new(),
            }
        };

        // CR-08: verify free disk space before writing anything.
        if !dry_run {
            let pending_bytes: u64 = items
                .iter()
                .filter(|(mid, _, _)| !ckpt.completed_memory_ids.contains(mid))
                .take(max_batch)
                .map(|(_, _, b)| b.len() as u64 + HEADER_BYTES as u64 + CHUNK_ENTRY_BYTES as u64 + MEMORY_RECORD_OVERHEAD_BYTES)
                .sum();
            let needed = pending_bytes.saturating_add(min_free_reserve_bytes);
            let available = available_disk_bytes(&self.root)?;
            if available < needed {
                return Err(ChunkPoolError::InsufficientSpace { needed, available });
            }
        }

        let mut processed = 0usize;
        let mut skipped = 0usize;
        let mut bytes_accounted = 0u64;
        for (mem_id, lpath, bytes) in items {
            if ckpt.completed_memory_ids.contains(mem_id) {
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
                ckpt.completed_memory_ids.insert(mem_id.clone());
                write_atomic(checkpoint_path, &serde_json::to_vec_pretty(&ckpt)?)?;
            }
            processed += 1;
        }

        let remaining = items
            .iter()
            .filter(|(mid, _, _)| !ckpt.completed_memory_ids.contains(mid))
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

    /// Resumable, dry-run-capable batch migration into the chunk pool.
    pub fn migrate_batch(
        &self,
        scope_id: &str,
        items: &[(String, String, Vec<u8>)], // (memory_id, logical_path, bytes)
        checkpoint_path: &Path,
        max_batch: usize,
        dry_run: bool,
    ) -> Result<MigrationReport, ChunkPoolError> {
        self.migrate_batch_with_space_check(scope_id, items, checkpoint_path, max_batch, dry_run, 0)
    }
}
