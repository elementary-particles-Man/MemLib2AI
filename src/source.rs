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
        let mut records = self.list_records_unlocked()?;
        let catalog_appended = !records
            .iter()
            .any(|record| record.source_sha256 == source_sha256);
        let fallback_rel = input
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.starts_with("reg-") && !name.starts_with('.'));
        if catalog_appended {
            let catalog = self.root.join("catalog/sources.jsonl");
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
            };
            let mut file = OpenOptions::new().create(true).append(true).open(catalog)?;
            serde_json::to_writer(&mut file, &record)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            records.push(record);
        } else if let Some(ref alias_path) = normalized_logical {
            let primary_path = records
                .iter()
                .find(|record| record.source_sha256 == source_sha256)
                .and_then(|record| record.relative_path.as_deref());
            if primary_path != Some(alias_path.as_str()) {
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
        let saved = records
            .iter()
            .find(|record| record.source_sha256 == source_sha256);
        let source_generation = saved
            .and_then(|record| record.source_generation.clone())
            .unwrap_or_else(|| format!("original:{source_sha256}:{}", bytes.len() * 8));
        let size_bytes = saved
            .and_then(|record| record.size_bytes)
            .unwrap_or(bytes.len() as u64);
        let relative_path = saved.and_then(|record| record.relative_path.clone());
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
        let record = self
            .list_records_unlocked()?
            .into_iter()
            .find(|record| record.source_sha256 == expected_sha256);
        Ok(SourceDocument {
            path,
            expected_sha256: expected_sha256.to_string(),
            byte_len: metadata.len(),
            record,
            root: self.root.clone(),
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
        let identity = source.identity()?;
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

    fn is_forgotten(&self, source_sha256: &str) -> Result<bool, SourceError> {
        match fs::symlink_metadata(self.tombstone_path(source_sha256)) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(SourceError::Io(error)),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ForgetTombstone {
    source_sha256: String,
    source_generation: String,
    byte_len: u64,
    valid_bit_len: u64,
}

fn is_original_filename(name: &str) -> bool {
    name.starts_with("original.") && !name.contains(".tmp")
}

struct CatalogLock {
    #[cfg(unix)]
    file: File,
}

impl CatalogLock {
    fn acquire(root: &Path, exclusive: bool) -> Result<Self, SourceError> {
        let catalog_dir = root.join("catalog");
        fs::create_dir_all(&catalog_dir)?;
        let lock_path = catalog_dir.join(".sources.lock");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(lock_path)?;
        #[cfg(unix)]
        {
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
            let _ = (file, exclusive);
            Ok(Self {})
        }
    }
}

#[cfg(unix)]
impl Drop for CatalogLock {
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

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn write_atomic_file(path: &Path, bytes: &[u8]) -> Result<(), SourceError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| SourceError::UnsafePath(path.to_path_buf()))?;
    let temporary = parent.join(format!(".{file_name}.tmp-{}", std::process::id()));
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
        Ok(sha256_reader(File::open(&self.path)?)?)
    }

    pub fn read_byte_range(&self, range: ByteRange) -> Result<Vec<u8>, SourceError> {
        if range.end > self.byte_len {
            return Err(SourceError::RangeOutOfBounds {
                range,
                byte_len: self.byte_len,
            });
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
        let prefix = &self.expected_sha256[..self.expected_sha256.len().min(12)];
        let normalized = self.root.join("normalized");
        let mut candidates = fs::read_dir(normalized)
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().ends_with(prefix))
            })
            .map(|path| path.join("source-map.json"))
            .filter(|path| path.is_file())
            .collect::<Vec<_>>();
        candidates.sort();
        candidates.into_iter().next()
    }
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
