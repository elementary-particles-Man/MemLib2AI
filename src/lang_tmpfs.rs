//! COSM-Lang dedicated volatile tmpfs domain (MLA-LANG-TMPFS-001 Rev.1).
//!
//! Completely separate from MLA confirmed memory (SourceStore / Chunk Pool).
//! Byte-oriented, deterministic, no recovery / backup / persistence /
//! compression / interpretation. Capacity default 64 MiB, configurable.
//! On capacity excess or access failure, explicit errors are returned.
//! Data loss is reported to the caller as Lost; re-delivery is the
//! communication subject's responsibility.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

pub const DEFAULT_CAPACITY_BYTES: u64 = 64 * 1024 * 1024; // 64 MiB
pub const DEFAULT_MOUNT_PATH: &str = "/run/mla-lang-tmpfs";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LangTmpfsError {
    NotFound,
    CapacityExceeded,
    AccessDenied,
    Lost,
    AlreadyExists,
    InvalidInput,
}

impl LangTmpfsError {
    pub fn message(&self) -> &'static str {
        match self {
            LangTmpfsError::NotFound => "lang tmpfs: data not found",
            LangTmpfsError::CapacityExceeded => "lang tmpfs: capacity exceeded",
            LangTmpfsError::AccessDenied => "lang tmpfs: access denied",
            LangTmpfsError::Lost => "lang tmpfs: data lost",
            LangTmpfsError::AlreadyExists => "lang tmpfs: id already exists",
            LangTmpfsError::InvalidInput => "lang tmpfs: invalid input",
        }
    }
}

impl std::fmt::Display for LangTmpfsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message())
    }
}
impl std::error::Error for LangTmpfsError {}

pub struct LangTmpfs {
    root: PathBuf,
    capacity: u64,
    owner: String,
    used: u64,
    allocations: HashMap<String, u64>, // id -> size
    lock: Mutex<()>,
}

impl LangTmpfs {
    /// Create a volatile domain. If mount_path is a real tmpfs mount, use it;
    /// otherwise fall back to a directory under the given root.
    pub fn new(root: PathBuf, capacity: u64, owner: &str) -> Result<Self, LangTmpfsError> {
        if capacity == 0 {
            return Err(LangTmpfsError::InvalidInput);
        }
        fs::create_dir_all(&root).map_err(|_| LangTmpfsError::Lost)?;
        Ok(Self {
            root,
            capacity,
            owner: owner.to_string(),
            used: 0,
            allocations: HashMap::new(),
            lock: Mutex::new(()),
        })
    }

    fn guard(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn check_owner(&self, owner: &str) -> Result<(), LangTmpfsError> {
        if owner != self.owner {
            Err(LangTmpfsError::AccessDenied)
        } else {
            Ok(())
        }
    }

    pub fn allocate(&mut self, id: &str, size: u64, owner: &str) -> Result<(), LangTmpfsError> {
        self.check_owner(owner)?;
        if id.is_empty() || size == 0 {
            return Err(LangTmpfsError::InvalidInput);
        }
        if self.allocations.contains_key(id) {
            return Err(LangTmpfsError::AlreadyExists);
        }
        if self.used + size > self.capacity {
            return Err(LangTmpfsError::CapacityExceeded);
        }
        fs::File::create(self.root.join(id)).map_err(|_| LangTmpfsError::Lost)?;
        self.allocations.insert(id.to_string(), size);
        self.used += size;
        Ok(())
    }

    pub fn write(&mut self, id: &str, offset: u64, data: &[u8], owner: &str) -> Result<(), LangTmpfsError> {
        self.check_owner(owner)?;
        let size = *self.allocations.get(id).ok_or(LangTmpfsError::NotFound)?;
        if offset + data.len() as u64 > size {
            return Err(LangTmpfsError::InvalidInput);
        }
        let mut f = fs::OpenOptions::new().write(true).open(self.root.join(id))
            .map_err(|_| LangTmpfsError::Lost)?;
        use std::io::{Seek, SeekFrom, Write};
        f.seek(SeekFrom::Start(offset)).map_err(|_| LangTmpfsError::Lost)?;
        f.write_all(data).map_err(|_| LangTmpfsError::Lost)?;
        Ok(())
    }

    pub fn read(&self, id: &str, offset: u64, len: u64, owner: &str) -> Result<Vec<u8>, LangTmpfsError> {
        let _g = self.guard();
        self.check_owner(owner)?;
        let size = *self.allocations.get(id).ok_or(LangTmpfsError::NotFound)?;
        if offset + len > size {
            return Err(LangTmpfsError::InvalidInput);
        }
        let mut f = fs::File::open(self.root.join(id)).map_err(|_| LangTmpfsError::Lost)?;
        use std::io::{Read, Seek, SeekFrom};
        f.seek(SeekFrom::Start(offset)).map_err(|_| LangTmpfsError::Lost)?;
        let mut buf = vec![0u8; len as usize];
        f.read_exact(&mut buf).map_err(|_| LangTmpfsError::Lost)?;
        Ok(buf)
    }

    pub fn free(&mut self, id: &str, owner: &str) -> Result<(), LangTmpfsError> {
        self.check_owner(owner)?;
        let size = self.allocations.remove(id).ok_or(LangTmpfsError::NotFound)?;
        let _ = fs::remove_file(self.root.join(id));
        self.used = self.used.checked_sub(size).unwrap_or(0);
        Ok(())
    }

    pub fn used(&self) -> u64 { self.used }
    pub fn capacity(&self) -> u64 { self.capacity }
    pub fn status(&self) -> (u64, u64) { (self.used, self.capacity) }
}
