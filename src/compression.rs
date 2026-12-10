use crate::bits::{BitBuffer, BitError, BitOrder, BitRange};
use crate::source::{sha256_hex, SourceIdentity};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::io::Cursor;
use std::time::Instant;

const LITERAL_ZERO: u16 = 0;
const LITERAL_ONE: u16 = 1;
const DICTIONARY_TOKEN_BASE: u16 = 2;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CompressionConfig {
    pub max_dictionary_entries: usize,
    pub max_pattern_bits: u8,
    pub min_frequency: u64,
    pub max_scan_bits: u64,
    pub frame_token_limit: usize,
    pub zstd_level: i32,
}

impl Default for CompressionConfig {
    fn default() -> Self {
        Self {
            max_dictionary_entries: 64,
            max_pattern_bits: 32,
            min_frequency: 2,
            max_scan_bits: 2_000_000,
            frame_token_limit: 4096,
            zstd_level: 3,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BitPattern {
    pub value: u64,
    pub bit_len: u8,
}

impl BitPattern {
    fn matches(&self, bits: &BitBuffer, start: u64) -> Result<bool, BitError> {
        if start + self.bit_len as u64 > bits.bit_len {
            return Ok(false);
        }
        Ok(bits.read_bits(start, self.bit_len)? == self.value)
    }

    fn as_bits(&self) -> Result<BitBuffer, BitError> {
        let mut result = BitBuffer::empty(BitOrder::Msb0);
        for shift in (0..self.bit_len).rev() {
            result.push_bit(((self.value >> shift) & 1) as u8)?;
        }
        Ok(result)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CodeEntry {
    pub token: u16,
    pub code: Vec<u8>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct StageOneHeader {
    pub format: String,
    pub original_bit_len: u64,
    pub original_bit_order: BitOrder,
    pub dictionary: Vec<BitPattern>,
    pub code_table: Vec<CodeEntry>,
    pub token_count: u64,
    pub dictionary_generation: String,
    pub code_table_generation: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FrameIndexEntry {
    pub ordinal: u32,
    pub token_start: u64,
    pub token_count: u64,
    pub input_bit_start: u64,
    pub input_bit_end: u64,
    pub encoded_bit_len: u64,
    pub physical_offset: u64,
    pub physical_len: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CompressionFrame {
    pub index: FrameIndexEntry,
    pub payload: Vec<u8>,
    pub encoded_sha256: String,
    pub payload_sha256: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CompressionStore {
    pub format: String,
    pub source_identity: SourceIdentity,
    pub representation_generation: String,
    pub header: StageOneHeader,
    pub frames: Vec<CompressionFrame>,
}

#[derive(Clone, Debug)]
struct EncodedToken {
    input_start: u64,
    input_end: u64,
    code_start: u64,
    code_end: u64,
}

#[derive(Clone, Debug)]
struct StageOneResult {
    header: StageOneHeader,
    encoded_bits: BitBuffer,
    tokens: Vec<EncodedToken>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CompressionTimings {
    pub dictionary_generation_ms: u128,
    pub stage1_encode_ms: u128,
    pub stage2_compress_ms: u128,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RangeRestore {
    pub bits: BitBuffer,
    pub frames_read: u32,
    pub physical_bytes_read: u64,
    pub expanded_bytes: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CompressionMeasurements {
    pub raw_bytes: u64,
    pub valid_bits: u64,
    pub dictionary_bytes: u64,
    pub code_table_bytes: u64,
    pub stage1_encoded_bytes: u64,
    pub stage1_total_bytes: u64,
    pub stage2_payload_bytes: u64,
    pub stage2_total_bytes: u64,
    pub position_index_bytes: u64,
    pub total_held_bytes: u64,
    pub raw_zstd_bytes: u64,
    pub fixed_id_zstd_bytes: u64,
    pub raw_zstd_ms: u128,
    pub fixed_id_zstd_ms: u128,
    pub dictionary_generation: String,
    pub code_table_generation: String,
    pub representation_generation: String,
    pub dictionary_generation_ms: u128,
    pub stage1_encode_ms: u128,
    pub stage2_compress_ms: u128,
    pub full_restore_ms: u128,
    pub full_restore_sha256: String,
    pub full_restore_verified: bool,
    pub peak_rss_kb: Option<u64>,
    pub range_measurements: Vec<RangeMeasurement>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RangeMeasurement {
    pub requested_start_bit: u64,
    pub requested_end_bit: u64,
    pub frames_read: u32,
    pub physical_read_bytes: u64,
    pub expanded_bytes: u64,
    pub restored_bytes: u64,
    pub elapsed_us: u128,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CompressedSearchResult {
    pub needle_bits: u64,
    pub matches_bit_starts: Vec<u64>,
    pub frames_scanned: u32,
    pub physical_bytes_read: u64,
    pub expanded_bytes: u64,
}

#[derive(Debug)]
pub enum CompressionError {
    Bit(BitError),
    Io(std::io::Error),
    Json(serde_json::Error),
    Invalid(String),
}

impl fmt::Display for CompressionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bit(error) => write!(f, "bit error: {error}"),
            Self::Io(error) => write!(f, "compression I/O error: {error}"),
            Self::Json(error) => write!(f, "compression JSON error: {error}"),
            Self::Invalid(error) => write!(f, "invalid compression data: {error}"),
        }
    }
}

impl std::error::Error for CompressionError {}

impl From<BitError> for CompressionError {
    fn from(value: BitError) -> Self {
        Self::Bit(value)
    }
}

impl From<std::io::Error> for CompressionError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for CompressionError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

fn validate_config(config: &CompressionConfig) -> Result<(), CompressionError> {
    if config.max_dictionary_entries > (u16::MAX - DICTIONARY_TOKEN_BASE) as usize {
        return Err(CompressionError::Invalid(
            "dictionary has too many entries".to_string(),
        ));
    }
    if !(2..=64).contains(&config.max_pattern_bits) {
        return Err(CompressionError::Invalid(
            "max_pattern_bits must be between 2 and 64".to_string(),
        ));
    }
    if config.frame_token_limit == 0 {
        return Err(CompressionError::Invalid(
            "frame_token_limit must be non-zero".to_string(),
        ));
    }
    Ok(())
}

fn candidate_score(frequency: u64, bit_len: u8) -> i128 {
    frequency as i128 * bit_len as i128 - 32
}

fn select_dictionary(
    bits: &BitBuffer,
    config: &CompressionConfig,
) -> Result<Vec<BitPattern>, CompressionError> {
    let scan_bits = bits.bit_len.min(config.max_scan_bits);
    let max_pattern = config.max_pattern_bits.min(64) as u64;
    let mut counts: HashMap<(u8, u64), u64> = HashMap::new();
    for bit_len in 2..=max_pattern.min(scan_bits) as u8 {
        let limit = scan_bits - bit_len as u64;
        let mask = if bit_len == 64 {
            u64::MAX
        } else {
            (1u64 << bit_len) - 1
        };
        let mut window = bits.read_bits(0, bit_len)?;
        for start in 0..=limit {
            if start > 0 {
                window = ((window << 1) & mask) | bits.get_bit(start + bit_len as u64 - 1)? as u64;
            }
            *counts.entry((bit_len, window)).or_default() += 1;
        }
    }
    let mut ranked = counts
        .into_iter()
        .filter(|((_, _), frequency)| *frequency >= config.min_frequency)
        .map(|((bit_len, value), frequency)| {
            (
                candidate_score(frequency, bit_len),
                frequency,
                BitPattern { value, bit_len },
            )
        })
        .filter(|(score, _, _)| *score > 0)
        .collect::<Vec<_>>();
    ranked.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| right.1.cmp(&left.1))
            .then_with(|| right.2.bit_len.cmp(&left.2.bit_len))
            .then_with(|| left.2.value.cmp(&right.2.value))
    });
    Ok(ranked
        .into_iter()
        .take(config.max_dictionary_entries)
        .map(|(_, _, pattern)| pattern)
        .collect())
}

fn tokenize(
    bits: &BitBuffer,
    dictionary: &[BitPattern],
) -> Result<Vec<(u16, u64, u64)>, CompressionError> {
    let mut sorted = dictionary.iter().enumerate().collect::<Vec<_>>();
    sorted.sort_by(|left, right| {
        right
            .1
            .bit_len
            .cmp(&left.1.bit_len)
            .then_with(|| left.0.cmp(&right.0))
    });
    let mut tokens = Vec::new();
    let mut position = 0u64;
    while position < bits.bit_len {
        let mut matched = None;
        for (index, pattern) in &sorted {
            if pattern.matches(bits, position)? {
                matched = Some((
                    *index as u16 + DICTIONARY_TOKEN_BASE,
                    pattern.bit_len as u64,
                ));
                break;
            }
        }
        if let Some((token, length)) = matched {
            tokens.push((token, position, position + length));
            position += length;
        } else {
            let bit = bits.get_bit(position)?;
            tokens.push((
                if bit == 0 { LITERAL_ZERO } else { LITERAL_ONE },
                position,
                position + 1,
            ));
            position += 1;
        }
    }
    Ok(tokens)
}

#[derive(Clone)]
enum HuffmanNode {
    Leaf(u16),
    Branch(Box<HuffmanNode>, Box<HuffmanNode>),
}

fn build_codes(tokens: &[(u16, u64, u64)]) -> Vec<CodeEntry> {
    let mut frequencies = HashMap::<u16, u64>::new();
    for (token, _, _) in tokens {
        *frequencies.entry(*token).or_default() += 1;
    }
    if frequencies.is_empty() {
        return Vec::new();
    }
    let mut nodes = frequencies
        .into_iter()
        .map(|(token, frequency)| (frequency, token, HuffmanNode::Leaf(token)))
        .collect::<Vec<_>>();
    while nodes.len() > 1 {
        nodes.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        let (left_frequency, left_min, left) = nodes.remove(0);
        let (right_frequency, right_min, right) = nodes.remove(0);
        nodes.push((
            left_frequency + right_frequency,
            left_min.min(right_min),
            HuffmanNode::Branch(Box::new(left), Box::new(right)),
        ));
    }
    let root = nodes.remove(0).2;
    let mut entries = Vec::new();
    fn walk(node: &HuffmanNode, path: &mut Vec<u8>, entries: &mut Vec<CodeEntry>) {
        match node {
            HuffmanNode::Leaf(token) => {
                if path.is_empty() {
                    path.push(0);
                }
                entries.push(CodeEntry {
                    token: *token,
                    code: path.clone(),
                });
                if path.len() == 1 && path[0] == 0 {
                    path.pop();
                }
            }
            HuffmanNode::Branch(left, right) => {
                path.push(0);
                walk(left, path, entries);
                path.pop();
                path.push(1);
                walk(right, path, entries);
                path.pop();
            }
        }
    }
    walk(&root, &mut Vec::new(), &mut entries);
    entries.sort_by_key(|entry| entry.token);
    entries
}

fn find_code(table: &[CodeEntry], token: u16) -> Result<&CodeEntry, CompressionError> {
    table
        .iter()
        .find(|entry| entry.token == token)
        .ok_or_else(|| CompressionError::Invalid(format!("missing code for token {token}")))
}

fn encode_tokens(
    tokens: &[(u16, u64, u64)],
    table: &[CodeEntry],
) -> Result<(BitBuffer, Vec<EncodedToken>), CompressionError> {
    let mut encoded = BitBuffer::empty(BitOrder::Msb0);
    let mut positions = Vec::with_capacity(tokens.len());
    for (token, input_start, input_end) in tokens {
        let code = find_code(table, *token)?;
        let code_start = encoded.bit_len;
        for bit in &code.code {
            encoded.push_bit(*bit)?;
        }
        positions.push(EncodedToken {
            input_start: *input_start,
            input_end: *input_end,
            code_start,
            code_end: encoded.bit_len,
        });
    }
    Ok((encoded, positions))
}

fn generation_id<T: Serialize>(prefix: &str, value: &T) -> Result<String, CompressionError> {
    Ok(format!(
        "{prefix}:{}",
        sha256_hex(&serde_json::to_vec(value)?)
    ))
}

fn stage_one(
    bits: &BitBuffer,
    config: &CompressionConfig,
) -> Result<(StageOneResult, u128, u128), CompressionError> {
    validate_config(config)?;
    let dictionary_started = Instant::now();
    let candidates = select_dictionary(bits, config)?;
    let first_tokens = tokenize(bits, &candidates)?;
    let mut used = vec![0u64; candidates.len()];
    for (token, _, _) in &first_tokens {
        if *token >= DICTIONARY_TOKEN_BASE {
            used[(*token - DICTIONARY_TOKEN_BASE) as usize] += 1;
        }
    }
    let mut remap = vec![None; candidates.len()];
    let dictionary = candidates
        .into_iter()
        .enumerate()
        .filter_map(|(index, pattern)| {
            if used[index] >= config.min_frequency {
                let new_index = remap.iter().filter(|entry| entry.is_some()).count();
                remap[index] = Some(new_index as u16);
                Some(pattern)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    let tokens = if dictionary.is_empty() {
        tokenize(bits, &[])?
    } else {
        let mut result = Vec::with_capacity(first_tokens.len());
        for (token, start, end) in first_tokens {
            if token < DICTIONARY_TOKEN_BASE {
                result.push((token, start, end));
            } else if let Some(new_index) = remap[(token - DICTIONARY_TOKEN_BASE) as usize] {
                result.push((new_index + DICTIONARY_TOKEN_BASE, start, end));
            } else {
                let mut position = start;
                while position < end {
                    result.push((
                        bits.get_bit(position)
                            .map_or(LITERAL_ZERO, |bit| bit as u16),
                        position,
                        position + 1,
                    ));
                    position += 1;
                }
            }
        }
        result
    };
    let dictionary_generation_ms = dictionary_started.elapsed().as_millis();
    let stage1_encode_started = Instant::now();
    let code_table = build_codes(&tokens);
    let dictionary_generation = generation_id("dictionary", &dictionary)?;
    let code_table_generation = generation_id("code-table", &code_table)?;
    let (encoded_bits, encoded_tokens) = encode_tokens(&tokens, &code_table)?;
    let stage1_encode_ms = stage1_encode_started.elapsed().as_millis();
    Ok((
        StageOneResult {
            header: StageOneHeader {
                format: "pig-stage1-reference-v1".to_string(),
                original_bit_len: bits.bit_len,
                original_bit_order: bits.order,
                dictionary,
                code_table,
                token_count: tokens.len() as u64,
                dictionary_generation,
                code_table_generation,
            },
            encoded_bits,
            tokens: encoded_tokens,
        },
        dictionary_generation_ms,
        stage1_encode_ms,
    ))
}

fn decode_frame_tokens(
    header: &StageOneHeader,
    encoded: &BitBuffer,
    expected_count: u64,
) -> Result<Vec<u16>, CompressionError> {
    if expected_count == 0 {
        if encoded.bit_len != 0 {
            return Err(CompressionError::Invalid(
                "empty frame has encoded bits".to_string(),
            ));
        }
        return Ok(Vec::new());
    }
    let mut current = Vec::new();
    let mut tokens = Vec::with_capacity(expected_count as usize);
    for position in 0..encoded.bit_len {
        current.push(encoded.get_bit(position)?);
        let matches = header
            .code_table
            .iter()
            .filter(|entry| entry.code.as_slice() == current.as_slice())
            .collect::<Vec<_>>();
        if matches.len() == 1 {
            tokens.push(matches[0].token);
            current.clear();
        } else if header
            .code_table
            .iter()
            .all(|entry| !entry.code.starts_with(&current))
        {
            return Err(CompressionError::Invalid(
                "encoded bit does not match code table".to_string(),
            ));
        }
    }
    if !current.is_empty() || tokens.len() as u64 != expected_count {
        return Err(CompressionError::Invalid(format!(
            "token count mismatch: expected {expected_count}, got {}",
            tokens.len()
        )));
    }
    Ok(tokens)
}

fn expand_tokens(header: &StageOneHeader, tokens: &[u16]) -> Result<BitBuffer, CompressionError> {
    let mut output = BitBuffer::empty(header.original_bit_order);
    for token in tokens {
        match *token {
            LITERAL_ZERO | LITERAL_ONE => output.push_bit(*token as u8)?,
            value if value >= DICTIONARY_TOKEN_BASE => {
                let index = (value - DICTIONARY_TOKEN_BASE) as usize;
                let pattern = header.dictionary.get(index).ok_or_else(|| {
                    CompressionError::Invalid("dictionary token is missing".to_string())
                })?;
                output.push_bits(&pattern.as_bits()?)?;
            }
            _ => return Err(CompressionError::Invalid("unknown token".to_string())),
        }
    }
    Ok(output)
}

impl CompressionStore {
    pub fn compress(
        identity: SourceIdentity,
        bits: &BitBuffer,
        config: &CompressionConfig,
    ) -> Result<Self, CompressionError> {
        Ok(Self::compress_timed(identity, bits, config)?.0)
    }

    pub fn compress_timed(
        identity: SourceIdentity,
        bits: &BitBuffer,
        config: &CompressionConfig,
    ) -> Result<(Self, CompressionTimings), CompressionError> {
        if identity.valid_bit_len != bits.bit_len || identity.bit_order != bits.order {
            return Err(CompressionError::Invalid(
                "source identity and bit buffer differ in length or bit order".to_string(),
            ));
        }
        let (stage, dictionary_generation_ms, stage1_encode_ms) = stage_one(bits, config)?;
        let mut frames = Vec::new();
        let mut physical_offset = 0u64;
        let stage2_started = Instant::now();
        for (ordinal, chunk) in stage.tokens.chunks(config.frame_token_limit).enumerate() {
            let first = chunk.first().expect("non-empty chunk");
            let last = chunk.last().expect("non-empty chunk");
            let encoded = stage
                .encoded_bits
                .slice(BitRange::new(first.code_start, last.code_end)?)?;
            let raw_encoded = encoded.to_bytes();
            let payload = zstd::stream::encode_all(Cursor::new(&raw_encoded), config.zstd_level)?;
            let index = FrameIndexEntry {
                ordinal: ordinal as u32,
                token_start: (ordinal * config.frame_token_limit) as u64,
                token_count: chunk.len() as u64,
                input_bit_start: first.input_start,
                input_bit_end: last.input_end,
                encoded_bit_len: encoded.bit_len,
                physical_offset,
                physical_len: payload.len() as u64,
            };
            physical_offset += payload.len() as u64;
            frames.push(CompressionFrame {
                index,
                payload_sha256: sha256_hex(&payload),
                encoded_sha256: sha256_hex(&raw_encoded),
                payload,
            });
        }
        let stage2_compress_ms = stage2_started.elapsed().as_millis();
        let representation_generation = generation_id(
            "representation",
            &(
                &stage.header,
                &frames.iter().map(|frame| &frame.index).collect::<Vec<_>>(),
            ),
        )?;
        let store = Self {
            format: "pig-stage2-zstd-frames-v1".to_string(),
            source_identity: identity,
            representation_generation,
            header: stage.header,
            frames,
        };
        store.validate()?;
        Ok((
            store,
            CompressionTimings {
                dictionary_generation_ms,
                stage1_encode_ms,
                stage2_compress_ms,
            },
        ))
    }

    fn validate_index(&self) -> Result<(), CompressionError> {
        if self.header.format != "pig-stage1-reference-v1" {
            return Err(CompressionError::Invalid(
                "unsupported stage1 format".to_string(),
            ));
        }
        if self.header.original_bit_len != self.source_identity.valid_bit_len
            || self.header.original_bit_order != self.source_identity.bit_order
        {
            return Err(CompressionError::Invalid(
                "header/source identity mismatch".to_string(),
            ));
        }
        let mut previous_token_end = 0u64;
        let mut previous_input_end = 0u64;
        let mut previous_physical_end = 0u64;
        for (expected_ordinal, frame) in self.frames.iter().enumerate() {
            let index = &frame.index;
            if index.ordinal as usize != expected_ordinal
                || index.token_start != previous_token_end
                || index.input_bit_start != previous_input_end
                || index.physical_offset != previous_physical_end
                || index.input_bit_start > index.input_bit_end
                || index.physical_len != frame.payload.len() as u64
            {
                return Err(CompressionError::Invalid(
                    "non-contiguous frame index".to_string(),
                ));
            }
            previous_token_end = index.token_start + index.token_count;
            previous_input_end = index.input_bit_end;
            previous_physical_end = index.physical_offset + index.physical_len;
        }
        if previous_token_end != self.header.token_count
            || (self.header.token_count > 0 && previous_input_end != self.header.original_bit_len)
        {
            return Err(CompressionError::Invalid(
                "frame coverage does not match header".to_string(),
            ));
        }
        validate_code_table(&self.header.code_table)?;
        for (index, pattern) in self.header.dictionary.iter().enumerate() {
            if pattern.bit_len == 0 || pattern.bit_len > 64 {
                return Err(CompressionError::Invalid(format!(
                    "invalid dictionary entry {index}"
                )));
            }
            if pattern.bit_len < 64 && pattern.value >= (1u64 << pattern.bit_len) {
                return Err(CompressionError::Invalid(format!(
                    "dictionary value overflows entry {index}"
                )));
            }
        }
        Ok(())
    }

    fn decode_frame_payload(&self, frame: &CompressionFrame) -> Result<Vec<u8>, CompressionError> {
        let decoded = zstd::stream::decode_all(Cursor::new(&frame.payload))?;
        if sha256_hex(&frame.payload) != frame.payload_sha256
            || sha256_hex(&decoded) != frame.encoded_sha256
            || ((decoded.len() as u64) * 8 < frame.index.encoded_bit_len)
        {
            return Err(CompressionError::Invalid(
                "frame integrity hash or length mismatch".to_string(),
            ));
        }
        Ok(decoded)
    }

    pub fn validate(&self) -> Result<(), CompressionError> {
        self.validate_index()?;
        for frame in &self.frames {
            self.decode_frame_payload(frame)?;
        }
        Ok(())
    }

    pub fn restore_all(&self) -> Result<RangeRestore, CompressionError> {
        self.restore_range(BitRange::new(0, self.source_identity.valid_bit_len)?)
    }

    pub fn restore_range(&self, range: BitRange) -> Result<RangeRestore, CompressionError> {
        self.validate_index()?;
        if range.end > self.source_identity.valid_bit_len {
            return Err(CompressionError::Invalid(
                "restore range exceeds source".to_string(),
            ));
        }
        if range.start == range.end {
            return Ok(RangeRestore {
                bits: BitBuffer::empty(self.source_identity.bit_order),
                frames_read: 0,
                physical_bytes_read: 0,
                expanded_bytes: 0,
            });
        }
        let mut result = BitBuffer::empty(self.source_identity.bit_order);
        let mut frames_read = 0;
        let mut physical_bytes_read = 0;
        let mut expanded_bytes = 0;
        for frame in &self.frames {
            let index = &frame.index;
            if index.input_bit_end <= range.start || index.input_bit_start >= range.end {
                continue;
            }
            let encoded_bytes = self.decode_frame_payload(frame)?;
            let encoded =
                BitBuffer::from_bytes(encoded_bytes, index.encoded_bit_len, BitOrder::Msb0)?;
            let tokens = decode_frame_tokens(&self.header, &encoded, index.token_count)?;
            let expanded = expand_tokens(&self.header, &tokens)?;
            if expanded.bit_len != index.input_bit_end - index.input_bit_start {
                return Err(CompressionError::Invalid(
                    "frame input coverage mismatch".to_string(),
                ));
            }
            let local_start = range.start.max(index.input_bit_start) - index.input_bit_start;
            let local_end = range.end.min(index.input_bit_end) - index.input_bit_start;
            result.push_bits(&expanded.slice(BitRange::new(local_start, local_end)?)?)?;
            frames_read += 1;
            physical_bytes_read += index.physical_len;
            expanded_bytes += expanded.byte_len() as u64;
        }
        if result.bit_len != range.len() {
            return Err(CompressionError::Invalid(
                "selected frames do not cover requested range".to_string(),
            ));
        }
        Ok(RangeRestore {
            expanded_bytes,
            bits: result,
            frames_read,
            physical_bytes_read,
        })
    }

    pub fn to_json_bytes(&self) -> Result<Vec<u8>, CompressionError> {
        Ok(serde_json::to_vec_pretty(self)?)
    }

    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, CompressionError> {
        let store: Self = serde_json::from_slice(bytes)?;
        store.validate()?;
        Ok(store)
    }

    pub fn dictionary_bytes(&self) -> u64 {
        serde_json::to_vec(&self.header.dictionary).map_or(0, |bytes| bytes.len() as u64)
    }

    pub fn code_table_bytes(&self) -> u64 {
        serde_json::to_vec(&self.header.code_table).map_or(0, |bytes| bytes.len() as u64)
    }

    pub fn stage1_encoded_bytes(&self) -> u64 {
        self.frames
            .iter()
            .map(|frame| frame.index.encoded_bit_len.div_ceil(8))
            .sum()
    }

    pub fn position_index_bytes(&self) -> u64 {
        serde_json::to_vec(
            &self
                .frames
                .iter()
                .map(|frame| &frame.index)
                .collect::<Vec<_>>(),
        )
        .map_or(0, |bytes| bytes.len() as u64)
    }

    /// Search a short exact bit pattern while decoding one selected frame at a
    /// time.  This is a reference measurement path: it avoids materializing a
    /// second full source buffer, but it still expands every frame because no
    /// compressed-domain search index is installed yet.
    pub fn search_bits(
        &self,
        needle: &BitBuffer,
    ) -> Result<CompressedSearchResult, CompressionError> {
        self.validate_index()?;
        if needle.bit_len == 0 || needle.bit_len > 64 {
            return Err(CompressionError::Invalid(
                "compressed search requires a 1..=64 bit needle".to_string(),
            ));
        }
        let needle_value = needle.read_bits(0, needle.bit_len as u8)?;
        let mask = if needle.bit_len == 64 {
            u64::MAX
        } else {
            (1u64 << needle.bit_len) - 1
        };
        let mut rolling = 0u64;
        let mut seen = 0u64;
        let mut result = CompressedSearchResult {
            needle_bits: needle.bit_len,
            matches_bit_starts: Vec::new(),
            frames_scanned: 0,
            physical_bytes_read: 0,
            expanded_bytes: 0,
        };
        for frame in &self.frames {
            let encoded_bytes = self.decode_frame_payload(frame)?;
            let encoded =
                BitBuffer::from_bytes(encoded_bytes, frame.index.encoded_bit_len, BitOrder::Msb0)?;
            let tokens = decode_frame_tokens(&self.header, &encoded, frame.index.token_count)?;
            let expanded = expand_tokens(&self.header, &tokens)?;
            if expanded.bit_len != frame.index.input_bit_end - frame.index.input_bit_start {
                return Err(CompressionError::Invalid(
                    "frame input coverage mismatch".to_string(),
                ));
            }
            for position in 0..expanded.bit_len {
                rolling = ((rolling << 1) | expanded.get_bit(position)? as u64) & mask;
                seen += 1;
                if seen >= needle.bit_len && rolling == needle_value {
                    result.matches_bit_starts.push(seen - needle.bit_len);
                }
            }
            result.frames_scanned += 1;
            result.physical_bytes_read += frame.index.physical_len;
            result.expanded_bytes += expanded.byte_len() as u64;
        }
        Ok(result)
    }

    /// Deterministic Merkle-style root over frame payload hashes.  It is an
    /// index/evidence primitive only; it does not introduce a new authority or
    /// persistence layer.
    pub fn frame_merkle_root(&self) -> Result<String, CompressionError> {
        let mut level = self
            .frames
            .iter()
            .map(|frame| sha256_hex(&frame.payload))
            .collect::<Vec<_>>();
        if level.is_empty() {
            return Ok(sha256_hex(&[]));
        }
        while level.len() > 1 {
            let mut next = Vec::with_capacity(level.len().div_ceil(2));
            for pair in level.chunks(2) {
                let mut bytes = pair[0].as_bytes().to_vec();
                bytes.extend_from_slice(pair.get(1).unwrap_or(&pair[0]).as_bytes());
                next.push(sha256_hex(&bytes));
            }
            level = next;
        }
        Ok(level.remove(0))
    }
}

fn validate_code_table(table: &[CodeEntry]) -> Result<(), CompressionError> {
    for entry in table {
        if entry.code.is_empty() || entry.code.iter().any(|bit| *bit > 1) {
            return Err(CompressionError::Invalid(
                "invalid code table entry".to_string(),
            ));
        }
        for other in table {
            if entry.token != other.token
                && (entry.code.starts_with(&other.code) || other.code.starts_with(&entry.code))
            {
                return Err(CompressionError::Invalid(
                    "code table is not prefix-free".to_string(),
                ));
            }
        }
    }
    Ok(())
}

pub fn direct_zstd(bytes: &[u8], level: i32) -> Result<Vec<u8>, CompressionError> {
    Ok(zstd::stream::encode_all(Cursor::new(bytes), level)?)
}

/// Feasible fixed-width comparison: frequent byte values get one-byte IDs and
/// unknown bytes use an escape plus the original byte.  It is a comparison
/// path only; arbitrary-bit data uses the first-stage reference codec.
pub fn fixed_id_zstd(bytes: &[u8], level: i32) -> Result<Vec<u8>, CompressionError> {
    let mut counts = [0u64; 256];
    for byte in bytes {
        counts[*byte as usize] += 1;
    }
    let mut values = (0u16..=255)
        .map(|value| (counts[value as usize], value as u8))
        .collect::<Vec<_>>();
    values.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    let dictionary = values
        .into_iter()
        .take(255)
        .map(|(_, value)| value)
        .collect::<Vec<_>>();
    let mut ids = [u16::MAX; 256];
    for (index, byte) in dictionary.iter().enumerate() {
        ids[*byte as usize] = index as u16;
    }
    let mut encoded = Vec::with_capacity(bytes.len() * 2);
    for byte in bytes {
        if ids[*byte as usize] == u16::MAX {
            encoded.push(255);
            encoded.push(*byte);
        } else {
            encoded.push(ids[*byte as usize] as u8);
        }
    }
    let mut with_header = dictionary;
    with_header.extend_from_slice(&encoded);
    Ok(zstd::stream::encode_all(Cursor::new(with_header), level)?)
}

pub fn measure(
    identity: SourceIdentity,
    bits: &BitBuffer,
    config: &CompressionConfig,
    ranges: &[BitRange],
) -> Result<CompressionMeasurements, CompressionError> {
    let raw_bytes = bits.byte_len() as u64;
    let raw_zstd_start = Instant::now();
    let raw_zstd = direct_zstd(&bits.to_bytes(), config.zstd_level)?;
    let raw_zstd_ms = raw_zstd_start.elapsed().as_millis();
    let fixed_started = Instant::now();
    let fixed = fixed_id_zstd(&bits.to_bytes(), config.zstd_level)?;
    let fixed_id_zstd_ms = fixed_started.elapsed().as_millis();
    let (store, timings) = CompressionStore::compress_timed(identity, bits, config)?;
    let full_started = Instant::now();
    let full = store.restore_all()?;
    let full_restore_ms = full_started.elapsed().as_millis();
    let full_restore_sha256 = sha256_hex(&full.bits.to_bytes());
    let full_restore_verified =
        full.bits == *bits && full_restore_sha256 == store.source_identity.sha256;
    if !full_restore_verified {
        return Err(CompressionError::Invalid(
            "full restore differs from source bits".to_string(),
        ));
    }
    let mut range_measurements = Vec::new();
    for range in ranges {
        let started = Instant::now();
        let restored = store.restore_range(*range)?;
        range_measurements.push(RangeMeasurement {
            requested_start_bit: range.start,
            requested_end_bit: range.end,
            frames_read: restored.frames_read,
            physical_read_bytes: restored.physical_bytes_read,
            expanded_bytes: restored.expanded_bytes,
            restored_bytes: restored.bits.byte_len() as u64,
            elapsed_us: started.elapsed().as_micros(),
        });
    }
    let header_bytes = serde_json::to_vec(&store.header)?;
    let dictionary_bytes = store.dictionary_bytes();
    let code_table_bytes = store.code_table_bytes();
    let stage1_encoded_bytes = store.stage1_encoded_bytes();
    let position_index_bytes = store.position_index_bytes();
    let stage1_total_bytes = header_bytes.len() as u64 + stage1_encoded_bytes;
    let stage2_payload_bytes = store
        .frames
        .iter()
        .map(|frame| frame.payload.len() as u64)
        .sum::<u64>();
    let stage2_total_bytes =
        header_bytes.len() as u64 + stage2_payload_bytes + position_index_bytes;
    let total_held_bytes = stage2_total_bytes;
    Ok(CompressionMeasurements {
        raw_bytes,
        valid_bits: bits.bit_len,
        dictionary_bytes,
        code_table_bytes,
        stage1_encoded_bytes,
        stage1_total_bytes,
        stage2_payload_bytes,
        stage2_total_bytes,
        position_index_bytes,
        total_held_bytes,
        raw_zstd_bytes: raw_zstd.len() as u64,
        fixed_id_zstd_bytes: fixed.len() as u64,
        raw_zstd_ms,
        fixed_id_zstd_ms,
        dictionary_generation: store.header.dictionary_generation.clone(),
        code_table_generation: store.header.code_table_generation.clone(),
        representation_generation: store.representation_generation.clone(),
        dictionary_generation_ms: timings.dictionary_generation_ms,
        stage1_encode_ms: timings.stage1_encode_ms,
        stage2_compress_ms: timings.stage2_compress_ms,
        full_restore_ms,
        full_restore_sha256,
        full_restore_verified,
        peak_rss_kb: peak_rss_kb(),
        range_measurements,
    })
}

fn peak_rss_kb() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    text.lines()
        .find(|line| line.starts_with("VmHWM:"))
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(bits: &BitBuffer) -> SourceIdentity {
        SourceIdentity {
            sha256: sha256_hex(&bits.to_bytes()),
            byte_len: bits.byte_len() as u64,
            valid_bit_len: bits.bit_len,
            bit_order: bits.order,
        }
    }

    #[test]
    fn first_and_second_stage_restore_arbitrary_non_aligned_bits() {
        let bits = BitBuffer::from_bit_values(
            &[1, 0, 1, 1, 0, 1, 1, 0, 1, 0, 1, 1, 0, 1, 1, 0, 1],
            BitOrder::Msb0,
        )
        .unwrap();
        let config = CompressionConfig {
            frame_token_limit: 3,
            ..CompressionConfig::default()
        };
        let store = CompressionStore::compress(identity(&bits), &bits, &config).unwrap();
        assert_eq!(store.restore_all().unwrap().bits, bits);
        assert_eq!(
            store
                .restore_range(BitRange::new(2, 15).unwrap())
                .unwrap()
                .bits,
            bits.slice(BitRange::new(2, 15).unwrap()).unwrap()
        );
        let reloaded = CompressionStore::from_json_bytes(&store.to_json_bytes().unwrap()).unwrap();
        assert_eq!(reloaded.restore_all().unwrap().bits, bits);
    }

    #[test]
    fn empty_and_high_entropy_inputs_restore() {
        let empty = BitBuffer::empty(BitOrder::Msb0);
        let store =
            CompressionStore::compress(identity(&empty), &empty, &CompressionConfig::default())
                .unwrap();
        assert_eq!(store.restore_all().unwrap().bits, empty);
        let data = (0..=255u8).collect::<Vec<_>>();
        let bits = BitBuffer::from_bytes(data, 2048, BitOrder::Msb0).unwrap();
        let config = CompressionConfig {
            frame_token_limit: 16,
            ..CompressionConfig::default()
        };
        let store = CompressionStore::compress(identity(&bits), &bits, &config).unwrap();
        assert_eq!(store.restore_all().unwrap().bits, bits);
        let partial = store.restore_range(BitRange::new(0, 64).unwrap()).unwrap();
        assert!(partial.frames_read < store.frames.len() as u32);
    }

    #[test]
    fn corruption_is_rejected() {
        let bits = BitBuffer::from_bytes(vec![0xaa; 64], 512, BitOrder::Msb0).unwrap();
        let mut store =
            CompressionStore::compress(identity(&bits), &bits, &CompressionConfig::default())
                .unwrap();
        store.frames[0].payload[0] ^= 1;
        assert!(store.restore_all().is_err());
    }
}
