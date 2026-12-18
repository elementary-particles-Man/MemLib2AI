use crate::source::{sha256_hex, SourceError};
use serde::{Deserialize, Serialize};
use std::fmt;

pub const PARSER_VERSION: &str = "exporter-parser-v1-rust-one-pass";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MessageAnchor {
    pub ordinal: u32,
    pub node_id: String,
    pub role: String,
    pub raw_marker: String,
    pub timestamp_raw: Option<String>,
    pub timestamp_parsed: Option<String>,
    pub model_raw: Option<String>,
    pub message_id: Option<String>,
    pub byte_start: u64,
    pub byte_end: u64,
    pub body_byte_start: u64,
    pub body_byte_end: u64,
    pub source_sha256: String,
    pub parse_warnings: Vec<String>,
}

impl MessageAnchor {
    pub fn raw_range(&self) -> (u64, u64) {
        (self.byte_start, self.byte_end)
    }

    pub fn body_range(&self) -> (u64, u64) {
        (self.body_byte_start, self.body_byte_end)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ParsedSource {
    pub source_sha256: String,
    pub source_size: u64,
    pub original_title: Option<String>,
    pub detected_format: String,
    pub parser_version: String,
    pub header_ranges: Vec<RangeRecord>,
    pub metadata: Metadata,
    pub messages: Vec<MessageAnchor>,
    pub uncovered_ranges: Vec<RangeRecord>,
    pub parse_warnings: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RangeRecord {
    pub byte_start: u64,
    pub byte_end: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Metadata {
    pub created: Option<String>,
    pub updated: Option<String>,
    pub exported: Option<String>,
}

#[derive(Debug)]
pub enum ParserError {
    InvalidRange,
    Source(SourceError),
}

impl fmt::Display for ParserError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRange => write!(f, "invalid parser byte range"),
            Self::Source(error) => write!(f, "source error: {error}"),
        }
    }
}

impl std::error::Error for ParserError {}

impl From<SourceError> for ParserError {
    fn from(value: SourceError) -> Self {
        Self::Source(value)
    }
}

#[derive(Clone, Copy, Debug)]
struct Fence {
    byte: u8,
    length: usize,
}

struct PendingMessage {
    byte_start: u64,
    body_start: u64,
    role: String,
    marker_name: String,
    timestamp_raw: Option<String>,
    model_raw: Option<String>,
}

fn line_parts(data: &[u8], start: usize) -> (usize, &[u8], &[u8]) {
    let raw_end = data[start..]
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(data.len(), |offset| start + offset + 1);
    let mut content_end = raw_end;
    if content_end > start && data[content_end - 1] == b'\n' {
        content_end -= 1;
    }
    if content_end > start && data[content_end - 1] == b'\r' {
        content_end -= 1;
    }
    (
        raw_end,
        &data[start..content_end],
        &data[content_end..raw_end],
    )
}

fn fence_line(content: &[u8]) -> Option<(u8, usize)> {
    let mut index = 0usize;
    while index < content.len() && index < 3 && content[index] == b' ' {
        index += 1;
    }
    if index >= content.len() || !matches!(content[index], b'`' | b'~') {
        return None;
    }
    let byte = content[index];
    let start = index;
    while index < content.len() && content[index] == byte {
        index += 1;
    }
    let length = index - start;
    (length >= 3).then_some((byte, length))
}

fn is_marker(content: &[u8]) -> Option<(&'static str, &'static str)> {
    for (prefix, role, name) in [
        (b"## Prompt:".as_slice(), "user", "Prompt"),
        (b"## Response:".as_slice(), "assistant", "Response"),
    ] {
        if content.starts_with(prefix)
            && content[prefix.len()..]
                .iter()
                .all(|byte| matches!(byte, b' ' | b'\t'))
        {
            return Some((role, name));
        }
    }
    None
}

fn text_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .trim_start_matches('\u{feff}')
        .to_string()
}

fn parse_timestamp(line: &str) -> Option<(String, Option<String>)> {
    let trimmed = line.trim();
    if trimmed.len() < 19 {
        return None;
    }
    let date = trimmed.get(..19)?;
    let valid_date = date.as_bytes().iter().enumerate().all(|(i, byte)| {
        if [4, 7].contains(&i) {
            *byte == b'/'
        } else if [10].contains(&i) {
            *byte == b' '
        } else if [13, 16].contains(&i) {
            *byte == b':'
        } else {
            byte.is_ascii_digit()
        }
    });
    if !valid_date {
        return None;
    }
    let rest = trimmed.get(19..)?.trim();
    if rest.is_empty() {
        return Some((date.to_string(), None));
    }
    let model = rest
        .strip_prefix('·')
        .or_else(|| rest.strip_prefix('|'))
        .or_else(|| rest.strip_prefix('•'))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    model.map(|model| (date.to_string(), Some(model)))
}

fn metadata_line(line: &str, metadata: &mut Metadata) {
    for (label, field) in [
        ("**Created:**", &mut metadata.created),
        ("**Updated:**", &mut metadata.updated),
        ("**Exported:**", &mut metadata.exported),
    ] {
        if let Some(value) = line.strip_prefix(label) {
            *field = Some(value.trim().to_string());
        }
    }
}

/// Parse exporter markdown in one forward scan over lines.
///
/// All anchors are byte offsets into the original input.  Text decoding is
/// only used for labels and metadata; the source bytes are never rewritten.
pub fn parse_source(data: &[u8]) -> Result<ParsedSource, ParserError> {
    let source_sha256 = sha256_hex(data);
    let mut title = None;
    let mut metadata = Metadata::default();
    let mut messages = Vec::new();
    let mut warnings = Vec::new();
    let mut fence: Option<Fence> = None;
    let mut pending: Option<PendingMessage> = None;
    let mut first_marker = None;
    let mut position = 0usize;

    while position < data.len() {
        let (raw_end, content, _newline) = line_parts(data, position);
        let line = text_line(content);
        if title.is_none() && line.starts_with("# ") {
            title = Some(line[2..].trim().to_string());
        }
        metadata_line(&line, &mut metadata);

        if let Some(active) = fence {
            if let Some((byte, length)) = fence_line(content) {
                if byte == active.byte && length >= active.length {
                    fence = None;
                }
            }
            position = raw_end;
            continue;
        }
        if let Some((byte, length)) = fence_line(content) {
            fence = Some(Fence { byte, length });
            position = raw_end;
            continue;
        }

        if let Some((role, marker_name)) = is_marker(content) {
            let marker_start = position as u64;
            let marker_end = raw_end;
            let marker_label = prefix8(&source_sha256);
            if first_marker.is_none() {
                first_marker = Some(marker_start);
            }
            if let Some(old) = pending.take() {
                let ordinal = messages.len() as u32 + 1;
                messages.push(MessageAnchor {
                    ordinal,
                    node_id: format!("msg-{ordinal:06}-{marker_label}"),
                    role: old.role,
                    raw_marker: format!("## {}:", old.marker_name),
                    timestamp_raw: old.timestamp_raw.clone(),
                    timestamp_parsed: old.timestamp_raw,
                    model_raw: old.model_raw,
                    message_id: None,
                    byte_start: old.byte_start,
                    byte_end: marker_start,
                    body_byte_start: old.body_start,
                    body_byte_end: marker_start,
                    source_sha256: source_sha256.clone(),
                    parse_warnings: Vec::new(),
                });
            }
            let mut body_start = marker_end;
            while body_start < data.len() && matches!(data[body_start], b'\r' | b'\n') {
                body_start += 1;
            }
            let (timestamp_raw, model_raw, mut adjusted_body_start) = if body_start < data.len() {
                let (next_end, first_body_line, _) = line_parts(data, body_start);
                let first_line = text_line(first_body_line);
                if let Some((timestamp, model)) = parse_timestamp(&first_line) {
                    (Some(timestamp.clone()), model, next_end)
                } else {
                    (None, None, body_start)
                }
            } else {
                (None, None, body_start)
            };
            while adjusted_body_start < data.len()
                && matches!(data[adjusted_body_start], b'\r' | b'\n')
            {
                adjusted_body_start += 1;
            }
            pending = Some(PendingMessage {
                byte_start: marker_start,
                body_start: adjusted_body_start as u64,
                role: role.to_string(),
                marker_name: marker_name.to_string(),
                timestamp_raw,
                model_raw,
            });
            position = raw_end;
            continue;
        }
        position = raw_end;
    }

    if let Some(old) = pending.take() {
        let ordinal = messages.len() as u32 + 1;
        messages.push(MessageAnchor {
            ordinal,
            node_id: format!("msg-{ordinal:06}-{}", prefix8(&source_sha256)),
            role: old.role,
            raw_marker: format!("## {}:", old.marker_name),
            timestamp_raw: old.timestamp_raw.clone(),
            timestamp_parsed: old.timestamp_raw,
            model_raw: old.model_raw,
            message_id: None,
            byte_start: old.byte_start,
            byte_end: data.len() as u64,
            body_byte_start: old.body_start,
            body_byte_end: data.len() as u64,
            source_sha256: source_sha256.clone(),
            parse_warnings: Vec::new(),
        });
    }
    if messages.is_empty() {
        warnings.push("no_exporter_markers".to_string());
    } else {
        let users = messages
            .iter()
            .filter(|message| message.role == "user")
            .count();
        let assistants = messages
            .iter()
            .filter(|message| message.role == "assistant")
            .count();
        if users != assistants {
            warnings.push("unbalanced_prompt_response_count".to_string());
        }
    }
    let header_end = first_marker.unwrap_or(data.len() as u64);
    Ok(ParsedSource {
        source_sha256,
        source_size: data.len() as u64,
        original_title: title,
        detected_format: if messages.is_empty() {
            "generic-markdown".to_string()
        } else {
            "chatgpt-exporter-markdown".to_string()
        },
        parser_version: PARSER_VERSION.to_string(),
        header_ranges: vec![RangeRecord {
            byte_start: 0,
            byte_end: header_end,
        }],
        metadata,
        messages,
        uncovered_ranges: vec![RangeRecord {
            byte_start: 0,
            byte_end: header_end,
        }],
        parse_warnings: warnings,
    })
}

fn prefix8(sha256: &str) -> &str {
    &sha256[..8]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_pass_parser_preserves_bom_crlf_and_variable_fences() {
        let data = b"\xef\xbb\xbf# Title\r\n\r\n## Prompt:\r\n2026/01/01 00:00:01\r\n\r\nhello\r\n\r\n````markdown\r\n## Response:\r\nnot a marker\r\n````\r\n\r\n## Response:\r\n2026/01/01 00:00:02 \xc2\xb7 model-x\r\n\r\nworld\r\n";
        let parsed = parse_source(data).unwrap();
        assert_eq!(parsed.messages.len(), 2);
        assert_eq!(parsed.messages[0].role, "user");
        assert_eq!(parsed.messages[1].model_raw, Some("model-x".to_string()));
        assert_eq!(parsed.messages[0].byte_start, 14);
        assert_eq!(parsed.messages[1].byte_end, data.len() as u64);
    }

    #[test]
    fn generic_binary_bytes_are_not_rejected() {
        let parsed = parse_source(&[0, 0xff, b'\n']).unwrap();
        assert_eq!(parsed.detected_format, "generic-markdown");
        assert_eq!(parsed.source_size, 3);
    }

    #[test]
    fn parse_timestamp_does_not_panic_on_non_ascii_char_boundary() {
        // U+00B7 ('·') is 2 bytes in UTF-8; placing it at byte 18 puts byte 19 inside the char.
        let line = "123456789012345678\u{00b7}rest";
        assert_eq!(parse_timestamp(line), None);
    }
}
