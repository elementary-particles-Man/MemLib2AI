use crate::bits::{BitBuffer, BitError, BitOrder, BitRange};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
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
}

impl SourceIdentity {
    pub fn generation_id(&self) -> String {
        format!("original:{}:{}", self.sha256, self.valid_bit_len)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SourceRecord {
    #[serde(default)]
    pub source_id: Option<String>,
    pub source_sha256: String,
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

#[derive(Debug)]
pub enum SourceError {
    Io(io::Error),
    Json(serde_json::Error),
    SourceNotFound(String),
    SourceHashMismatch { expected: String, actual: String },
    InvalidByteRange { start: u64, end: u64 },
    RangeOutOfBounds { range: ByteRange, byte_len: u64 },
    Bit(BitError),
    UnsafePath(PathBuf),
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::Json(error) => write!(f, "JSON error: {error}"),
            Self::SourceNotFound(hash) => write!(f, "source not found: {hash}"),
            Self::SourceHashMismatch { expected, actual } => {
                write!(
                    f,
                    "source SHA-256 mismatch: expected {expected}, got {actual}"
                )
            }
            Self::InvalidByteRange { start, end } => write!(f, "invalid byte range {start}..{end}"),
            Self::RangeOutOfBounds { range, byte_len } => {
                write!(f, "byte range {:?} exceeds source length {byte_len}", range)
            }
            Self::Bit(error) => write!(f, "bit error: {error}"),
            Self::UnsafePath(path) => {
                write!(f, "source path escapes store root: {}", path.display())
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

    pub fn source(&self, expected_sha256: &str) -> Result<SourceDocument, SourceError> {
        let source_dir = self.root.join("sources").join(expected_sha256);
        let mut candidates = fs::read_dir(&source_dir)
            .map_err(|_| SourceError::SourceNotFound(expected_sha256.to_string()))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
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
            .list_records()?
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
        let data = b"PageIndex2GPT";
        assert_eq!(sha256_reader(Cursor::new(data)).unwrap(), sha256_hex(data));
    }
}
