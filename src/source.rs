use crate::bits::{BitBuffer, BitError, BitOrder, BitRange};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_reader(mut reader: impl Read) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 1024 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ByteRange {
    pub start: u64,
    pub end: u64,
}

impl ByteRange {
    pub fn new(start: u64, end: u64) -> Result<Self, SourceError> {
        if start > end {
            return Err(SourceError::InvalidByteRange { start, end });
        }
        Ok(Self { start, end })
    }

    pub fn len(self) -> u64 {
        self.end - self.start
    }

    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SourceIdentity {
    pub sha256: String,
    pub byte_len: u64,
    pub valid_bit_len: u64,
    pub bit_order: BitOrder,
    /// Registration-generation binding is runtime/catalog metadata. It is
    /// deliberately skipped in the existing JSON artifact ABI.
    #[serde(skip, default)]
    pub source_generation: Option<String>,
}

impl SourceIdentity {
    pub fn generation_id(&self) -> String {
        self.source_generation
            .clone()
            .unwrap_or_else(|| format!("original:{}:{}", self.sha256, self.valid_bit_len))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SourceRecord {
    #[serde(default)]
    pub source_id: Option<String>,
    pub source_sha256: String,
    #[serde(default)]
    pub source_generation: Option<String>,
    #[serde(default)]
    pub relative_path: Option<String>,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub original_path: Option<String>,
    #[serde(default)]
    pub source_type: Option<String>,
    #[serde(default)]
    pub encoding: Option<String>,
    #[serde(default)]
    pub bom: Option<bool>,
    #[serde(default)]
    pub newline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RegistrationResult {
    pub source_sha256: String,
    pub source_generation: String,
    pub byte_len: u64,
    pub size_bytes: u64,
    pub relative_path: Option<String>,
    pub source_path: PathBuf,
    pub source_map_path: PathBuf,
    pub catalog_appended: bool,
    pub already_present: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SourceAliasRecord {
    pub source_sha256: String,
    pub relative_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum LogicalPathKind {
    Canonical,
    LegacyTempUnknown,
    Missing,
}

pub fn classify_logical_path(relative_path: Option<&str>) -> LogicalPathKind {
    match relative_path.map(str::trim) {
        None | Some("") => LogicalPathKind::Missing,
        Some(p) if p.starts_with("reg-") => LogicalPathKind::LegacyTempUnknown,
        Some(_) => LogicalPathKind::Canonical,
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ForgetResult {
    pub source_sha256: String,
    pub source_generation: String,
    pub tombstone_path: PathBuf,
    pub removed_paths: Vec<PathBuf>,
    pub already_forgotten: bool,
}

#[derive(Debug)]
pub enum SourceError {
    Io(io::Error),
    Json(serde_json::Error),
    SourceNotFound(String),
    SourceForgotten(String),
    SourceHashMismatch { expected: String, actual: String },
    UnsupportedSourceType(String),
    InvalidByteRange { start: u64, end: u64 },
    RangeOutOfBounds { range: ByteRange, byte_len: u64 },
    Bit(BitError),
    UnsafePath(PathBuf),
    InvalidLogicalPath(String),
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::Json(error) => write!(f, "JSON error: {error}"),
            Self::SourceNotFound(hash) => write!(f, "source not found: {hash}"),
            Self::SourceForgotten(hash) => write!(f, "source is forgotten: {hash}"),
            Self::SourceHashMismatch { expected, actual } => {
                write!(
                    f,
                    "source SHA-256 mismatch: expected {expected}, got {actual}"
                )
            }
            Self::UnsupportedSourceType(extension) => {
                write!(f, "unsupported source type: {extension}")
            }
            Self::InvalidByteRange { start, end } => write!(f, "invalid byte range {start}..{end}"),
            Self::RangeOutOfBounds { range, byte_len } => {
                write!(f, "byte range {:?} exceeds source length {byte_len}", range)
            }
            Self::Bit(error) => write!(f, "bit error: {error}"),
            Self::UnsafePath(path) => {
                write!(f, "source path escapes store root: {}", path.display())
            }
            Self::InvalidLogicalPath(path) => {
                write!(f, "invalid logical path: {path}")
            }
        }
    }
}

impl std::error::Error for SourceError {}

impl From<io::Error> for SourceError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for SourceError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

impl From<BitError> for SourceError {
    fn from(value: BitError) -> Self {
        Self::Bit(value)
    }
}

#[derive(Clone, Debug)]
pub struct SourceStore {
    root: PathBuf,
}

impl SourceStore {
    pub fn open(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn list_records(&self) -> Result<Vec<SourceRecord>, SourceError> {
        let _lock = CatalogLock::acquire(&self.root, false)?;
        self.list_records_unlocked()
    }

    fn list_records_unlocked(&self) -> Result<Vec<SourceRecord>, SourceError> {
        let path = self.root.join("catalog/sources.jsonl");
        if !path.exists() {
            return Ok(Vec::new());
        }
        let mut records = Vec::new();
        for line in fs::read_to_string(path)?.lines() {
            if !line.trim().is_empty() {
                records.push(serde_json::from_str(line)?);
            }
        }
        Ok(records)
    }

    fn find_record_unlocked(
        &self,
        expected_sha256: &str,
    ) -> Result<Option<SourceRecord>, SourceError> {
        let catalog_path = self.root.join("catalog/sources.jsonl");
        let meta = match fs::metadata(&catalog_path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(SourceError::Io(e)),
        };
        let cur_len = meta.len();
        let loc = lookup_catalog_offset(&self.root, &catalog_path, cur_len, expected_sha256)?;
        let Some((offset, len)) = loc else {
            return Ok(None);
        };
        let mut file = File::open(&catalog_path)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut buf = vec![0u8; len as usize];
        file.read_exact(&mut buf)?;
        let record: SourceRecord = serde_json::from_slice(&buf)?;
        Ok(Some(record))
    }

    pub fn list_aliases(&self) -> Result<Vec<SourceAliasRecord>, SourceError> {
        let _lock = CatalogLock::acquire(&self.root, false)?;
        self.list_aliases_unlocked()
    }

    fn list_aliases_unlocked(&self) -> Result<Vec<SourceAliasRecord>, SourceError> {
        let path = self.root.join("catalog/aliases.jsonl");
        if !path.exists() {
            return Ok(Vec::new());
        }
        let mut aliases = Vec::new();
        for line in fs::read_to_string(path)?.lines() {
            if !line.trim().is_empty() {
                aliases.push(serde_json::from_str(line)?);
            }
        }
        Ok(aliases)
    }

    pub fn find_record(&self, expected_sha256: &str) -> Result<Option<SourceRecord>, SourceError> {
        let _lock = CatalogLock::acquire(&self.root, false)?;
        self.find_record_unlocked(expected_sha256)
    }

    pub fn find_records_by_sha(&self, expected_sha256: &str) -> Result<Vec<SourceRecord>, SourceError> {
        let _lock = CatalogLock::acquire(&self.root, false)?;
        let mut out = self.list_records_unlocked()?;
        out.retain(|r| r.source_sha256 == expected_sha256);
        Ok(out)
    }

    pub fn find_record_by_memory_id(&self, memory_id: &str) -> Result<Option<SourceRecord>, SourceError> {
        let _lock = CatalogLock::acquire(&self.root, false)?;
        let out = self.list_records_unlocked()?;
        Ok(out.into_iter().find(|r| r.memory_id.as_deref() == Some(memory_id)))
    }

    /// Deterministic logical memory ID decoupled from content SHA-256 alone (CR2-01).
    pub fn derive_memory_id(scope_id: &str, logical_path: &str, source_sha256: &str) -> String {
        let seed = format!("{scope_id}\0{logical_path}\0{source_sha256}");
        let digest = sha256_hex(seed.as_bytes());
        format!("mem_{}", &digest[..24])
    }

    /// Checks whether a specific logical `(scope_id, memory_id)` has a durable tombstone.
    /// FC-01: fail-closed on non-`NotFound` I/O errors (e.g. `EACCES`, `EIO`).
    pub fn is_memory_forgotten(&self, scope_id: &str, memory_id: &str) -> bool {
        let path = self
            .root
            .join("scopes")
            .join(scope_id)
            .join("tombstones")
            .join(format!("{memory_id}.json"));
        tombstone_exists_fail_closed(&path)
    }

    /// P0: Checks whether an unscoped logical `memory_id` has a durable tombstone
    /// under `forgotten/memories/<memory_id>.json`.
    /// FC-01: fail-closed on non-`NotFound` I/O errors and unsafe `memory_id`.
    pub fn is_unscoped_memory_forgotten(&self, memory_id: &str) -> bool {
        if !is_safe_memory_id(memory_id) {
            return true;
        }
        tombstone_exists_fail_closed(&self.unscoped_memory_tombstone_path(memory_id))
    }

    /// P0 / ADD-02: Unified check across SHA-wide, scoped logical, and unscoped logical tombstones.
    pub fn is_record_forgotten(&self, rec: &SourceRecord) -> bool {
        if self.is_forgotten(&rec.source_sha256).unwrap_or(true) {
            return true;
        }
        match (&rec.scope_id, &rec.memory_id) {
            (Some(s), Some(m)) => self.is_memory_forgotten(s, m),
            (None, Some(m)) => self.is_unscoped_memory_forgotten(m),
            _ => false,
        }
    }

    fn unscoped_memory_tombstone_path(&self, memory_id: &str) -> PathBuf {
        self.root
            .join("forgotten")
            .join("memories")
            .join(format!("{memory_id}.json"))
    }

    /// P0 (internal/trusted library API): Independent logical forget for
    /// `legacy unscoped + explicit memory_id`. NOT exposed on the MCP tool surface.
    /// External/untrusted callers MUST use `forget_memory_unscoped_authorized()`.
    /// Writes unified `contract_version: 1, state: "forgotten"` tombstone under
    /// `forgotten/memories/<memory_id>.json` without affecting `forgotten/<sha>.json`,
    /// shared originals, or sibling logical memories (including scoped memories with the same name).
    pub fn forget_memory_unscoped(
        &self,
        memory_id: &str,
        reason: &str,
    ) -> Result<(), SourceError> {
        self.forget_memory_unscoped_inner(memory_id, reason, None)
    }

    /// P0 / ADD-03 / FC-04 (external authorization boundary API): Authorized unscoped logical forget.
    /// `allowed_scopes` must permit `"*"` or the target record's `source_sha256`
    /// (matching `record_allowed()` for unscoped records).
    /// Unauthorized requests return `Err(SourceError::SourceForgotten(...))`, which maps to
    /// `MlaError::forbidden("FORBIDDEN")` via `From<SourceError>`, without writing any tombstone.
    pub fn forget_memory_unscoped_authorized(
        &self,
        memory_id: &str,
        reason: &str,
        allowed_scopes: &[String],
    ) -> Result<(), SourceError> {
        self.forget_memory_unscoped_inner(memory_id, reason, Some(allowed_scopes))
    }

    fn forget_memory_unscoped_inner(
        &self,
        memory_id: &str,
        reason: &str,
        allowed_scopes: Option<&[String]>,
    ) -> Result<(), SourceError> {
        if !is_safe_memory_id(memory_id) {
            return Err(SourceError::InvalidLogicalPath(format!(
                "invalid memory_id: {memory_id}"
            )));
        }
        let _catalog_guard = CatalogLock::acquire(&self.root, true)?;
        let records = self.list_records_unlocked()?;
        let rec = records
            .into_iter()
            .find(|r| r.scope_id.is_none() && r.memory_id.as_deref() == Some(memory_id))
            .ok_or_else(|| SourceError::SourceNotFound(memory_id.to_string()))?;
        if let Some(scopes) = allowed_scopes {
            let permitted = scopes.iter().any(|s| s == "*" || s == &rec.source_sha256);
            if !permitted {
                return Err(SourceError::SourceForgotten(format!(
                    "unauthorized forget request for memory_id '{memory_id}'"
                )));
            }
        }
        let tomb = serde_json::json!({
            "contract_version": 1,
            "state": "forgotten",
            "memory_id": memory_id,
            "scope_id": serde_json::Value::Null,
            "input_sha256": rec.source_sha256,
            "storage_backend": rec.storage_backend.unwrap_or_else(|| "legacy".to_string()),
            "reason": reason,
        });
        write_atomic_file(
            &self.unscoped_memory_tombstone_path(memory_id),
            &serde_json::to_vec_pretty(&tomb)?,
        )?;
        Ok(())
    }

    /// CR2-02 / CR6-03: Logical-memory-scoped forget for both `chunk_pool` and `legacy` scoped records.
    /// Does NOT publish a SHA-wide `forgotten/<sha>.json` tombstone and does NOT remove
    /// chunks/original/normalized data shared with other live logical memories.
    pub fn forget_memory(
        &self,
        scope_id: &str,
        memory_id: &str,
        reason: &str,
    ) -> Result<(), SourceError> {
        let _catalog_guard = CatalogLock::acquire(&self.root, true)?;
        let records = self.list_records_unlocked()?;
        if let Some(rec) = records.into_iter().find(|r| {
            r.scope_id.as_deref() == Some(scope_id) && r.memory_id.as_deref() == Some(memory_id)
        }) {
            if rec.storage_backend.as_deref() == Some("chunk_pool") {
                let pool = crate::chunk_pool::ChunkPoolStore::open(&self.root);
                return pool
                    .forget_logical_with_catalog_lock(scope_id, memory_id, reason)
                    .map_err(|e| match e {
                        crate::chunk_pool::ChunkPoolError::MemoryNotFound(m) => {
                            SourceError::SourceNotFound(m)
                        }
                        other => SourceError::Io(io::Error::new(io::ErrorKind::Other, other.to_string())),
                    });
            }
            // Legacy scoped logical forget: write durable logical tombstone only.
            let tomb_path = self
                .root
                .join("scopes")
                .join(scope_id)
                .join("tombstones")
                .join(format!("{memory_id}.json"));
            let tomb = serde_json::json!({
                "contract_version": 1,
                "state": "forgotten",
                "scope_id": scope_id,
                "memory_id": memory_id,
                "input_sha256": rec.source_sha256,
                "storage_backend": rec.storage_backend.unwrap_or_else(|| "legacy".to_string()),
                "reason": reason,
            });
            write_atomic_file(&tomb_path, &serde_json::to_vec_pretty(&tomb)?)?;
            return Ok(());
        }
        // Fallback for standalone ChunkPoolStore records not listed in catalog/sources.jsonl.
        let pool = crate::chunk_pool::ChunkPoolStore::open(&self.root);
        pool.forget_logical_with_catalog_lock(scope_id, memory_id, reason)
            .map_err(|e| match e {
                crate::chunk_pool::ChunkPoolError::MemoryNotFound(m) => SourceError::SourceNotFound(m),
                other => SourceError::Io(io::Error::new(io::ErrorKind::Other, other.to_string())),
            })
    }

    /// CR5-02: Opens a `SourceDocument` bound strictly to an already-authorized `SourceRecord`,
    /// preserving its `scope_id`, `memory_id`, `source_sha256`, and `source_generation`
    /// (including `scope_id=None, memory_id=Some(...)`).
    pub fn source_for_record(&self, rec: &SourceRecord) -> Result<SourceDocument, SourceError> {
        let _lock = CatalogLock::acquire(&self.root, false)?;
        if self.is_forgotten(&rec.source_sha256)? {
            return Err(SourceError::SourceForgotten(rec.source_sha256.clone()));
        }
        if let (Some(ref scope_id), Some(ref memory_id)) = (&rec.scope_id, &rec.memory_id) {
            if self.is_memory_forgotten(scope_id, memory_id) {
                return Err(SourceError::SourceForgotten(memory_id.clone()));
            }
        } else if let (None, Some(ref memory_id)) = (&rec.scope_id, &rec.memory_id) {
            if self.is_unscoped_memory_forgotten(memory_id) {
                return Err(SourceError::SourceForgotten(memory_id.clone()));
            }
        }
        let sha = rec.source_sha256.clone();
        if rec.storage_backend.as_deref() == Some("chunk_pool") {
            let (Some(ref scope_id), Some(ref memory_id)) = (&rec.scope_id, &rec.memory_id) else {
                return Err(SourceError::SourceNotFound(sha));
            };
            let man_path = self
                .root
                .join("scopes")
                .join(scope_id)
                .join("manifests")
                .join(format!("{sha}.mlac"));
            if !man_path.is_file() {
                return Err(SourceError::SourceNotFound(memory_id.clone()));
            }
            // CR7-02: Validate CompactManifest header ONLY (no chunk decompression) against record.
            let man_bytes = fs::read(&man_path)?;
            let man = crate::chunk_pool::CompactManifest::from_bytes(&man_bytes)
                .map_err(|e| SourceError::Io(io::Error::new(io::ErrorKind::InvalidData, e.to_string())))?;
            let man_sha_hex: String = man.input_sha256.iter().map(|b| format!("{b:02x}")).collect();
            if man_sha_hex != sha {
                return Err(SourceError::SourceHashMismatch {
                    expected: sha,
                    actual: man_sha_hex,
                });
            }
            if man.physical_layout_version != crate::chunk_pool::PHYSICAL_LAYOUT_VERSION {
                return Err(SourceError::Io(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unsupported physical_layout_version {}", man.physical_layout_version),
                )));
            }
            if let Some(expected_len) = rec.size_bytes {
                if man.raw_len != expected_len {
                    return Err(SourceError::Io(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("manifest raw_len mismatch: record={expected_len}, manifest={}", man.raw_len),
                    )));
                }
            }
            let byte_len = man.raw_len;
            return Ok(SourceDocument {
                path: man_path,
                expected_sha256: sha,
                byte_len,
                record: Some(rec.clone()),
                root: self.root.clone(),
                chunk_pool_ref: Some((scope_id.clone(), memory_id.clone())),
            });
        }
        // Legacy record (scoped or unscoped): verify candidate file SHA-256 matches rec.source_sha256.
        let source_dir = self.root.join("sources").join(&sha);
        let mut candidates = fs::read_dir(&source_dir)
            .map_err(|_| SourceError::SourceNotFound(sha.clone()))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(is_original_filename)
            })
            .collect::<Vec<_>>();
        candidates.sort();
        let mut matched: Option<(PathBuf, u64)> = None;
        let mut last_actual: Option<String> = None;
        for cand in candidates {
            let actual = sha256_reader(File::open(&cand)?)?;
            if actual == sha {
                let len = fs::metadata(&cand)?.len();
                matched = Some((cand, len));
                break;
            }
            last_actual = Some(actual);
        }
        let (path, byte_len) = match matched {
            Some(pair) => pair,
            None => {
                if let Some(actual) = last_actual {
                    return Err(SourceError::SourceHashMismatch {
                        expected: sha,
                        actual,
                    });
                }
                return Err(SourceError::SourceNotFound(sha));
            }
        };
        Ok(SourceDocument {
            path,
            expected_sha256: sha,
            byte_len,
            record: Some(rec.clone()),
            root: self.root.clone(),
            chunk_pool_ref: None,
        })
    }

    /// CR5-04: Recovers orphaned internal atomic-write temp files (`*.tmp-*`, `*.tmp.*`)
    /// under exclusive `catalog/.sources.lock`, proving no cooperating writer holds the store lock.
    /// Never removes lock files or unrecognized files; reports all skipped/error counts.
    pub fn recover_internal_tmp_files(&self) -> InternalTmpReport {
        let mut report = InternalTmpReport::default();
        let Ok(_lock) = CatalogLock::acquire(&self.root, true) else {
            report.errors.push("failed to acquire exclusive catalog lock".into());
            return report;
        };
        let subdirs = ["catalog", "sources", "normalized", "forgotten", "scopes"];
        let mut stack: Vec<PathBuf> = subdirs
            .iter()
            .map(|s| self.root.join(s))
            .filter(|p| p.is_dir())
            .collect();
        while let Some(dir) = stack.pop() {
            let rd = match fs::read_dir(&dir) {
                Ok(rd) => rd,
                Err(e) => {
                    report.errors.push(format!("read_dir {}: {e}", dir.display()));
                    continue;
                }
            };
            for entry_res in rd {
                let entry = match entry_res {
                    Ok(e) => e,
                    Err(e) => {
                        report.errors.push(format!("entry error in {}: {e}", dir.display()));
                        continue;
                    }
                };
                let p = entry.path();
                let Ok(ft) = entry.file_type() else {
                    report.skipped_unsafe += 1;
                    continue;
                };
                if ft.is_dir() {
                    stack.push(p);
                    continue;
                }
                if !ft.is_file() {
                    report.skipped_unsafe += 1;
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".lock") {
                    continue;
                }
                let is_internal_tmp = name.contains(".tmp-") || name.contains(".tmp.");
                if !is_internal_tmp {
                    continue;
                }
                // CR6-01: Strictly require a known internal temp-file pattern with a parseable dead PID.
                // Never delete when PID cannot be parsed, ownership is unknown, PID is live/current,
                // or target OS cannot verify PID liveness.
                let Some(pid) = parse_internal_tmp_pid(&name) else {
                    report.skipped_unsafe += 1;
                    continue;
                };
                if pid == 0 || pid == std::process::id() || is_unix_pid_alive(pid) {
                    report.skipped_unsafe += 1;
                    continue;
                }
                match fs::remove_file(&p) {
                    Ok(()) => report.removed += 1,
                    Err(e) => report.errors.push(format!("remove {}: {e}", p.display())),
                }
            }
        }
        report
    }

    /// Resolves a specific `SourceDocument` by `(scope_id, memory_id)` for both
    /// `chunk_pool` and `legacy` scoped records (CR2-01 / CR2-02 / CR3-01 / CR3-02).
    pub fn source_by_memory_id(
        &self,
        scope_id: &str,
        memory_id: &str,
    ) -> Result<SourceDocument, SourceError> {
        let _lock = CatalogLock::acquire(&self.root, false)?;
        if self.is_memory_forgotten(scope_id, memory_id) {
            return Err(SourceError::SourceForgotten(memory_id.to_string()));
        }
        let records = self.list_records_unlocked()?;
        let rec = records
            .into_iter()
            .find(|r| r.scope_id.as_deref() == Some(scope_id) && r.memory_id.as_deref() == Some(memory_id))
            .ok_or_else(|| SourceError::SourceNotFound(memory_id.to_string()))?;
        if self.is_forgotten(&rec.source_sha256)? {
            return Err(SourceError::SourceForgotten(rec.source_sha256));
        }
        let sha = rec.source_sha256.clone();
        if rec.storage_backend.as_deref() == Some("chunk_pool") {
            let man_path = self
                .root
                .join("scopes")
                .join(scope_id)
                .join("manifests")
                .join(format!("{sha}.mlac"));
            if !man_path.is_file() {
                return Err(SourceError::SourceNotFound(memory_id.to_string()));
            }
            // CR7-02: header-only validation (no chunk decompression).
            let man_bytes = fs::read(&man_path)?;
            let man = crate::chunk_pool::CompactManifest::from_bytes(&man_bytes)
                .map_err(|e| SourceError::Io(io::Error::new(io::ErrorKind::InvalidData, e.to_string())))?;
            let man_sha_hex: String = man.input_sha256.iter().map(|b| format!("{b:02x}")).collect();
            if man_sha_hex != sha {
                return Err(SourceError::SourceHashMismatch {
                    expected: sha,
                    actual: man_sha_hex,
                });
            }
            if man.physical_layout_version != crate::chunk_pool::PHYSICAL_LAYOUT_VERSION {
                return Err(SourceError::Io(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unsupported physical_layout_version {}", man.physical_layout_version),
                )));
            }
            if let Some(expected_len) = rec.size_bytes {
                if man.raw_len != expected_len {
                    return Err(SourceError::Io(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("manifest raw_len mismatch: record={expected_len}, manifest={}", man.raw_len),
                    )));
                }
            }
            return Ok(SourceDocument {
                path: man_path,
                expected_sha256: sha,
                byte_len: man.raw_len,
                record: Some(rec),
                root: self.root.clone(),
                chunk_pool_ref: Some((scope_id.to_string(), memory_id.to_string())),
            });
        }
        // Legacy scoped record: verify candidate file SHA-256 matches expected_sha256 (CR4-02).
        let source_dir = self.root.join("sources").join(&sha);
        let mut candidates = fs::read_dir(&source_dir)
            .map_err(|_| SourceError::SourceNotFound(sha.clone()))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(is_original_filename)
            })
            .collect::<Vec<_>>();
        candidates.sort();
        let mut matched: Option<(PathBuf, u64)> = None;
        let mut last_actual: Option<String> = None;
        for cand in candidates {
            let actual = sha256_reader(File::open(&cand)?)?;
            if actual == sha {
                let len = fs::metadata(&cand)?.len();
                matched = Some((cand, len));
                break;
            }
            last_actual = Some(actual);
        }
        let (path, byte_len) = match matched {
            Some(pair) => pair,
            None => {
                if let Some(actual) = last_actual {
                    return Err(SourceError::SourceHashMismatch {
                        expected: sha,
                        actual,
                    });
                }
                return Err(SourceError::SourceNotFound(sha));
            }
        };
        Ok(SourceDocument {
            path,
            expected_sha256: sha,
            byte_len,
            record: Some(rec),
            root: self.root.clone(),
            chunk_pool_ref: None,
        })
    }

    /// Registers in-memory bytes directly into the scope-isolated `ChunkPoolStore`
    /// with NO `.mla-tmp/` temporary file (CR2-01 / CR3-03).
    /// Returns `(RegistrationResult, persisted_record)`.
    pub fn register_bytes_in_chunk_pool_with_id(
        &self,
        bytes: &[u8],
        extension: &str,
        logical_path: Option<&str>,
        scope_id: &str,
        explicit_memory_id: Option<&str>,
    ) -> Result<(RegistrationResult, SourceRecord), SourceError> {
        let _ = logical_path;
        let normalized_logical = match logical_path {
            Some(raw) => Some(
                normalize_logical_path(raw)
                    .ok_or_else(|| SourceError::InvalidLogicalPath(raw.to_string()))?,
            ),
            None => None,
        };

        let extension = extension.to_ascii_lowercase();
        if !matches!(extension.as_str(), "md" | "txt" | "json" | "html") {
            return Err(SourceError::UnsupportedSourceType(extension));
        }
        let source_sha256 = sha256_hex(bytes);

        let _catalog_guard = CatalogLock::acquire(&self.root, true)?;
        if self.is_forgotten(&source_sha256)? {
            return Err(SourceError::SourceForgotten(source_sha256));
        }

        let logical_for_pool = normalized_logical
            .clone()
            .unwrap_or_else(|| format!("{source_sha256}.{extension}"));

        let memory_id = match explicit_memory_id {
            Some(mid) if !mid.is_empty() => mid.to_string(),
            _ => Self::derive_memory_id(scope_id, &logical_for_pool, &source_sha256),
        };
        if self.is_memory_forgotten(scope_id, &memory_id) {
            return Err(SourceError::SourceForgotten(memory_id));
        }

        let pool = crate::chunk_pool::ChunkPoolStore::open(&self.root);
        let pool_rep = pool
            .put_with_catalog_lock(
                scope_id,
                &memory_id,
                Some(scope_id),
                &logical_for_pool,
                bytes,
                Some(bytes.len() as u64 * 8),
            )
            .map_err(|e| match e {
                crate::chunk_pool::ChunkPoolError::MemoryForgotten(m) => SourceError::SourceForgotten(m),
                other => SourceError::Io(io::Error::new(io::ErrorKind::InvalidData, other.to_string())),
            })?;

        let parsed = crate::parser::parse_source(bytes)
            .map_err(|error| SourceError::Io(io::Error::new(io::ErrorKind::InvalidData, error)))?;
        let normalized_dir = normalized_dir_for_sha(&self.root, &source_sha256);
        fs::create_dir_all(&normalized_dir)?;
        let source_map_path = normalized_dir.join("source-map.json");
        if !source_map_path.exists() {
            let mut map_bytes = serde_json::to_vec_pretty(&parsed)?;
            map_bytes.push(b'\n');
            write_atomic_file(&source_map_path, &map_bytes)?;
        }

        let catalog = self.root.join("catalog/sources.jsonl");
        let existing_records = self.list_records_unlocked()?;
        let existing_same_mem = existing_records.iter().find(|r| {
            r.scope_id.as_deref() == Some(scope_id) && r.memory_id.as_deref() == Some(&memory_id)
        });
        let catalog_appended = existing_same_mem.is_none();
        let already_present = !catalog_appended;
        let saved_record = if let Some(rec) = existing_same_mem {
            rec.clone()
        } else {
            if let Some(parent) = catalog.parent() {
                fs::create_dir_all(parent)?;
            }
            let record = SourceRecord {
                source_id: Some(memory_id.clone()),
                source_sha256: source_sha256.clone(),
                source_generation: Some(format!("original:{}:{}", source_sha256, bytes.len() * 8)),
                relative_path: Some(logical_for_pool.clone()),
                size_bytes: Some(bytes.len() as u64),
                original_path: None,
                source_type: Some(extension),
                encoding: Some("utf-8-or-binary".to_string()),
                bom: Some(bytes.starts_with(b"\xef\xbb\xbf")),
                newline: Some(if bytes.windows(2).any(|pair| pair == b"\r\n") {
                    "crlf".to_string()
                } else {
                    "lf-or-none".to_string()
                }),
                storage_backend: Some("chunk_pool".to_string()),
                scope_id: Some(scope_id.to_string()),
                memory_id: Some(pool_rep.memory_id.clone()),
            };
            let mut line = serde_json::to_vec(&record)?;
            let line_len = line.len() as u64;
            line.push(b'\n');
            let mut file = OpenOptions::new().create(true).append(true).open(&catalog)?;
            let offset = file.seek(SeekFrom::End(0))?;
            file.write_all(&line)?;
            file.sync_all()?;
            let new_len = offset + line.len() as u64;
            update_catalog_index_after_append(
                &self.root,
                &catalog,
                &source_sha256,
                offset,
                line_len,
                new_len,
            );
            record
        };
        let source_generation = saved_record
            .source_generation
            .clone()
            .unwrap_or_else(|| format!("original:{source_sha256}:{}", bytes.len() * 8));
        let size_bytes = saved_record.size_bytes.unwrap_or(bytes.len() as u64);
        let relative_path = saved_record.relative_path.clone();
        let source_path = self
            .root
            .join("scopes")
            .join(scope_id)
            .join("manifests")
            .join(format!("{source_sha256}.mlac"));
        Ok((
            RegistrationResult {
                source_generation,
                source_sha256,
                byte_len: size_bytes,
                size_bytes,
                relative_path,
                source_path,
                source_map_path,
                catalog_appended,
                already_present,
            },
            saved_record,
        ))
    }

    /// Streaming binary-original registration (MLA-REFINE-LARGE-INGEST-001).
    /// Streams `input` into the Chunk Pool in 16KiB slices (no full-file RAM load),
    /// skips the text-only extension gate and the text parser. SHA-256 is computed
    /// by the pool over the streamed bytes; the caller must have already verified
    /// the whole-original SHA-256 against the declared value before calling.
    pub fn register_streamed_file_in_chunk_pool_with_id(
        &self,
        input: &Path,
        logical_path: Option<&str>,
        scope_id: &str,
        explicit_memory_id: Option<&str>,
    ) -> Result<(RegistrationResult, SourceRecord), SourceError> {
        use std::io::Read;
        let normalized_logical = match logical_path {
            Some(raw) => Some(
                normalize_logical_path(raw)
                    .ok_or_else(|| SourceError::InvalidLogicalPath(raw.to_string()))?,
            ),
            None => None,
        };
        // Extension comes from the logical path first (streaming staging files
        // have a .tmp name; the logical path carries the real type, e.g. pdf).
        let ext = normalized_logical
            .as_deref()
            .and_then(|p| Path::new(p).extension().and_then(|v| v.to_str()))
            .map(|s| s.to_ascii_lowercase())
            .or_else(|| input.extension().and_then(|v| v.to_str()).map(|s| s.to_ascii_lowercase().into()))
            .unwrap_or_else(|| "bin".to_string());
        let logical_for_pool = normalized_logical
            .clone()
            .unwrap_or_else(|| input.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "original".to_string()));
        let _catalog_guard = CatalogLock::acquire(&self.root, true)?;
        // Whole-file SHA is computed by a streaming pass first, so forgotten /
        // idempotency checks use the true original hash without loading bytes.
        let sha = sha256_reader(File::open(input)?)?;
        if self.is_forgotten(&sha)? {
            return Err(SourceError::SourceForgotten(sha));
        }
        let memory_id = match explicit_memory_id {
            Some(mid) if !mid.is_empty() => mid.to_string(),
            _ => Self::derive_memory_id(scope_id, &logical_for_pool, &sha),
        };
        if self.is_memory_forgotten(scope_id, &memory_id) {
            return Err(SourceError::SourceForgotten(memory_id));
        }
        let pool = crate::chunk_pool::ChunkPoolStore::open(&self.root);
        let mut reader = File::open(input)?;
        reader.seek(SeekFrom::Start(0))?;
        // Reuse pool streaming put while holding the exclusive catalog lock.
        let report = pool.put_streaming_unlocked(scope_id, &memory_id, Some(scope_id), &logical_for_pool, &mut reader)
            .map_err(|e| SourceError::Io(io::Error::new(io::ErrorKind::InvalidData, e.to_string())))?;
        let existing_records = self.list_records_unlocked()?;
        let existing_same_mem = existing_records.iter().find(|r| {
            r.scope_id.as_deref() == Some(scope_id) && r.memory_id.as_deref() == Some(&memory_id)
        });
        let catalog_appended = existing_same_mem.is_none();
        let saved_record = if let Some(rec) = existing_same_mem {
            rec.clone()
        } else {
            let record = SourceRecord {
                source_id: Some(memory_id.clone()),
                source_sha256: sha.clone(),
                source_generation: Some(format!("original:{}:{}", sha, report.raw_len * 8)),
                relative_path: Some(logical_for_pool.clone()),
                size_bytes: Some(report.raw_len),
                original_path: None,
                source_type: Some(ext),
                encoding: Some("utf-8-or-binary".to_string()),
                bom: Some(false),
                newline: Some("lf-or-none".to_string()),
                storage_backend: Some("chunk_pool".to_string()),
                scope_id: Some(scope_id.to_string()),
                memory_id: Some(memory_id.clone()),
            };
            let catalog = self.root.join("catalog/sources.jsonl");
            if let Some(parent) = catalog.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut line = serde_json::to_vec(&record)?;
            let line_len = line.len() as u64;
            line.push(b'\n');
            let mut file = OpenOptions::new().create(true).append(true).open(&catalog)?;
            let offset = file.seek(SeekFrom::End(0))?;
            file.write_all(&line)?;
            file.sync_all()?;
            let new_len = offset + line.len() as u64;
            update_catalog_index_after_append(&self.root, &catalog, &sha, offset, line_len, new_len);
            record
        };
        let source_path = self.root.join("scopes").join(scope_id).join("manifests").join(format!("{sha}.mlac"));
        Ok((
            RegistrationResult {
                source_generation: saved_record.source_generation.clone().unwrap_or_default(),
                source_sha256: sha,
                byte_len: report.raw_len,
                size_bytes: report.raw_len,
                relative_path: saved_record.relative_path.clone(),
                source_path: source_path.clone(),
                source_map_path: source_path,
                catalog_appended,
                already_present: !catalog_appended,
            },
            saved_record,
        ))
    }

    /// Registers a byte-aligned source directly into the scope-isolated `ChunkPoolStore`
    /// with an independent logical `memory_id` (CR2-01) and zero duplicate `sources/<sha>/original.*`.
    pub fn register_file_in_chunk_pool_with_id(
        &self,
        input: &Path,
        logical_path: Option<&str>,
        scope_id: &str,
        explicit_memory_id: Option<&str>,
    ) -> Result<(RegistrationResult, String), SourceError> {
        let bytes = fs::read(input)?;
        let ext = input
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("bin");
        let fallback = logical_path.map(String::from).or_else(|| {
            input
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.starts_with("reg-") && !n.starts_with('.'))
        });
        let (reg, rec) = self.register_bytes_in_chunk_pool_with_id(
            &bytes,
            ext,
            fallback.as_deref(),
            scope_id,
            explicit_memory_id,
        )?;
        Ok((reg, rec.memory_id.unwrap_or_default()))
    }

    /// Registers in-memory bytes using the legacy `sources/<sha>/original.*` backend
    /// with NO `.mla-tmp/` temporary file (CR3-03) and optional persisted `(scope_id, memory_id)` (CR3-01).
    pub fn register_bytes_legacy_with_scope(
        &self,
        bytes: &[u8],
        extension: &str,
        logical_path: Option<&str>,
        scope_id: Option<&str>,
        explicit_memory_id: Option<&str>,
    ) -> Result<(RegistrationResult, SourceRecord), SourceError> {
        let _ = logical_path;
        let normalized_logical = match logical_path {
            Some(raw) => Some(
                normalize_logical_path(raw)
                    .ok_or_else(|| SourceError::InvalidLogicalPath(raw.to_string()))?,
            ),
            None => None,
        };
        let extension = extension.to_ascii_lowercase();
        if !matches!(extension.as_str(), "md" | "txt" | "json" | "html") {
            return Err(SourceError::UnsupportedSourceType(extension));
        }
        let source_sha256 = sha256_hex(bytes);
        // CR4-03 / CR5-03: Acquire exclusive CatalogLock and check forgotten + logical ID conflict
        // BEFORE creating any directory, original.* file, or source-map.json!
        let _catalog_guard = CatalogLock::acquire(&self.root, true)?;
        if self.is_forgotten(&source_sha256)? {
            return Err(SourceError::SourceForgotten(source_sha256));
        }

        let memory_id = match (scope_id, explicit_memory_id) {
            (_, Some(mid)) if !mid.is_empty() => Some(mid.to_string()),
            (Some(s), _) => {
                let lp = normalized_logical
                    .as_deref()
                    .unwrap_or(&source_sha256);
                Some(Self::derive_memory_id(s, lp, &source_sha256))
            }
            (None, _) => None,
        };
        if let (Some(s), Some(m)) = (scope_id, memory_id.as_deref()) {
            if self.is_memory_forgotten(s, m) {
                return Err(SourceError::SourceForgotten(m.to_string()));
            }
        } else if let (None, Some(m)) = (scope_id, memory_id.as_deref()) {
            if self.is_unscoped_memory_forgotten(m) {
                return Err(SourceError::SourceForgotten(m.to_string()));
            }
        }

        let catalog = self.root.join("catalog/sources.jsonl");
        let existing_records = self.list_records_unlocked()?;
        if let Some(ref mid) = memory_id {
            if let Some(conflict) = existing_records.iter().find(|r| {
                r.scope_id.as_deref() == scope_id
                    && r.memory_id.as_deref() == Some(mid.as_str())
                    && r.source_sha256 != source_sha256
            }) {
                return Err(SourceError::InvalidLogicalPath(format!(
                    "memory_id conflict for '{mid}': existing sha256={}, new sha256={source_sha256}",
                    conflict.source_sha256
                )));
            }
        }

        let source_dir = self.root.join("sources").join(&source_sha256);
        fs::create_dir_all(&source_dir)?;
        let requested_source_path = source_dir.join(format!("original.{extension}"));
        let mut source_path = requested_source_path.clone();
        let mut already_present = false;
        if requested_source_path.exists() {
            let actual = sha256_reader(File::open(&requested_source_path)?)?;
            if actual != source_sha256 {
                return Err(SourceError::SourceHashMismatch {
                    expected: source_sha256.clone(),
                    actual,
                });
            }
            already_present = true;
        } else {
            for entry in fs::read_dir(&source_dir)? {
                let entry = entry?;
                let candidate = entry.path();
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if !entry.file_type()?.is_file() || !is_original_filename(&name_str) {
                    continue;
                }
                let actual = sha256_reader(File::open(&candidate)?)?;
                if actual != source_sha256 {
                    return Err(SourceError::SourceHashMismatch {
                        expected: source_sha256.clone(),
                        actual,
                    });
                }
                source_path = candidate;
                already_present = true;
                break;
            }
        }
        if !already_present {
            write_atomic_file(&source_path, bytes)?;
        }

        let parsed = crate::parser::parse_source(bytes)
            .map_err(|error| SourceError::Io(io::Error::new(io::ErrorKind::InvalidData, error)))?;
        let normalized_dir = normalized_dir_for_sha(&self.root, &source_sha256);
        fs::create_dir_all(&normalized_dir)?;
        let source_map_path = normalized_dir.join("source-map.json");
        if !source_map_path.exists() {
            let mut map_bytes = serde_json::to_vec_pretty(&parsed)?;
            map_bytes.push(b'\n');
            write_atomic_file(&source_map_path, &map_bytes)?;
        }

        let existing = if scope_id.is_some() || memory_id.is_some() {
            existing_records.iter().find(|r| {
                r.source_sha256 == source_sha256
                    && r.scope_id.as_deref() == scope_id
                    && r.memory_id == memory_id
            })
        } else {
            existing_records.iter().find(|r| {
                r.source_sha256 == source_sha256
                    && r.scope_id.is_none()
                    && r.memory_id.is_none()
            })
        };
        let catalog_appended = existing.is_none();
        let saved_record = if catalog_appended {
            if let Some(parent) = catalog.parent() {
                fs::create_dir_all(parent)?;
            }
            let record = SourceRecord {
                source_id: memory_id.clone().or_else(|| Some(source_sha256.clone())),
                source_sha256: source_sha256.clone(),
                source_generation: Some(format!("original:{}:{}", source_sha256, bytes.len() * 8)),
                relative_path: normalized_logical.clone(),
                size_bytes: Some(bytes.len() as u64),
                original_path: None,
                source_type: Some(extension),
                encoding: Some("utf-8-or-binary".to_string()),
                bom: Some(bytes.starts_with(b"\xef\xbb\xbf")),
                newline: Some(if bytes.windows(2).any(|pair| pair == b"\r\n") {
                    "crlf".to_string()
                } else {
                    "lf-or-none".to_string()
                }),
                storage_backend: if scope_id.is_some() {
                    Some("legacy".to_string())
                } else {
                    None
                },
                scope_id: scope_id.map(String::from),
                memory_id,
            };
            let mut line = serde_json::to_vec(&record)?;
            let line_len = line.len() as u64;
            line.push(b'\n');
            let mut file = OpenOptions::new().create(true).append(true).open(&catalog)?;
            let offset = file.seek(SeekFrom::End(0))?;
            file.write_all(&line)?;
            file.sync_all()?;
            let new_len = offset + line.len() as u64;
            update_catalog_index_after_append(
                &self.root,
                &catalog,
                &source_sha256,
                offset,
                line_len,
                new_len,
            );
            record
        } else {
            let rec = existing.expect("existing record present").clone();
            if let Some(ref alias_path) = normalized_logical {
                if rec.relative_path.as_deref() != Some(alias_path.as_str()) {
                    let aliases = self.list_aliases_unlocked()?;
                    let already_aliased = aliases.iter().any(|a| {
                        a.source_sha256 == source_sha256
                            && a.relative_path == *alias_path
                            && a.scope_id.as_deref() == scope_id
                    });
                    if !already_aliased {
                        let alias_file = self.root.join("catalog/aliases.jsonl");
                        if let Some(parent) = alias_file.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        let alias_rec = SourceAliasRecord {
                            source_sha256: source_sha256.clone(),
                            relative_path: alias_path.clone(),
                            scope_id: scope_id.map(String::from),
                            memory_id: rec.memory_id.clone(),
                        };
                        let mut file = OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(alias_file)?;
                        serde_json::to_writer(&mut file, &alias_rec)?;
                        file.write_all(b"\n")?;
                        file.sync_all()?;
                    }
                }
            }
            rec
        };
        let source_generation = saved_record
            .source_generation
            .clone()
            .unwrap_or_else(|| format!("original:{source_sha256}:{}", bytes.len() * 8));
        let size_bytes = saved_record.size_bytes.unwrap_or(bytes.len() as u64);
        let relative_path = saved_record.relative_path.clone();
        Ok((
            RegistrationResult {
                source_generation,
                source_sha256,
                byte_len: size_bytes,
                size_bytes,
                relative_path,
                source_path,
                source_map_path,
                catalog_appended,
                already_present,
            },
            saved_record,
        ))
    }

    /// Registers a byte-aligned source directly into the scope-isolated `ChunkPoolStore`
    /// without duplicating `sources/<sha>/original.*`. Still maintains `catalog/sources.jsonl`,
    /// `catalog/aliases.jsonl`, `sources.idx`, and `normalized/.../source-map.json`.
    pub fn register_file_in_chunk_pool(
        &self,
        input: &Path,
        logical_path: Option<&str>,
        scope_id: &str,
    ) -> Result<RegistrationResult, SourceError> {
        self.register_file_in_chunk_pool_with_id(input, logical_path, scope_id, None)
            .map(|(reg, _)| reg)
    }

    pub fn register_file(&self, input: &Path) -> Result<RegistrationResult, SourceError> {
        self.register_file_with_logical_path(input, None)
    }

    pub fn register_file_with_logical_path(
        &self,
        input: &Path,
        logical_path: Option<&str>,
    ) -> Result<RegistrationResult, SourceError> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
        let next_seq = || TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let normalized_logical = match logical_path {
            Some(raw) => Some(
                normalize_logical_path(raw)
                    .ok_or_else(|| SourceError::InvalidLogicalPath(raw.to_string()))?,
            ),
            None => None,
        };

        let bytes = fs::read(input)?;
        let source_sha256 = sha256_hex(&bytes);
        let extension = input
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| "bin".to_string());
        if !matches!(extension.as_str(), "md" | "txt" | "json" | "html") {
            return Err(SourceError::UnsupportedSourceType(extension));
        }
        if self.is_forgotten(&source_sha256)? {
            return Err(SourceError::SourceForgotten(source_sha256));
        }
        let source_root = self.root.join("sources");
        let source_dir = source_root.join(&source_sha256);
        fs::create_dir_all(&source_dir)?;
        let requested_source_path = source_dir.join(format!("original.{extension}"));
        let mut source_path = requested_source_path.clone();
        let mut already_present = false;
        if requested_source_path.exists() {
            let actual = sha256_reader(File::open(&requested_source_path)?)?;
            if actual != source_sha256 {
                return Err(SourceError::SourceHashMismatch {
                    expected: source_sha256.clone(),
                    actual,
                });
            }
            already_present = true;
        } else {
            for entry in fs::read_dir(&source_dir)? {
                let entry = entry?;
                let candidate = entry.path();
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if !entry.file_type()?.is_file() || !is_original_filename(&name_str) {
                    continue;
                }
                let actual = sha256_reader(File::open(&candidate)?)?;
                if actual != source_sha256 {
                    return Err(SourceError::SourceHashMismatch {
                        expected: source_sha256.clone(),
                        actual,
                    });
                }
                source_path = candidate;
                already_present = true;
                break;
            }
        }
        if !already_present {
            let temporary = source_dir.join(format!(
                ".original.tmp-{}-{}",
                std::process::id(),
                next_seq()
            ));
            {
                let mut file = File::create(&temporary)?;
                file.write_all(&bytes)?;
                file.sync_all()?;
            }
            fs::rename(&temporary, &source_path)?;
        }

        let parsed = crate::parser::parse_source(&bytes)
            .map_err(|error| SourceError::Io(io::Error::new(io::ErrorKind::InvalidData, error)))?;
        let normalized_dir = self
            .root
            .join("normalized")
            .join(format!("mla-rust-{}", &source_sha256[..12]));
        fs::create_dir_all(&normalized_dir)?;
        let source_map_path = normalized_dir.join("source-map.json");
        if !source_map_path.exists() {
            let temporary = normalized_dir.join(format!(
                ".source-map.tmp-{}-{}",
                std::process::id(),
                next_seq()
            ));
            {
                let mut file = File::create(&temporary)?;
                serde_json::to_writer_pretty(&mut file, &parsed)?;
                file.write_all(b"\n")?;
                file.sync_all()?;
            }
            fs::rename(&temporary, &source_map_path)?;
        }

        let _catalog_guard = CatalogLock::acquire(&self.root, true)?;
        // Re-check forgotten state under exclusive lock to prevent register/forget races.
        if self.is_forgotten(&source_sha256)? {
            return Err(SourceError::SourceForgotten(source_sha256));
        }
        let catalog = self.root.join("catalog/sources.jsonl");
        let existing = self.find_record_unlocked(&source_sha256)?;
        let catalog_appended = existing.is_none();
        let fallback_rel = input
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.starts_with("reg-") && !name.starts_with('.'));
        let saved_record = if catalog_appended {
            if let Some(parent) = catalog.parent() {
                fs::create_dir_all(parent)?;
            }
            let record = SourceRecord {
                source_id: Some(source_sha256.clone()),
                source_sha256: source_sha256.clone(),
                source_generation: Some(format!("original:{}:{}", source_sha256, bytes.len() * 8)),
                relative_path: normalized_logical.clone().or(fallback_rel),
                size_bytes: Some(bytes.len() as u64),
                original_path: None,
                source_type: Some(extension),
                encoding: Some("utf-8-or-binary".to_string()),
                bom: Some(bytes.starts_with(b"\xef\xbb\xbf")),
                newline: Some(if bytes.windows(2).any(|pair| pair == b"\r\n") {
                    "crlf".to_string()
                } else {
                    "lf-or-none".to_string()
                }),
                storage_backend: None,
                scope_id: None,
                memory_id: None,
            };
            let mut line = serde_json::to_vec(&record)?;
            let line_len = line.len() as u64;
            line.push(b'\n');
            let mut file = OpenOptions::new().create(true).append(true).open(&catalog)?;
            let offset = file.seek(SeekFrom::End(0))?;
            file.write_all(&line)?;
            file.sync_all()?;
            let new_len = offset + line.len() as u64;
            update_catalog_index_after_append(
                &self.root,
                &catalog,
                &source_sha256,
                offset,
                line_len,
                new_len,
            );
            record
        } else {
            let rec = existing.expect("existing record present");
            if let Some(ref alias_path) = normalized_logical {
                if rec.relative_path.as_deref() != Some(alias_path.as_str()) {
                    let aliases = self.list_aliases_unlocked()?;
                    let already_aliased = aliases.iter().any(|a| {
                        a.source_sha256 == source_sha256 && a.relative_path == *alias_path
                    });
                    if !already_aliased {
                        let alias_file = self.root.join("catalog/aliases.jsonl");
                        if let Some(parent) = alias_file.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        let alias_rec = SourceAliasRecord {
                            source_sha256: source_sha256.clone(),
                            relative_path: alias_path.clone(),
                            scope_id: None,
                            memory_id: None,
                        };
                        let mut file = OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(alias_file)?;
                        serde_json::to_writer(&mut file, &alias_rec)?;
                        file.write_all(b"\n")?;
                        file.sync_all()?;
                    }
                }
            }
            rec
        };
        let source_generation = saved_record
            .source_generation
            .clone()
            .unwrap_or_else(|| format!("original:{source_sha256}:{}", bytes.len() * 8));
        let size_bytes = saved_record.size_bytes.unwrap_or(bytes.len() as u64);
        let relative_path = saved_record.relative_path.clone();
        Ok(RegistrationResult {
            source_generation,
            source_sha256,
            byte_len: size_bytes,
            size_bytes,
            relative_path,
            source_path,
            source_map_path,
            catalog_appended,
            already_present,
        })
    }

    pub fn source(&self, expected_sha256: &str) -> Result<SourceDocument, SourceError> {
        let _lock = CatalogLock::acquire(&self.root, false)?;
        self.source_unlocked(expected_sha256)
    }

    fn source_unlocked(&self, expected_sha256: &str) -> Result<SourceDocument, SourceError> {
        if !is_sha256(expected_sha256) {
            return Err(SourceError::SourceNotFound(expected_sha256.to_string()));
        }
        if self.is_forgotten(expected_sha256)? {
            return Err(SourceError::SourceForgotten(expected_sha256.to_string()));
        }
        let record = self.find_record_unlocked(expected_sha256)?;
        // CR-06: resolve chunk-pool-backed sources directly without requiring sources/<sha>/original.*
        if let Some(ref rec) = record {
            if rec.storage_backend.as_deref() == Some("chunk_pool") {
                if let (Some(ref scope_id), Some(ref memory_id)) = (&rec.scope_id, &rec.memory_id) {
                    let man_path = self
                        .root
                        .join("scopes")
                        .join(scope_id)
                        .join("manifests")
                        .join(format!("{expected_sha256}.mlac"));
                    if !man_path.is_file() {
                        return Err(SourceError::SourceNotFound(expected_sha256.to_string()));
                    }
                    let byte_len = rec.size_bytes.unwrap_or(0);
                    let chunk_pool_ref = Some((scope_id.clone(), memory_id.clone()));
                    return Ok(SourceDocument {
                        path: man_path,
                        expected_sha256: expected_sha256.to_string(),
                        byte_len,
                        record,
                        root: self.root.clone(),
                        chunk_pool_ref,
                    });
                }
            }
        }
        let source_dir = self.root.join("sources").join(expected_sha256);
        let mut candidates = fs::read_dir(&source_dir)
            .map_err(|_| SourceError::SourceNotFound(expected_sha256.to_string()))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(is_original_filename)
            })
            .collect::<Vec<_>>();
        candidates.sort();
        let path = candidates
            .into_iter()
            .find(|path| path.is_file())
            .ok_or_else(|| SourceError::SourceNotFound(expected_sha256.to_string()))?;
        let root = self
            .root
            .canonicalize()
            .unwrap_or_else(|_| self.root.clone());
        let canonical_parent = path
            .parent()
            .and_then(|parent| parent.canonicalize().ok())
            .ok_or_else(|| SourceError::SourceNotFound(expected_sha256.to_string()))?;
        if !canonical_parent.starts_with(root.join("sources")) {
            return Err(SourceError::UnsafePath(path));
        }
        let metadata = fs::metadata(&path)?;
        Ok(SourceDocument {
            path,
            expected_sha256: expected_sha256.to_string(),
            byte_len: metadata.len(),
            record,
            root: self.root.clone(),
            chunk_pool_ref: None,
        })
    }

    /// Irrevocably forget one source in this store and the explicitly supplied
    /// derived files. The tombstone is published before removal so a crash
    /// cannot make a forgotten source eligible for reads or regeneration.
    /// Callers must pass exact artifact/sidecar paths; directories are refused.
    pub fn forget_source(
        &self,
        expected_sha256: &str,
        derived_paths: &[PathBuf],
    ) -> Result<ForgetResult, SourceError> {
        if !is_sha256(expected_sha256) {
            return Err(SourceError::SourceNotFound(expected_sha256.to_string()));
        }
        let _catalog_guard = CatalogLock::acquire(&self.root, true)?;
        let tombstone_path = self.tombstone_path(expected_sha256);
        if tombstone_path.is_file() {
            let tombstone: ForgetTombstone = serde_json::from_slice(&fs::read(&tombstone_path)?)?;
            if tombstone.source_sha256 != expected_sha256 {
                return Err(SourceError::SourceHashMismatch {
                    expected: expected_sha256.to_string(),
                    actual: tombstone.source_sha256,
                });
            }
            let removed_paths = remove_exact_files(derived_paths)?;
            return Ok(ForgetResult {
                source_sha256: expected_sha256.to_string(),
                source_generation: tombstone.source_generation,
                tombstone_path,
                removed_paths,
                already_forgotten: true,
            });
        }

        let source = self.source_unlocked(expected_sha256)?;
        let identity = source.identity_with_catalog_lock()?;
        validate_exact_files(derived_paths)?;
        let normalized_dir = self
            .root
            .join("normalized")
            .join(format!("mla-rust-{}", &expected_sha256[..12]));
        if normalized_dir.exists() {
            let source_map = normalized_dir.join("source-map.json");
            if source_map.is_file() {
                let map: serde_json::Value = serde_json::from_slice(&fs::read(&source_map)?)?;
                if map.get("source_sha256").and_then(serde_json::Value::as_str)
                    != Some(expected_sha256)
                {
                    return Err(SourceError::UnsafePath(normalized_dir));
                }
            }
        }
        let tombstone = ForgetTombstone {
            source_sha256: expected_sha256.to_string(),
            source_generation: identity.generation_id(),
            byte_len: identity.byte_len,
            valid_bit_len: identity.valid_bit_len,
        };
        let tombstone_bytes = serde_json::to_vec_pretty(&tombstone)?;
        write_atomic_file(&tombstone_path, &tombstone_bytes)?;

        // CR-06 / CR2-02: legacy SHA-wide forget marks all matching chunk_pool logical memories forgotten.
        let matching_records = self.list_records_unlocked()?;
        for mr in matching_records.into_iter().filter(|r| r.source_sha256 == expected_sha256) {
            if mr.storage_backend.as_deref() == Some("chunk_pool") {
                if let (Some(ref scope_id), Some(ref memory_id)) = (&mr.scope_id, &mr.memory_id) {
                    let pool = crate::chunk_pool::ChunkPoolStore::open(&self.root);
                    let _ = pool.forget_logical_with_catalog_lock(scope_id, memory_id, "forget_source");
                }
            }
        }

        let mut removed_paths = Vec::new();
        let source_dir = self.root.join("sources").join(expected_sha256);
        if source_dir.exists() {
            fs::remove_dir_all(&source_dir)?;
            removed_paths.push(source_dir);
        }
        if normalized_dir.exists() {
            fs::remove_dir_all(&normalized_dir)?;
            removed_paths.push(normalized_dir);
        }
        removed_paths.extend(remove_exact_files(derived_paths)?);
        Ok(ForgetResult {
            source_sha256: expected_sha256.to_string(),
            source_generation: identity.generation_id(),
            tombstone_path,
            removed_paths,
            already_forgotten: false,
        })
    }

    fn tombstone_path(&self, source_sha256: &str) -> PathBuf {
        self.root
            .join("forgotten")
            .join(format!("{source_sha256}.json"))
    }

    pub(crate) fn is_forgotten(&self, source_sha256: &str) -> Result<bool, SourceError> {
        match fs::symlink_metadata(self.tombstone_path(source_sha256)) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(SourceError::Io(error)),
        }
    }
}

/// CR5-04: Result report from `SourceStore::recover_internal_tmp_files`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct InternalTmpReport {
    pub removed: usize,
    pub skipped_unsafe: usize,
    pub errors: Vec<String>,
}

fn parse_internal_tmp_pid(name: &str) -> Option<u32> {
    // Matches `source.rs::write_atomic_file`: `.<file_name>.tmp-<pid>-<seq>`
    if name.starts_with('.') {
        if let Some((prefix, rest)) = name.rsplit_once(".tmp-") {
            if !prefix.is_empty() {
                let mut parts = rest.split('-');
                let pid = parts.next()?.parse::<u32>().ok()?;
                let _seq = parts.next()?.parse::<u64>().ok()?;
                if parts.next().is_none() && pid > 0 {
                    return Some(pid);
                }
            }
        }
    }
    // Matches `chunk_pool.rs::write_atomic`: `.<file_name>.tmp.<pid>.<seq>`
    if let Some((prefix, rest)) = name.rsplit_once(".tmp.") {
        if !prefix.is_empty() {
            let mut parts = rest.split('.');
            let pid = parts.next()?.parse::<u32>().ok()?;
            let _seq = parts.next()?.parse::<u64>().ok()?;
            if parts.next().is_none() && pid > 0 {
                return Some(pid);
            }
        }
    }
    None
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
fn is_unix_pid_alive(pid: u32) -> bool {
    const ESRCH: i32 = 3;
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    let Ok(ipid) = i32::try_from(pid) else {
        return true; // fail safe
    };
    let rc = unsafe { kill(ipid, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(ESRCH)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
fn is_unix_pid_alive(_pid: u32) -> bool {
    true // fail safe on unsupported targets
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ForgetTombstone {
    source_sha256: String,
    source_generation: String,
    byte_len: u64,
    valid_bit_len: u64,
}

const CATALOG_IDX_MAGIC: &[u8; 8] = b"MLAIDX01";
const CATALOG_IDX_ENTRY_LEN: usize = 32 + 8 + 8;

type CatalogOffsetMap = std::collections::HashMap<[u8; 32], (u64, u64)>;

struct CachedCatalogIndex {
    catalog_len: u64,
    offsets: CatalogOffsetMap,
}

fn catalog_index_cache() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, CachedCatalogIndex>> {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<std::collections::HashMap<PathBuf, CachedCatalogIndex>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn decode_sha32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    let bytes = hex.as_bytes();
    for i in 0..32 {
        let hi = (bytes[2 * i] as char).to_digit(16)? as u8;
        let lo = (bytes[2 * i + 1] as char).to_digit(16)? as u8;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn scan_catalog_tail(
    catalog_path: &Path,
    start_offset: u64,
    offsets: &mut CatalogOffsetMap,
) -> Result<u64, SourceError> {
    use std::io::{BufRead, BufReader};
    let mut file = File::open(catalog_path)?;
    file.seek(SeekFrom::Start(start_offset))?;
    let mut reader = BufReader::new(file);
    let mut pos = start_offset;
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = reader.read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        let line_start = pos;
        pos += n as u64;
        let trimmed_len = line
            .iter()
            .rposition(|&b| b != b'\n' && b != b'\r')
            .map(|idx| idx + 1)
            .unwrap_or(0);
        if trimmed_len == 0 {
            continue;
        }
        let slice = &line[..trimmed_len];
        if slice.iter().all(|b| b.is_ascii_whitespace()) {
            continue;
        }
        let rec: SourceRecord = serde_json::from_slice(slice)?;
        if let Some(key) = decode_sha32(&rec.source_sha256) {
            offsets.entry(key).or_insert((line_start, trimmed_len as u64));
        }
    }
    Ok(pos)
}

fn lookup_catalog_offset(
    root: &Path,
    catalog_path: &Path,
    cur_len: u64,
    expected_sha256: &str,
) -> Result<Option<(u64, u64)>, SourceError> {
    let Some(key) = decode_sha32(expected_sha256) else {
        return Ok(None);
    };
    let cache_key = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    {
        let mut cache = catalog_index_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get_mut(&cache_key) {
            if entry.catalog_len == cur_len {
                return Ok(entry.offsets.get(&key).copied());
            }
            if cur_len > entry.catalog_len {
                let new_len = scan_catalog_tail(catalog_path, entry.catalog_len, &mut entry.offsets)?;
                entry.catalog_len = new_len;
                return Ok(entry.offsets.get(&key).copied());
            }
        }
    }
    // Try loading sidecar catalog/sources.idx on cold start if it matches cur_len.
    let idx_path = root.join("catalog/sources.idx");
    let mut offsets = if let Ok(idx_bytes) = fs::read(&idx_path) {
        if idx_bytes.len() >= 16
            && &idx_bytes[0..8] == CATALOG_IDX_MAGIC
            && u64::from_le_bytes(idx_bytes[8..16].try_into().unwrap()) == cur_len
            && (idx_bytes.len() - 16) % CATALOG_IDX_ENTRY_LEN == 0
        {
            let count = (idx_bytes.len() - 16) / CATALOG_IDX_ENTRY_LEN;
            let mut map = CatalogOffsetMap::with_capacity(count);
            for chunk in idx_bytes[16..].chunks_exact(CATALOG_IDX_ENTRY_LEN) {
                let mut k = [0u8; 32];
                k.copy_from_slice(&chunk[0..32]);
                let off = u64::from_le_bytes(chunk[32..40].try_into().unwrap());
                let len = u64::from_le_bytes(chunk[40..48].try_into().unwrap());
                map.entry(k).or_insert((off, len));
            }
            Some(map)
        } else {
            None
        }
    } else {
        None
    };

    if offsets.is_none() {
        let mut map = CatalogOffsetMap::new();
        let scanned_len = scan_catalog_tail(catalog_path, 0, &mut map)?;
        debug_assert_eq!(scanned_len, cur_len);
        // Best-effort persist sidecar index (derived cache only).
        let mut out = Vec::with_capacity(16 + map.len() * CATALOG_IDX_ENTRY_LEN);
        out.extend_from_slice(CATALOG_IDX_MAGIC);
        out.extend_from_slice(&scanned_len.to_le_bytes());
        for (k, (off, len)) in &map {
            out.extend_from_slice(k);
            out.extend_from_slice(&off.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
        }
        let _ = write_atomic_file(&idx_path, &out);
        offsets = Some(map);
    }

    let map = offsets.unwrap();
    let found = map.get(&key).copied();
    let mut cache = catalog_index_cache().lock().unwrap_or_else(|e| e.into_inner());
    cache.insert(
        cache_key,
        CachedCatalogIndex {
            catalog_len: cur_len,
            offsets: map,
        },
    );
    Ok(found)
}

fn update_catalog_index_after_append(
    root: &Path,
    _catalog_path: &Path,
    sha256: &str,
    offset: u64,
    line_len: u64,
    new_len: u64,
) {
    let Some(key) = decode_sha32(sha256) else {
        return;
    };
    let cache_key = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut cache = catalog_index_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = cache.get_mut(&cache_key) {
        if entry.catalog_len == offset {
            entry.offsets.entry(key).or_insert((offset, line_len));
            entry.catalog_len = new_len;
        }
    }
    drop(cache);

    // Best-effort incremental append to sidecar sources.idx if it matches previous offset.
    let idx_path = root.join("catalog/sources.idx");
    if let Ok(mut file) = OpenOptions::new().read(true).write(true).open(&idx_path) {
        let mut hdr = [0u8; 16];
        if file.read_exact(&mut hdr).is_ok()
            && &hdr[0..8] == CATALOG_IDX_MAGIC
            && u64::from_le_bytes(hdr[8..16].try_into().unwrap()) == offset
        {
            if file.seek(SeekFrom::End(0)).is_ok() {
                let mut rec = [0u8; CATALOG_IDX_ENTRY_LEN];
                rec[0..32].copy_from_slice(&key);
                rec[32..40].copy_from_slice(&offset.to_le_bytes());
                rec[40..48].copy_from_slice(&line_len.to_le_bytes());
                if file.write_all(&rec).is_ok() && file.seek(SeekFrom::Start(8)).is_ok() {
                    let _ = file.write_all(&new_len.to_le_bytes());
                }
            }
        }
    }
}

fn is_original_filename(name: &str) -> bool {
    name.starts_with("original.") && !name.contains(".tmp")
}

struct CatalogLock {
    #[cfg(unix)]
    file: File,
    #[cfg(not(unix))]
    lock_path: PathBuf,
}

impl CatalogLock {
    fn acquire(root: &Path, exclusive: bool) -> Result<Self, SourceError> {
        let catalog_dir = root.join("catalog");
        fs::create_dir_all(&catalog_dir)?;
        let lock_path = catalog_dir.join(".sources.lock");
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
            let rc = unsafe { flock(file.as_raw_fd(), op) };
            if rc != 0 {
                return Err(SourceError::Io(io::Error::last_os_error()));
            }
            return Ok(Self { file });
        }
        #[cfg(not(unix))]
        {
            let _ = exclusive;
            let guard_path = lock_path.with_extension("held");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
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
                            return Err(SourceError::Io(io::Error::new(
                                io::ErrorKind::TimedOut,
                                format!("timed out acquiring lock {}", guard_path.display()),
                            )));
                        }
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(e) => return Err(SourceError::Io(e)),
                }
            }
        }
    }
}

impl Drop for CatalogLock {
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

fn normalize_logical_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 || trimmed.chars().any(|c| c.is_control()) {
        return None;
    }
    let slash_norm = trimmed.replace('\\', "/");
    let parts: Vec<&str> = slash_norm
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != "." && *seg != "..")
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// FC-01: Returns `false` ONLY when `NotFound`; any other error (e.g. `EACCES`, `EIO`)
/// fails closed by returning `true` so forgotten memories cannot become readable again.
fn tombstone_exists_fail_closed(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(_) => true,
    }
}

fn is_safe_memory_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.contains("..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn write_atomic_file(path: &Path, bytes: &[u8]) -> Result<(), SourceError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static ATOMIC_SEQ: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| SourceError::UnsafePath(path.to_path_buf()))?;
    let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(".{file_name}.tmp-{}-{}", std::process::id(), seq));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        File::open(parent)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(SourceError::Io)
}

fn remove_exact_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, SourceError> {
    validate_exact_files(paths)?;
    let mut removed = Vec::new();
    for path in paths {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_file() || metadata.file_type().is_symlink() => {
                fs::remove_file(path)?;
                removed.push(path.clone());
            }
            Ok(_) => {
                return Err(SourceError::UnsafePath(path.clone()));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(SourceError::Io(error)),
        }
    }
    Ok(removed)
}

fn validate_exact_files(paths: &[PathBuf]) -> Result<(), SourceError> {
    for path in paths {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_file() || metadata.file_type().is_symlink() => {
            }
            Ok(_) => return Err(SourceError::UnsafePath(path.clone())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(SourceError::Io(error)),
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct SourceDocument {
    path: PathBuf,
    expected_sha256: String,
    byte_len: u64,
    record: Option<SourceRecord>,
    root: PathBuf,
    chunk_pool_ref: Option<(String, String)>,
}

impl SourceDocument {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn record(&self) -> Option<&SourceRecord> {
        self.record.as_ref()
    }

    pub fn byte_len(&self) -> u64 {
        self.byte_len
    }

    pub fn expected_sha256(&self) -> &str {
        &self.expected_sha256
    }

    pub fn identity(&self) -> Result<SourceIdentity, SourceError> {
        let actual = self.stream_sha256()?;
        self.build_identity(actual)
    }

    fn identity_with_catalog_lock(&self) -> Result<SourceIdentity, SourceError> {
        let actual = if let Some((ref scope_id, ref memory_id)) = self.chunk_pool_ref {
            let pool = crate::chunk_pool::ChunkPoolStore::open(&self.root);
            let bytes = pool
                .restore_full_with_catalog_lock(scope_id, memory_id)
                .map_err(|e| SourceError::Io(io::Error::new(io::ErrorKind::InvalidData, e.to_string())))?;
            sha256_hex(&bytes)
        } else {
            sha256_reader(File::open(&self.path)?)?
        };
        self.build_identity(actual)
    }

    fn build_identity(&self, actual: String) -> Result<SourceIdentity, SourceError> {
        if actual != self.expected_sha256 {
            return Err(SourceError::SourceHashMismatch {
                expected: self.expected_sha256.clone(),
                actual,
            });
        }
        Ok(SourceIdentity {
            sha256: self.expected_sha256.clone(),
            byte_len: self.byte_len,
            valid_bit_len: self.byte_len * 8,
            bit_order: BitOrder::Msb0,
            source_generation: self
                .record
                .as_ref()
                .and_then(|record| record.source_generation.clone()),
        })
    }

    pub fn stream_sha256(&self) -> Result<String, SourceError> {
        if let Some((ref scope_id, ref memory_id)) = self.chunk_pool_ref {
            let pool = crate::chunk_pool::ChunkPoolStore::open(&self.root);
            let bytes = pool
                .restore_full(scope_id, memory_id)
                .map_err(|e| SourceError::Io(io::Error::new(io::ErrorKind::InvalidData, e.to_string())))?;
            return Ok(sha256_hex(&bytes));
        }
        Ok(sha256_reader(File::open(&self.path)?)?)
    }

    pub fn read_byte_range(&self, range: ByteRange) -> Result<Vec<u8>, SourceError> {
        if range.end > self.byte_len {
            return Err(SourceError::RangeOutOfBounds {
                range,
                byte_len: self.byte_len,
            });
        }
        if let Some((ref scope_id, ref memory_id)) = self.chunk_pool_ref {
            let pool = crate::chunk_pool::ChunkPoolStore::open(&self.root);
            return pool
                .restore_range(scope_id, memory_id, range.start, range.end)
                .map_err(|e| SourceError::Io(io::Error::new(io::ErrorKind::InvalidData, e.to_string())));
        }
        // CR6-02 / CR7-03 / FC-01: Linearize legacy fail-closed tombstone verification and actual byte read
        // under shared `catalog/.sources.lock` (blocks concurrent exclusive forget/GC with zero re-hash).
        let _read_lock = CatalogLock::acquire(&self.root, false)?;
        if tombstone_exists_fail_closed(
            &self
                .root
                .join("forgotten")
                .join(format!("{}.json", self.expected_sha256)),
        ) {
            return Err(SourceError::SourceForgotten(self.expected_sha256.clone()));
        }
        if let Some(ref rec) = self.record {
            if let (Some(ref scope_id), Some(ref memory_id)) = (&rec.scope_id, &rec.memory_id) {
                if tombstone_exists_fail_closed(
                    &self
                        .root
                        .join("scopes")
                        .join(scope_id)
                        .join("tombstones")
                        .join(format!("{memory_id}.json")),
                ) {
                    return Err(SourceError::SourceForgotten(memory_id.clone()));
                }
            } else if let (None, Some(ref memory_id)) = (&rec.scope_id, &rec.memory_id) {
                if !is_safe_memory_id(memory_id)
                    || tombstone_exists_fail_closed(
                        &self
                            .root
                            .join("forgotten")
                            .join("memories")
                            .join(format!("{memory_id}.json")),
                    )
                {
                    return Err(SourceError::SourceForgotten(memory_id.clone()));
                }
            }
        }
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(range.start))?;
        let mut data = vec![0u8; range.len() as usize];
        file.read_exact(&mut data)?;
        Ok(data)
    }

    pub fn read_bit_range(&self, range: BitRange) -> Result<BitBuffer, SourceError> {
        let identity = self.identity()?;
        if range.end > identity.valid_bit_len {
            return Err(SourceError::Bit(BitError::OutOfBounds {
                position: range.end,
                bit_len: identity.valid_bit_len,
            }));
        }
        if range.start == range.end {
            return Ok(BitBuffer::empty(identity.bit_order));
        }
        let first_byte = range.start / 8;
        let last_byte_exclusive = range.end.div_ceil(8);
        let bytes = self.read_byte_range(ByteRange::new(first_byte, last_byte_exclusive)?)?;
        let buffer = BitBuffer::from_bytes(
            bytes,
            (last_byte_exclusive - first_byte) * 8,
            identity.bit_order,
        )?;
        Ok(buffer.slice(BitRange::new(
            range.start % 8,
            range.start % 8 + range.len(),
        )?)?)
    }

    pub fn source_map_path(&self) -> Option<PathBuf> {
        let normalized = self.root.join("normalized");
        // CR4-06: prefer exact full-SHA directory first (collision isolation).
        let full_candidate = normalized
            .join(format!("mla-rust-{}", self.expected_sha256))
            .join("source-map.json");
        if full_candidate.is_file() && source_map_matches_sha(&full_candidate, &self.expected_sha256) {
            return Some(full_candidate);
        }
        let prefix = &self.expected_sha256[..self.expected_sha256.len().min(12)];
        let mut candidates = fs::read_dir(normalized)
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().ends_with(prefix))
            })
            .map(|path| path.join("source-map.json"))
            .filter(|path| path.is_file() && source_map_matches_sha(path, &self.expected_sha256))
            .collect::<Vec<_>>();
        candidates.sort();
        candidates.into_iter().next()
    }
}

fn source_map_matches_sha(path: &Path, expected_sha256: &str) -> bool {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("source_sha256").and_then(|s| s.as_str()).map(String::from))
        .is_some_and(|actual| actual == expected_sha256)
}

/// CR4-06: Backward-compatible `normalized/mla-rust-<sha12>` selector that isolates
/// into `normalized/mla-rust-<full64>` if a 12-char prefix collision is detected.
pub(crate) fn normalized_dir_for_sha(root: &Path, sha256: &str) -> PathBuf {
    let base = root.join("normalized");
    let short_dir = base.join(format!("mla-rust-{}", &sha256[..sha256.len().min(12)]));
    let short_map = short_dir.join("source-map.json");
    if short_map.is_file() && !source_map_matches_sha(&short_map, sha256) {
        return base.join(format!("mla-rust-{sha256}"));
    }
    short_dir
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn streaming_sha_matches_buffer_hash() {
        let data = b"MemLib2AI";
        assert_eq!(sha256_reader(Cursor::new(data)).unwrap(), sha256_hex(data));
    }

    #[test]
    fn registration_is_idempotent_and_creates_source_map() {
        let root = std::env::temp_dir().join(format!(
            "memlib2ai-source-registration-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let input = root.join("fixture.md");
        fs::write(&input, b"# Fixture\n\n## Prompt:\n\nhello\n").unwrap();
        let store = SourceStore::open(root.join("MemoryLibrary"));
        let first = store.register_file(&input).unwrap();
        assert!(first.catalog_appended);
        assert!(!first.already_present);
        assert!(first.source_map_path.is_file());
        let second = store.register_file(&input).unwrap();
        assert!(!second.catalog_appended);
        assert!(second.already_present);
        assert_eq!(first.source_sha256, second.source_sha256);
        assert_eq!(store.list_records().unwrap().len(), 1);
        assert_eq!(store.source(&first.source_sha256).unwrap().byte_len(), 29);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn forgetting_is_tombstoned_and_blocks_recovery_in_disposable_store() {
        let root = std::env::temp_dir().join(format!(
            "memlib2ai-source-forgetting-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let input = root.join("fixture.md");
        fs::write(&input, b"# Forget fixture\n\n## Prompt:\n\nsecret\n").unwrap();
        let store_root = root.join("MemoryLibrary");
        let store = SourceStore::open(&store_root);
        let registration = store.register_file(&input).unwrap();
        let artifact = root.join("fixture.json");
        let sidecar = root.join("fixture.json.fmidx");
        fs::write(&artifact, b"artifact").unwrap();
        fs::write(&sidecar, b"sidecar").unwrap();

        let result = store
            .forget_source(
                &registration.source_sha256,
                &[artifact.clone(), sidecar.clone()],
            )
            .unwrap();
        assert!(!result.already_forgotten);
        assert!(result.tombstone_path.is_file());
        assert!(!registration.source_path.exists());
        assert!(!registration.source_map_path.exists());
        assert!(!artifact.exists());
        assert!(!sidecar.exists());
        assert!(matches!(
            store.source(&registration.source_sha256),
            Err(SourceError::SourceForgotten(_))
        ));
        assert!(matches!(
            store.register_file(&input),
            Err(SourceError::SourceForgotten(_))
        ));

        let repeated = store
            .forget_source(&registration.source_sha256, &[])
            .unwrap();
        assert!(repeated.already_forgotten);
        fs::remove_dir_all(root).unwrap();
    }
}
