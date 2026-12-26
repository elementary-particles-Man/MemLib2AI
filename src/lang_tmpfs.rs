//! COSM-Lang dedicated volatile tmpfs domain (MLA-LANG-TMPFS-001 Rev.1).
//!
//! Completely separate from MLA confirmed memory (SourceStore / Chunk Pool).
//! Byte-oriented, deterministic (`BTreeMap`), thread-safe (`Mutex`), no
//! recovery / backup / persistence / compression / interpretation.
//! Capacity default 64 MiB, configurable. On capacity excess or access
//! failure, explicit errors are returned. Data loss is reported to the
//! caller as `Lost`; re-delivery is the communication subject's responsibility.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const DEFAULT_CAPACITY_BYTES: u64 = 64 * 1024 * 1024;
pub const DEFAULT_MOUNT_PATH: &str = "/run/mla-lang-tmpfs";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LangTmpfsError {
    NotFound,
    CapacityExceeded,
    AccessDenied,
    Lost,
    AlreadyExists,
    InvalidInput,
    NotTmpfs,
    IoError(String),
}

impl LangTmpfsError {
    pub fn message(&self) -> &str {
        match self {
            LangTmpfsError::NotFound => "not found",
            LangTmpfsError::CapacityExceeded => "capacity exceeded",
            LangTmpfsError::AccessDenied => "access denied",
            LangTmpfsError::Lost => "lost",
            LangTmpfsError::AlreadyExists => "already exists",
            LangTmpfsError::InvalidInput => "invalid input",
            LangTmpfsError::NotTmpfs => "not tmpfs",
            LangTmpfsError::IoError(_) => "io error",
        }
    }
}

impl fmt::Display for LangTmpfsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LangTmpfsError::IoError(msg) => write!(f, "io error: {}", msg),
            _ => write!(f, "{}", self.message()),
        }
    }
}

impl std::error::Error for LangTmpfsError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LangTmpfsConfig {
    pub mount_path: PathBuf,
    pub capacity_bytes: u64,
    pub owner: String,
    pub require_tmpfs: bool,
}

impl LangTmpfsConfig {
    pub fn new(mount_path: PathBuf, capacity_bytes: u64, owner: impl Into<String>) -> Self {
        Self {
            mount_path,
            capacity_bytes,
            owner: owner.into(),
            require_tmpfs: false,
        }
    }

    pub fn with_require_tmpfs(mut self, require: bool) -> Self {
        self.require_tmpfs = require;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LangTmpfsStatus {
    pub mount_path: PathBuf,
    pub capacity_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub allocation_count: usize,
    pub is_tmpfs: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AllocationMeta {
    size: u64,
    owner: String,
}

#[derive(Debug)]
struct LangTmpfsState {
    used: u64,
    allocations: BTreeMap<String, AllocationMeta>,
}

impl LangTmpfsState {
    fn new() -> Self {
        Self {
            used: 0,
            allocations: BTreeMap::new(),
        }
    }
}

fn unescape_mount_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let mut digits = String::new();
            for _ in 0..3 {
                if let Some(&n) = chars.peek() {
                    if n.is_ascii_digit() {
                        digits.push(chars.next().unwrap());
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
            if digits.len() == 3 {
                if let Ok(code) = u8::from_str_radix(&digits, 8) {
                    out.push(code as char);
                    continue;
                }
            }
            out.push('\\');
        } else {
            out.push(c);
        }
    }
    out
}

pub fn is_path_on_tmpfs(path: &Path) -> bool {
    let Ok(content) = fs::read_to_string("/proc/mounts") else {
        return false;
    };
    let normalized: PathBuf = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let normalized_str = normalized.to_string_lossy().into_owned();
    let mut best_len: usize = 0;
    let mut best_is_tmpfs = false;
    let mut found = false;
    for line in content.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }
        let mountpoint = unescape_mount_path(parts[1]);
        let fstype = parts[2];
        let matches = if mountpoint == "/" {
            normalized_str.starts_with('/')
        } else if normalized_str == mountpoint {
            true
        } else {
            normalized_str.starts_with(&format!("{}/", mountpoint))
        };
        if matches && mountpoint.len() > best_len {
            best_len = mountpoint.len();
            best_is_tmpfs = fstype == "tmpfs";
            found = true;
        }
    }
    if found {
        best_is_tmpfs
    } else {
        false
    }
}

pub struct LangTmpfs {
    root: PathBuf,
    capacity: u64,
    owner: String,
    is_tmpfs: bool,
    state: Mutex<LangTmpfsState>,
}

impl LangTmpfs {
    pub fn with_config(config: LangTmpfsConfig) -> Result<Self, LangTmpfsError> {
        if config.capacity_bytes == 0
            || config.owner.is_empty()
            || config.mount_path.as_os_str().is_empty()
        {
            return Err(LangTmpfsError::InvalidInput);
        }
        if let Err(e) = fs::create_dir_all(&config.mount_path) {
            return Err(LangTmpfsError::IoError(e.to_string()));
        }
        let is_tmpfs = is_path_on_tmpfs(&config.mount_path);
        if config.require_tmpfs && !is_tmpfs {
            return Err(LangTmpfsError::NotTmpfs);
        }
        Ok(Self {
            root: config.mount_path,
            capacity: config.capacity_bytes,
            owner: config.owner,
            is_tmpfs,
            state: Mutex::new(LangTmpfsState::new()),
        })
    }

    pub fn new(root: PathBuf, capacity: u64, owner: &str) -> Result<Self, LangTmpfsError> {
        Self::with_config(LangTmpfsConfig::new(root, capacity, owner.to_string()))
    }

    fn validate_id(id: &str) -> Result<(), LangTmpfsError> {
        if id.is_empty()
            || id == "."
            || id == ".."
            || id.len() > 128
            || id.contains('/')
            || id.contains('\\')
            || id.contains('\0')
        {
            return Err(LangTmpfsError::InvalidInput);
        }
        Ok(())
    }

    fn check_owner(&self, owner: &str) -> Result<(), LangTmpfsError> {
        if owner.is_empty() || owner != self.owner {
            return Err(LangTmpfsError::AccessDenied);
        }
        Ok(())
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, LangTmpfsState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl LangTmpfs {
    pub fn allocate(&self, id: &str, size: u64, owner: &str) -> Result<(), LangTmpfsError> {
        self.check_owner(owner)?;
        Self::validate_id(id)?;
        if size == 0 {
            return Err(LangTmpfsError::InvalidInput);
        }
        let mut guard = self.lock_state();
        if guard.allocations.contains_key(id) {
            return Err(LangTmpfsError::AlreadyExists);
        }
        let new_used = guard
            .used
            .checked_add(size)
            .ok_or(LangTmpfsError::CapacityExceeded)?;
        if new_used > self.capacity {
            return Err(LangTmpfsError::CapacityExceeded);
        }
        let path = self.root.join(id);
        let file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let _ = fs::remove_file(&path);
                match OpenOptions::new().write(true).create_new(true).open(&path) {
                    Ok(f) => f,
                    Err(e2) => {
                        return Err(if e2.raw_os_error() == Some(28) {
                            LangTmpfsError::CapacityExceeded
                        } else {
                            LangTmpfsError::Lost
                        });
                    }
                }
            }
            Err(e) => {
                return Err(if e.raw_os_error() == Some(28) {
                    LangTmpfsError::CapacityExceeded
                } else {
                    LangTmpfsError::Lost
                });
            }
        };
        if let Err(e) = file.set_len(size) {
            let _ = fs::remove_file(&path);
            return Err(if e.raw_os_error() == Some(28) {
                LangTmpfsError::CapacityExceeded
            } else {
                LangTmpfsError::Lost
            });
        }
        guard.allocations.insert(
            id.to_string(),
            AllocationMeta {
                size,
                owner: owner.to_string(),
            },
        );
        guard.used = new_used;
        Ok(())
    }

    pub fn write(&self, id: &str, offset: u64, data: &[u8], owner: &str) -> Result<(), LangTmpfsError> {
        self.check_owner(owner)?;
        Self::validate_id(id)?;
        let guard = self.lock_state();
        let meta = guard.allocations.get(id).ok_or(LangTmpfsError::NotFound)?;
        if meta.owner != owner {
            return Err(LangTmpfsError::AccessDenied);
        }
        let end = offset
            .checked_add(data.len() as u64)
            .ok_or(LangTmpfsError::InvalidInput)?;
        if end > meta.size {
            return Err(LangTmpfsError::InvalidInput);
        }
        let path = self.root.join(id);
        let mut file = OpenOptions::new()
            .write(true)
            .open(&path)
            .map_err(|_| LangTmpfsError::Lost)?;
        if file.metadata().map_err(|_| LangTmpfsError::Lost)?.len() < meta.size {
            return Err(LangTmpfsError::Lost);
        }
        file.seek(SeekFrom::Start(offset))
            .map_err(|_| LangTmpfsError::Lost)?;
        file.write_all(data).map_err(|_| LangTmpfsError::Lost)?;
        Ok(())
    }

    pub fn read(&self, id: &str, offset: u64, len: u64, owner: &str) -> Result<Vec<u8>, LangTmpfsError> {
        self.check_owner(owner)?;
        Self::validate_id(id)?;
        let guard = self.lock_state();
        let meta = guard.allocations.get(id).ok_or(LangTmpfsError::NotFound)?;
        if meta.owner != owner {
            return Err(LangTmpfsError::AccessDenied);
        }
        let end = offset.checked_add(len).ok_or(LangTmpfsError::InvalidInput)?;
        if end > meta.size {
            return Err(LangTmpfsError::InvalidInput);
        }
        let path = self.root.join(id);
        let mut file = File::open(&path).map_err(|_| LangTmpfsError::Lost)?;
        if file.metadata().map_err(|_| LangTmpfsError::Lost)?.len() < meta.size {
            return Err(LangTmpfsError::Lost);
        }
        if len == 0 {
            return Ok(Vec::new());
        }
        let len_usize = usize::try_from(len).map_err(|_| LangTmpfsError::InvalidInput)?;
        let mut buf = vec![0u8; len_usize];
        file.seek(SeekFrom::Start(offset))
            .map_err(|_| LangTmpfsError::Lost)?;
        file.read_exact(&mut buf).map_err(|_| LangTmpfsError::Lost)?;
        Ok(buf)
    }

    pub fn free(&self, id: &str, owner: &str) -> Result<(), LangTmpfsError> {
        self.check_owner(owner)?;
        Self::validate_id(id)?;
        let mut guard = self.lock_state();
        let meta = guard.allocations.get(id).ok_or(LangTmpfsError::NotFound)?;
        if meta.owner != owner {
            return Err(LangTmpfsError::AccessDenied);
        }
        let meta = guard.allocations.remove(id).unwrap();
        guard.used = guard.used.saturating_sub(meta.size);
        let _ = fs::remove_file(self.root.join(id));
        Ok(())
    }

    pub fn list_ids(&self, owner: &str) -> Result<Vec<String>, LangTmpfsError> {
        self.check_owner(owner)?;
        let guard = self.lock_state();
        Ok(guard
            .allocations
            .iter()
            .filter(|(_, meta)| meta.owner == owner)
            .map(|(id, _)| id.clone())
            .collect())
    }

    pub fn used(&self) -> u64 {
        self.lock_state().used
    }

    pub fn capacity(&self) -> u64 {
        self.capacity
    }

    pub fn available(&self) -> u64 {
        self.capacity.saturating_sub(self.used())
    }

    pub fn is_tmpfs(&self) -> bool {
        self.is_tmpfs
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn status(&self) -> (u64, u64) {
        (self.used(), self.capacity)
    }

    pub fn detailed_status(&self) -> LangTmpfsStatus {
        let guard = self.lock_state();
        LangTmpfsStatus {
            mount_path: self.root.clone(),
            capacity_bytes: self.capacity,
            used_bytes: guard.used,
            available_bytes: self.capacity.saturating_sub(guard.used),
            allocation_count: guard.allocations.len(),
            is_tmpfs: self.is_tmpfs,
        }
    }
}

pub trait LangTmpfsContract: Send + Sync {
    fn allocate(&self, id: &str, size: u64, owner: &str) -> Result<(), LangTmpfsError>;
    fn write(&self, id: &str, offset: u64, data: &[u8], owner: &str) -> Result<(), LangTmpfsError>;
    fn read(&self, id: &str, offset: u64, len: u64, owner: &str) -> Result<Vec<u8>, LangTmpfsError>;
    fn free(&self, id: &str, owner: &str) -> Result<(), LangTmpfsError>;
    fn list_ids(&self, owner: &str) -> Result<Vec<String>, LangTmpfsError>;
    fn used(&self) -> u64;
    fn capacity(&self) -> u64;
    fn available(&self) -> u64;
    fn is_tmpfs(&self) -> bool;
    fn root(&self) -> &Path;
    fn status(&self) -> (u64, u64);
    fn detailed_status(&self) -> LangTmpfsStatus;
}

impl LangTmpfsContract for LangTmpfs {
    fn allocate(&self, id: &str, size: u64, owner: &str) -> Result<(), LangTmpfsError> {
        LangTmpfs::allocate(self, id, size, owner)
    }

    fn write(&self, id: &str, offset: u64, data: &[u8], owner: &str) -> Result<(), LangTmpfsError> {
        LangTmpfs::write(self, id, offset, data, owner)
    }

    fn read(&self, id: &str, offset: u64, len: u64, owner: &str) -> Result<Vec<u8>, LangTmpfsError> {
        LangTmpfs::read(self, id, offset, len, owner)
    }

    fn free(&self, id: &str, owner: &str) -> Result<(), LangTmpfsError> {
        LangTmpfs::free(self, id, owner)
    }

    fn list_ids(&self, owner: &str) -> Result<Vec<String>, LangTmpfsError> {
        LangTmpfs::list_ids(self, owner)
    }

    fn used(&self) -> u64 {
        LangTmpfs::used(self)
    }

    fn capacity(&self) -> u64 {
        LangTmpfs::capacity(self)
    }

    fn available(&self) -> u64 {
        LangTmpfs::available(self)
    }

    fn is_tmpfs(&self) -> bool {
        LangTmpfs::is_tmpfs(self)
    }

    fn root(&self) -> &Path {
        LangTmpfs::root(self)
    }

    fn status(&self) -> (u64, u64) {
        LangTmpfs::status(self)
    }

    fn detailed_status(&self) -> LangTmpfsStatus {
        LangTmpfs::detailed_status(self)
    }
}
