use crate::bits::{BitBuffer, BitError, BitOrder, BitRange};
use crate::parser::{parse_source, MessageAnchor, ParsedSource};
use crate::source::{
    sha256_hex, ByteRange, SourceDocument, SourceError, SourceIdentity, SourceStore,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Resolution {
    R0,
    R1,
    R2,
    R3,
    #[serde(rename = "RAW")]
    Raw,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    Ok,
    NoMatch,
    NotHeld,
    Unparsed,
    Corrupt,
    InvalidRange,
    BudgetExceeded,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Anchor {
    pub byte_start: u64,
    pub byte_end: u64,
    pub bit_start: u64,
    pub bit_end: u64,
}

impl Anchor {
    fn from_message(message: &MessageAnchor) -> Self {
        Self {
            byte_start: message.byte_start,
            byte_end: message.byte_end,
            bit_start: message.byte_start * 8,
            bit_end: message.byte_end * 8,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct NodeRef {
    pub node_id: String,
    pub parent_id: String,
    pub ordinal: u32,
    pub role: String,
    pub title: String,
    pub anchor: Anchor,
    pub source_sha256: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Integrity {
    pub source_sha256: String,
    pub source_generation: String,
    pub payload_sha256: Option<String>,
    pub source_map_verified: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ReadRequest {
    pub resolution: Resolution,
    pub node_id: Option<String>,
    pub ordinal: Option<u32>,
    pub byte_range: Option<ByteRange>,
    pub bit_range: Option<BitRange>,
    pub budget_bytes: Option<u64>,
    pub cursor: Option<u64>,
}

impl ReadRequest {
    pub fn new(resolution: Resolution) -> Self {
        Self {
            resolution,
            node_id: None,
            ordinal: None,
            byte_range: None,
            bit_range: None,
            budget_bytes: None,
            cursor: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ReadResponse {
    pub status: Status,
    pub source_sha256: String,
    pub source_generation: String,
    pub representation_generation: Option<String>,
    pub resolution: Resolution,
    pub selected_node: Option<NodeRef>,
    pub byte_range: Option<ByteRange>,
    pub bit_range: Option<BitRange>,
    pub valid_bit_len: u64,
    pub payload_hex: Option<String>,
    pub payload_utf8: Option<String>,
    pub next_cursor: Option<u64>,
    pub missing: Vec<String>,
    pub integrity: Integrity,
    pub message: Option<String>,
}

#[derive(Debug)]
pub enum ResolutionError {
    Source(SourceError),
    Io(std::io::Error),
    Parser(String),
    Json(serde_json::Error),
    Invalid(String),
}

impl fmt::Display for ResolutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(error) => write!(f, "source error: {error}"),
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::Parser(error) => write!(f, "parser error: {error}"),
            Self::Json(error) => write!(f, "source map JSON error: {error}"),
            Self::Invalid(error) => write!(f, "invalid resolution request: {error}"),
        }
    }
}

impl std::error::Error for ResolutionError {}

impl From<SourceError> for ResolutionError {
    fn from(value: SourceError) -> Self {
        Self::Source(value)
    }
}

impl From<BitError> for ResolutionError {
    fn from(value: BitError) -> Self {
        Self::Source(SourceError::Bit(value))
    }
}

impl From<std::io::Error> for ResolutionError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for ResolutionError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

#[derive(Clone, Debug)]
pub struct MemoryStore {
    source_store: SourceStore,
}

impl MemoryStore {
    pub fn open(root: impl Into<PathBuf>) -> Self {
        Self {
            source_store: SourceStore::open(root),
        }
    }

    pub fn source(&self, source_sha256: &str) -> Result<SourceDocument, ResolutionError> {
        Ok(self.source_store.source(source_sha256)?)
    }

    pub fn source_identity(&self, source_sha256: &str) -> Result<SourceIdentity, ResolutionError> {
        Ok(self.source(source_sha256)?.identity()?)
    }

    pub fn parsed_source_for_document(
        &self,
        source: &SourceDocument,
    ) -> Result<(ParsedSource, bool), ResolutionError> {
        let source_sha256 = source.expected_sha256();
        let data = source.read_byte_range(ByteRange::new(0, source.byte_len())?)?;
        let parsed = if let Some(path) = source.source_map_path() {
            let bytes = fs::read(path)?;
            let map: ParsedSource = serde_json::from_slice(&bytes)?;
            validate_map_shape(&map, source_sha256, data.len() as u64)?;
            (map, true)
        } else {
            (
                parse_source(&data).map_err(|error| ResolutionError::Parser(error.to_string()))?,
                false,
            )
        };
        Ok(parsed)
    }

    pub fn parsed_source(
        &self,
        source_sha256: &str,
    ) -> Result<(ParsedSource, bool), ResolutionError> {
        let source = self.source(source_sha256)?;
        self.parsed_source_for_document(&source)
    }

    pub fn verify_parser_against_source_map(
        &self,
        source_sha256: &str,
    ) -> Result<ParserVerification, ResolutionError> {
        let source = self.source(source_sha256)?;
        let data = source.read_byte_range(ByteRange::new(0, source.byte_len())?)?;
        let reparsed =
            parse_source(&data).map_err(|error| ResolutionError::Parser(error.to_string()))?;
        let Some(path) = source.source_map_path() else {
            return Ok(ParserVerification {
                source_map_present: false,
                verified: false,
                existing_messages: 0,
                parsed_messages: reparsed.messages.len(),
                mismatches: vec!["source_map_missing".to_string()],
            });
        };
        let existing: ParsedSource = serde_json::from_slice(&fs::read(path)?)?;
        let mut mismatches = Vec::new();
        if existing.source_sha256 != reparsed.source_sha256 {
            mismatches.push("source_sha256".to_string());
        }
        if existing.source_size != reparsed.source_size {
            mismatches.push("source_size".to_string());
        }
        if existing.messages.len() != reparsed.messages.len() {
            mismatches.push("message_count".to_string());
        }
        for (index, (old, new)) in existing
            .messages
            .iter()
            .zip(reparsed.messages.iter())
            .enumerate()
        {
            for (name, same) in [
                ("node_id", old.node_id == new.node_id),
                ("role", old.role == new.role),
                ("raw_marker", old.raw_marker == new.raw_marker),
                ("timestamp_raw", old.timestamp_raw == new.timestamp_raw),
                ("model_raw", old.model_raw == new.model_raw),
                ("byte_start", old.byte_start == new.byte_start),
                ("byte_end", old.byte_end == new.byte_end),
                (
                    "body_byte_start",
                    old.body_byte_start == new.body_byte_start,
                ),
                ("body_byte_end", old.body_byte_end == new.body_byte_end),
            ] {
                if !same {
                    mismatches.push(format!("message[{index}].{name}"));
                }
            }
        }
        Ok(ParserVerification {
            source_map_present: true,
            verified: mismatches.is_empty(),
            existing_messages: existing.messages.len(),
            parsed_messages: reparsed.messages.len(),
            mismatches,
        })
    }

    /// CR3-02: Lists child nodes for an already-authorized `SourceDocument` without
    /// re-resolving by bare SHA-256.
    pub fn children_for_document(
        &self,
        source: &SourceDocument,
        parent_id: Option<&str>,
    ) -> Result<Vec<NodeRef>, ResolutionError> {
        let source_sha256 = source.expected_sha256();
        let (parsed, _) = self.parsed_source_for_document(source)?;
        let root_id = root_id(source_sha256);
        if parent_id.is_some_and(|parent| parent != root_id) {
            return Ok(Vec::new());
        }
        Ok(parsed
            .messages
            .iter()
            .map(|message| node_from_message(message, &root_id))
            .collect())
    }

    pub fn children(
        &self,
        source_sha256: &str,
        parent_id: Option<&str>,
    ) -> Result<Vec<NodeRef>, ResolutionError> {
        let source = self.source(source_sha256)?;
        self.children_for_document(&source, parent_id)
    }

    /// CR3-02: Reads R0..=RAW for an already-authorized `SourceDocument` without
    /// re-resolving by bare SHA-256.
    pub fn read_document(
        &self,
        source: &SourceDocument,
        request: ReadRequest,
    ) -> Result<ReadResponse, ResolutionError> {
        let source_sha256 = source.expected_sha256().to_string();
        let identity = source.identity()?;
        let (parsed, map_verified) = self.parsed_source_for_document(source)?;
        let source_generation = identity.generation_id();
        let empty_integrity = |payload: Option<&[u8]>| Integrity {
            source_sha256: source_sha256.clone(),
            source_generation: source_generation.clone(),
            payload_sha256: payload.map(sha256_hex),
            source_map_verified: map_verified,
        };
        let root_id = root_id(&source_sha256);
        if request.resolution == Resolution::R0 {
            return Ok(ReadResponse {
                status: Status::Ok,
                source_sha256: source_sha256.clone(),
                source_generation: source_generation.clone(),
                representation_generation: None,
                resolution: request.resolution,
                selected_node: None,
                byte_range: None,
                bit_range: None,
                valid_bit_len: identity.valid_bit_len,
                payload_hex: None,
                payload_utf8: None,
                next_cursor: None,
                missing: Vec::new(),
                integrity: empty_integrity(None),
                message: Some(format!(
                    "source root {root_id}; original bytes are available"
                )),
            });
        }

        if request.resolution == Resolution::R1 {
            let nodes = self.children_for_document(source, request.node_id.as_deref())?;
            if request.node_id.is_some() && nodes.is_empty() {
                return Ok(no_match(
                    &source_sha256,
                    source_generation,
                    request.resolution,
                    identity.valid_bit_len,
                    map_verified,
                ));
            }
            let selected = request.node_id.as_deref().or_else(|| {
                request.ordinal.and_then(|ordinal| {
                    parsed
                        .messages
                        .iter()
                        .find(|message| message.ordinal == ordinal)
                        .map(|message| message.node_id.as_str())
                })
            });
            let payload = serde_json::to_vec(&nodes)?;
            return Ok(ReadResponse {
                status: if parsed.messages.is_empty() {
                    Status::Unparsed
                } else {
                    Status::Ok
                },
                source_sha256: source_sha256.clone(),
                source_generation: source_generation.clone(),
                representation_generation: None,
                resolution: request.resolution,
                selected_node: selected.and_then(|id| {
                    parsed
                        .messages
                        .iter()
                        .find(|message| message.node_id == id)
                        .map(|message| node_from_message(message, &root_id))
                }),
                byte_range: None,
                bit_range: None,
                valid_bit_len: identity.valid_bit_len,
                payload_hex: Some(hex(&payload)),
                payload_utf8: String::from_utf8(payload.clone()).ok(),
                next_cursor: None,
                missing: if parsed.messages.is_empty() {
                    vec!["structure_not_parsed".to_string()]
                } else {
                    Vec::new()
                },
                integrity: empty_integrity(Some(&payload)),
                message: Some(
                    "structural nodes and anchors only; no generated summary".to_string(),
                ),
            });
        }
        self.read_slice_for_document(source, &identity, &parsed, map_verified, &source_sha256, request)
    }

    pub fn read(
        &self,
        source_sha256: &str,
        request: ReadRequest,
    ) -> Result<ReadResponse, ResolutionError> {
        let source = self.source(source_sha256)?;
        self.read_document(&source, request)
    }

    fn read_slice_for_document(
        &self,
        source: &SourceDocument,
        identity: &SourceIdentity,
        parsed: &ParsedSource,
        map_verified: bool,
        source_sha256: &str,
        request: ReadRequest,
    ) -> Result<ReadResponse, ResolutionError> {
        let source_generation = identity.generation_id();
        let empty_integrity = |payload: Option<&[u8]>| Integrity {
            source_sha256: source_sha256.to_string(),
            source_generation: source_generation.clone(),
            payload_sha256: payload.map(sha256_hex),
            source_map_verified: map_verified,
        };
        let root_id = root_id(source_sha256);

        let selected_message = select_message(&parsed, request.node_id.as_deref(), request.ordinal);
        let selected_node = selected_message.map(|message| node_from_message(message, &root_id));
        let (default_start, default_end) = match request.resolution {
            Resolution::R2 => selected_message
                .map(MessageAnchor::raw_range)
                .unwrap_or((0, 0)),
            Resolution::R3 => selected_message
                .map(MessageAnchor::body_range)
                .unwrap_or((0, 0)),
            Resolution::Raw => (0, 0),
            Resolution::R0 | Resolution::R1 => unreachable!(),
        };
        if request.resolution != Resolution::Raw && selected_message.is_none() {
            return Ok(no_match(
                source_sha256,
                source_generation,
                request.resolution,
                identity.valid_bit_len,
                map_verified,
            ));
        }
        let (byte_range, bit_range) = if let Some(range) = request.bit_range {
            if range.end > identity.valid_bit_len {
                return Ok(invalid_range(
                    source_sha256,
                    source_generation,
                    request.resolution,
                    identity.valid_bit_len,
                    map_verified,
                    "bit range exceeds source",
                ));
            }
            (None, Some(range))
        } else {
            let bytes = request
                .byte_range
                .unwrap_or(ByteRange::new(default_start, default_end)?);
            if bytes.end > identity.byte_len {
                return Ok(invalid_range(
                    source_sha256,
                    source_generation,
                    request.resolution,
                    identity.valid_bit_len,
                    map_verified,
                    "byte range exceeds source",
                ));
            }
            (Some(bytes), None)
        };
        if request.resolution == Resolution::Raw && byte_range.is_none() && bit_range.is_none() {
            return Ok(invalid_range(
                source_sha256,
                source_generation,
                request.resolution,
                identity.valid_bit_len,
                map_verified,
                "RAW requires byte_range or bit_range",
            ));
        }
        if let Some(message) = selected_message {
            let (allowed_start, allowed_end) = if request.resolution == Resolution::R2 {
                message.raw_range()
            } else {
                message.body_range()
            };
            let requested = byte_range
                .map(|range| (range.start, range.end))
                .or_else(|| bit_range.map(|range| (range.start / 8, range.end.div_ceil(8))));
            if request.resolution != Resolution::Raw
                && requested.is_some_and(|(start, end)| start < allowed_start || end > allowed_end)
            {
                return Ok(invalid_range(
                    source_sha256,
                    source_generation,
                    request.resolution,
                    identity.valid_bit_len,
                    map_verified,
                    "requested range escapes selected node",
                ));
            }
        }
        let cursor = request.cursor.unwrap_or(0);
        let (payload_bits, effective_bit_range, next_cursor) = if let Some(range) = bit_range {
            let start = range.start.saturating_add(cursor);
            let remaining = range.end.saturating_sub(start);
            let allowed = request
                .budget_bytes
                .map(|bytes| bytes.saturating_mul(8))
                .unwrap_or(remaining);
            let end = start.saturating_add(remaining.min(allowed));
            let bits = source.read_bit_range(BitRange::new(start, end)?)?;
            (
                bits,
                BitRange::new(start, end)?,
                (end < range.end).then_some(cursor + (end - start)),
            )
        } else {
            let range = byte_range.expect("byte range selected");
            let start = range.start.saturating_add(cursor);
            let remaining = range.end.saturating_sub(start);
            let allowed = request.budget_bytes.unwrap_or(remaining);
            let end = start.saturating_add(remaining.min(allowed));
            let bytes = source.read_byte_range(ByteRange::new(start, end)?)?;
            let bits = BitBuffer::from_bytes(bytes, (end - start) * 8, BitOrder::Msb0)?;
            (
                bits,
                BitRange::new(start * 8, end * 8)?,
                (end < range.end).then_some(cursor + (end - start)),
            )
        };
        let bytes = payload_bits.to_bytes();
        Ok(ReadResponse {
            status: if next_cursor.is_some() {
                Status::BudgetExceeded
            } else {
                Status::Ok
            },
            source_sha256: source_sha256.to_string(),
            source_generation: source_generation.clone(),
            representation_generation: None,
            resolution: request.resolution,
            selected_node,
            byte_range: Some(ByteRange::new(
                effective_bit_range.start / 8,
                effective_bit_range.end.div_ceil(8),
            )?),
            bit_range: Some(effective_bit_range),
            valid_bit_len: payload_bits.bit_len,
            payload_hex: Some(hex(&bytes)),
            payload_utf8: String::from_utf8(bytes.clone()).ok(),
            next_cursor,
            missing: Vec::new(),
            integrity: empty_integrity(Some(&bytes)),
            message: Some(
                "payload is an exact source slice; use next_cursor to continue".to_string(),
            ),
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ParserVerification {
    pub source_map_present: bool,
    pub verified: bool,
    pub existing_messages: usize,
    pub parsed_messages: usize,
    pub mismatches: Vec<String>,
}

fn validate_map_shape(
    map: &ParsedSource,
    expected_sha256: &str,
    source_size: u64,
) -> Result<(), ResolutionError> {
    if map.source_sha256 != expected_sha256 || map.source_size != source_size {
        return Err(ResolutionError::Invalid(
            "source map identity or size mismatch".to_string(),
        ));
    }
    let mut previous = 0;
    for message in &map.messages {
        if message.source_sha256 != expected_sha256
            || message.byte_start < previous
            || message.byte_end < message.byte_start
            || message.body_byte_start < message.byte_start
            || message.body_byte_end < message.body_byte_start
            || message.byte_end > source_size
        {
            return Err(ResolutionError::Invalid(format!(
                "invalid anchor at ordinal {}",
                message.ordinal
            )));
        }
        previous = message.byte_end;
    }
    Ok(())
}

fn root_id(source_sha256: &str) -> String {
    format!("root-{}", &source_sha256[..8.min(source_sha256.len())])
}

fn node_from_message(message: &MessageAnchor, root_id: &str) -> NodeRef {
    NodeRef {
        node_id: message.node_id.clone(),
        parent_id: root_id.to_string(),
        ordinal: message.ordinal,
        role: message.role.clone(),
        title: format!("Turn {} ({})", message.ordinal, message.role),
        anchor: Anchor::from_message(message),
        source_sha256: message.source_sha256.clone(),
    }
}

fn select_message<'a>(
    parsed: &'a ParsedSource,
    node_id: Option<&str>,
    ordinal: Option<u32>,
) -> Option<&'a MessageAnchor> {
    if let Some(node_id) = node_id {
        parsed
            .messages
            .iter()
            .find(|message| message.node_id == node_id)
    } else if let Some(ordinal) = ordinal {
        parsed
            .messages
            .iter()
            .find(|message| message.ordinal == ordinal)
    } else {
        None
    }
}

fn no_match(
    source_sha256: &str,
    source_generation: String,
    resolution: Resolution,
    valid_bit_len: u64,
    source_map_verified: bool,
) -> ReadResponse {
    ReadResponse {
        status: Status::NoMatch,
        source_sha256: source_sha256.to_string(),
        source_generation: source_generation.clone(),
        representation_generation: None,
        resolution,
        selected_node: None,
        byte_range: None,
        bit_range: None,
        valid_bit_len,
        payload_hex: None,
        payload_utf8: None,
        next_cursor: None,
        missing: vec!["requested node is not present".to_string()],
        integrity: Integrity {
            source_sha256: source_sha256.to_string(),
            source_generation,
            payload_sha256: None,
            source_map_verified,
        },
        message: Some("no matching source node".to_string()),
    }
}

fn invalid_range(
    source_sha256: &str,
    source_generation: String,
    resolution: Resolution,
    valid_bit_len: u64,
    source_map_verified: bool,
    message: &str,
) -> ReadResponse {
    ReadResponse {
        status: Status::InvalidRange,
        source_sha256: source_sha256.to_string(),
        source_generation: source_generation.clone(),
        representation_generation: None,
        resolution,
        selected_node: None,
        byte_range: None,
        bit_range: None,
        valid_bit_len,
        payload_hex: None,
        payload_utf8: None,
        next_cursor: None,
        missing: vec![message.to_string()],
        integrity: Integrity {
            source_sha256: source_sha256.to_string(),
            source_generation,
            payload_sha256: None,
            source_map_verified,
        },
        message: Some(message.to_string()),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    // This test uses only a private temporary fixture; the crate has no
    // dependency on the user's MemoryLibrary directory.
    #[test]
    fn resolution_reads_exact_node_and_budget_cursor() {
        let dir = std::env::temp_dir().join(format!("mla-resolution-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let source = b"# T\n\n## Prompt:\n\nhello world\n\n## Response:\n\nanswer\n";
        let hash = sha256_hex(source);
        let source_dir = dir.join("sources").join(&hash);
        fs::create_dir_all(&source_dir).unwrap();
        let mut file = fs::File::create(source_dir.join("original.md")).unwrap();
        file.write_all(source).unwrap();
        fs::create_dir_all(dir.join("normalized")).unwrap();
        let parsed = parse_source(source).unwrap();
        let normalized = dir
            .join("normalized")
            .join(format!("fixture-{}", &hash[..12]));
        fs::create_dir_all(&normalized).unwrap();
        fs::write(
            normalized.join("source-map.json"),
            serde_json::to_vec(&parsed).unwrap(),
        )
        .unwrap();
        let store = MemoryStore::open(&dir);
        let mut request = ReadRequest::new(Resolution::R3);
        request.ordinal = Some(1);
        request.budget_bytes = Some(3);
        let response = store.read(&hash, request).unwrap();
        assert_eq!(response.status, Status::BudgetExceeded);
        assert_eq!(response.next_cursor, Some(3));
        assert_eq!(response.payload_utf8.as_deref(), Some("hel"));
        fs::remove_dir_all(dir).unwrap();
    }
}
