use crate::bits::{BitBuffer, BitError, BitOrder, BitRange};
use crate::search::FmIndex;
use crate::source::{sha256_hex, SourceIdentity};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::Cursor;
use std::time::Instant;

const LITERAL_ZERO: u16 = 0;
const LITERAL_ONE: u16 = 1;
const DICTIONARY_TOKEN_BASE: u16 = 2;
const STAGE1_FRAME_CODEC: &str = "stage1-bits+zstd";
const RAW_FRAME_CODEC: &str = "raw-bytes+zstd";
const SEARCH_BLOOM_WORDS: usize = 4;
type RankedCandidate = (i128, u64, BitPattern);
type TokenSpan = (u16, u64, u64);
type HierarchicalResult = (Vec<BitPattern>, Vec<TokenSpan>, Vec<CodeEntry>);

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum PartitionStrategy {
    GreedyLongest,
    #[default]
    ActualCostDp,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct CompressionConfig {
    pub max_dictionary_entries: usize,
    pub max_pattern_bits: u8,
    pub min_frequency: u64,
    pub max_scan_bits: u64,
    pub frame_token_limit: usize,
    pub frame_byte_limit: Option<usize>,
    pub range_timing_repetitions: usize,
    pub zstd_level: i32,
    pub partition_strategy: PartitionStrategy,
    pub max_optimization_iterations: usize,
    pub build_direct_search_index: bool,
}

impl Default for CompressionConfig {
    fn default() -> Self {
        Self {
            max_dictionary_entries: 64,
            max_pattern_bits: 32,
            min_frequency: 2,
            max_scan_bits: u64::MAX,
            frame_token_limit: 32_768,
            frame_byte_limit: None,
            range_timing_repetitions: 1,
            zstd_level: 3,
            partition_strategy: PartitionStrategy::ActualCostDp,
            max_optimization_iterations: 6,
            build_direct_search_index: true,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BitPattern {
    pub value: u64,
    pub bit_len: u8,
    #[serde(default)]
    pub references: Vec<u16>,
}

impl BitPattern {
    fn matches(&self, bits: &BitBuffer, start: u64) -> Result<bool, BitError> {
        if start + self.bit_len as u64 > bits.bit_len {
            return Ok(false);
        }
        Ok(bits.read_bits(start, self.bit_len)? == self.value)
    }

    fn as_bits(&self) -> Result<BitBuffer, BitError> {
        if !self.references.is_empty() {
            return Err(BitError::TooLarge);
        }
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
    /// Empty means the original v1 artifact codec (stage1-bits+zstd).
    #[serde(default)]
    pub payload_codec: String,
    #[serde(default)]
    pub search_bloom: Vec<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CompressionStore {
    pub format: String,
    pub source_identity: SourceIdentity,
    pub representation_generation: String,
    pub header: StageOneHeader,
    pub frames: Vec<CompressionFrame>,
    /// Runtime-only derived index. Existing JSON artifacts intentionally omit it.
    #[serde(skip, default)]
    pub fm_index: Option<FmIndex>,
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

#[derive(Clone, Debug, Default)]
pub struct CompressionTimings {
    pub dictionary_generation_ms: u128,
    pub stage1_encode_ms: u128,
    pub stage2_compress_ms: u128,
    pub direct_search_index_build_ms: u128,
    pub direct_search_index_bytes: u64,
    pub stage1_reference_encoded_bytes: u64,
    pub stage1_reference_total_bytes: u64,
    pub optimization_history: Vec<OptimizationIteration>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct OptimizationIteration {
    pub iteration: usize,
    pub dictionary_entries: usize,
    pub token_count: u64,
    pub encoded_bits: u64,
    pub dictionary_bytes: u64,
    pub code_table_bytes: u64,
    pub total_estimated_bytes: u64,
    pub repeated_state: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DictionaryCandidateStats {
    pub requested_entries: usize,
    pub scan_bits: u64,
    pub max_pattern_bits: u8,
    pub eligible_candidates: usize,
    pub selected_entries: usize,
    pub selected_frequency: u64,
    pub selected_gross_source_bits: u64,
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
    pub dictionary_reference_entries: u64,
    pub dictionary_reference_bytes: u64,
    pub code_table_bytes: u64,
    pub stage1_encoded_bytes: u64,
    pub stage1_total_bytes: u64,
    pub stage2_payload_bytes: u64,
    pub stage2_total_bytes: u64,
    pub stage2_codec: String,
    pub stage2_frame_encoded_bytes: u64,
    pub frame_token_limit: usize,
    pub frame_byte_limit: Option<usize>,
    pub frame_count: u64,
    pub frame_input_bytes: Vec<u64>,
    pub frame_physical_bytes: Vec<u64>,
    pub bloom_statistics: BloomStatistics,
    pub direct_search_index_build_ms: u128,
    pub direct_search_index_bytes: u64,
    pub persisted_direct_search_index_bytes: u64,
    pub total_with_persisted_direct_search_index_bytes: u64,
    pub position_index_bytes: u64,
    pub search_index_bytes: u64,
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
    pub partition_strategy: PartitionStrategy,
    pub optimization_history: Vec<OptimizationIteration>,
    pub full_restore_ms: u128,
    pub full_restore_sha256: String,
    pub full_restore_verified: bool,
    pub peak_rss_kb: Option<u64>,
    pub range_measurements: Vec<RangeMeasurement>,
    pub range_timing_statistics: Vec<RangeTimingStatistics>,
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
pub struct RangeTimingStatistics {
    pub requested_start_bit: u64,
    pub requested_end_bit: u64,
    pub repetitions: usize,
    pub cold_first_us: u128,
    pub warm_p50_us: Option<u128>,
    pub warm_p95_us: Option<u128>,
    pub warm_p99_us: Option<u128>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct BloomStatistics {
    pub bits_per_frame: u64,
    pub frame_count: u64,
    pub registered_window_count: u64,
    pub set_bit_count: u64,
    pub total_bit_count: u64,
    pub occupancy_ratio: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CompressedSearchResult {
    pub needle_bits: u64,
    pub matches_bit_starts: Vec<u64>,
    pub frames_scanned: u32,
    pub physical_bytes_read: u64,
    pub expanded_bytes: u64,
    #[serde(default)]
    pub search_mode: String,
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
    if config.frame_byte_limit == Some(0) {
        return Err(CompressionError::Invalid(
            "frame_byte_limit must be non-zero when present".to_string(),
        ));
    }
    if config.range_timing_repetitions == 0 {
        return Err(CompressionError::Invalid(
            "range_timing_repetitions must be non-zero".to_string(),
        ));
    }
    Ok(())
}

fn candidate_score(frequency: u64, bit_len: u8) -> i128 {
    frequency as i128 * bit_len as i128 - 32
}

const SEARCH_BLOOM_LENGTHS: [u8; 8] = [8, 16, 24, 32, 40, 48, 56, 64];

fn search_bloom_hash(bit_len: u8, value: u64) -> (u64, u64) {
    let mut state = value ^ ((bit_len as u64) << 56) ^ 0x9e37_79b9_7f4a_7c15;
    state = (state ^ (state >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    state = (state ^ (state >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    let first = state ^ (state >> 31);
    let second_state = state.rotate_left(29) ^ 0x517c_c1b7_2722_0a95;
    let second = second_state ^ (second_state >> 31);
    (first, second)
}

fn set_search_bloom(bloom: &mut [u64], bit_len: u8, value: u64) {
    let (first, second) = search_bloom_hash(bit_len, value);
    let bit_count = (bloom.len() * 64) as u64;
    let first = first % bit_count;
    let second = second % bit_count;
    bloom[first as usize / 64] |= 1u64 << (first % 64);
    bloom[second as usize / 64] |= 1u64 << (second % 64);
}

fn search_bloom_might_contain(bloom: &[u64], bit_len: u8, value: u64) -> bool {
    if bloom.is_empty() {
        return false;
    }
    let (first, second) = search_bloom_hash(bit_len, value);
    let bit_count = (bloom.len() * 64) as u64;
    let first = first % bit_count;
    let second = second % bit_count;
    (bloom[first as usize / 64] & (1u64 << (first % 64))) != 0
        && (bloom[second as usize / 64] & (1u64 << (second % 64))) != 0
}

fn build_search_bloom(
    bits: &BitBuffer,
    input_bit_start: u64,
    input_bit_end: u64,
) -> Result<Vec<u64>, CompressionError> {
    let mut bloom = vec![0u64; SEARCH_BLOOM_WORDS];
    for bit_len in SEARCH_BLOOM_LENGTHS {
        if bits.bit_len < bit_len as u64 || input_bit_start >= bits.bit_len {
            continue;
        }
        let last_start = input_bit_end.min(bits.bit_len - bit_len as u64 + 1);
        if input_bit_start >= last_start {
            continue;
        }
        let mask = if bit_len == 64 {
            u64::MAX
        } else {
            (1u64 << bit_len) - 1
        };
        let mut window = bits.read_bits(input_bit_start, bit_len)?;
        for start in input_bit_start..last_start {
            if start > input_bit_start {
                window = ((window << 1) & mask) | bits.get_bit(start + bit_len as u64 - 1)? as u64;
            }
            set_search_bloom(&mut bloom, bit_len, window);
        }
    }
    Ok(bloom)
}

fn ranked_dictionary_candidates(
    bits: &BitBuffer,
    config: &CompressionConfig,
) -> Result<(u64, Vec<RankedCandidate>), CompressionError> {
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
                BitPattern {
                    value,
                    bit_len,
                    references: Vec::new(),
                },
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
    Ok((scan_bits, ranked))
}

fn select_dictionary(
    bits: &BitBuffer,
    config: &CompressionConfig,
) -> Result<Vec<BitPattern>, CompressionError> {
    let (_, mut ranked) = ranked_dictionary_candidates(bits, config)?;
    ranked.truncate(config.max_dictionary_entries);
    Ok(ranked.into_iter().map(|(_, _, pattern)| pattern).collect())
}

pub fn dictionary_candidate_stats(
    bits: &BitBuffer,
    config: &CompressionConfig,
    requested_entries: &[usize],
) -> Result<Vec<DictionaryCandidateStats>, CompressionError> {
    let (scan_bits, ranked) = ranked_dictionary_candidates(bits, config)?;
    let eligible_candidates = ranked.len();
    Ok(requested_entries
        .iter()
        .map(|requested| {
            let selected = ranked.len().min(*requested);
            let selected_slice = &ranked[..selected];
            DictionaryCandidateStats {
                requested_entries: *requested,
                scan_bits,
                max_pattern_bits: config.max_pattern_bits,
                eligible_candidates,
                selected_entries: selected,
                selected_frequency: selected_slice
                    .iter()
                    .map(|(_, frequency, _)| *frequency)
                    .sum(),
                selected_gross_source_bits: selected_slice
                    .iter()
                    .map(|(_, frequency, pattern)| *frequency * pattern.bit_len as u64)
                    .sum(),
            }
        })
        .collect())
}

fn tokenize(
    bits: &BitBuffer,
    dictionary: &[BitPattern],
) -> Result<Vec<TokenSpan>, CompressionError> {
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

#[derive(Clone, Copy)]
struct DpPredecessor {
    start: u64,
    token: u16,
    candidate: Option<usize>,
}

fn fixed_code_width(symbol_count: usize) -> u64 {
    ((symbol_count + 2).max(2) as f64).log2().ceil() as u64
}

fn code_length_costs(dictionary_len: usize, code_table: Option<&[CodeEntry]>) -> HashMap<u16, u64> {
    let fixed = fixed_code_width(dictionary_len);
    let mut costs = (0..dictionary_len + DICTIONARY_TOKEN_BASE as usize)
        .map(|token| (token as u16, fixed))
        .collect::<HashMap<_, _>>();
    if let Some(table) = code_table {
        for entry in table {
            costs.insert(entry.token, entry.code.len() as u64);
        }
    }
    costs
}

fn prefer_dp_predecessor(
    new_candidate: Option<usize>,
    old_candidate: Option<usize>,
    dictionary: &[BitPattern],
) -> bool {
    match (new_candidate, old_candidate) {
        (Some(new_index), Some(old_index)) => dictionary[new_index]
            .bit_len
            .cmp(&dictionary[old_index].bit_len)
            .then_with(|| old_index.cmp(&new_index))
            .is_gt(),
        (Some(_), None) => true,
        (None, Some(_)) | (None, None) => false,
    }
}

fn tokenize_actual_cost_dp(
    bits: &BitBuffer,
    dictionary: &[BitPattern],
    code_table: Option<&[CodeEntry]>,
) -> Result<Vec<TokenSpan>, CompressionError> {
    let costs = code_length_costs(dictionary.len(), code_table);
    let mut lookup = HashMap::<(u8, u64), usize>::with_capacity(dictionary.len());
    let mut max_pattern_bits = 1u8;
    for (index, pattern) in dictionary.iter().enumerate() {
        lookup.insert((pattern.bit_len, pattern.value), index);
        max_pattern_bits = max_pattern_bits.max(pattern.bit_len);
    }
    let mut best = vec![u64::MAX; bits.bit_len as usize + 1];
    let mut previous = vec![None::<DpPredecessor>; bits.bit_len as usize + 1];
    best[0] = 0;
    for position in 0..bits.bit_len {
        let current = best[position as usize];
        if current == u64::MAX {
            continue;
        }
        let literal = bits.get_bit(position)? as u16;
        let literal_cost = current + costs[&literal];
        let literal_end = position + 1;
        let literal_replace = literal_cost < best[literal_end as usize]
            || (literal_cost == best[literal_end as usize]
                && prefer_dp_predecessor(
                    None,
                    previous[literal_end as usize].and_then(|pred| pred.candidate),
                    dictionary,
                ));
        if literal_replace {
            best[literal_end as usize] = literal_cost;
            previous[literal_end as usize] = Some(DpPredecessor {
                start: position,
                token: literal,
                candidate: None,
            });
        }

        let mut value = 0u64;
        for length in 1..=max_pattern_bits {
            let end = position + length as u64;
            if end > bits.bit_len {
                break;
            }
            value = (value << 1) | bits.get_bit(end - 1)? as u64;
            if length < 2 {
                continue;
            }
            let Some(&candidate_index) = lookup.get(&(length, value)) else {
                continue;
            };
            let token = candidate_index as u16 + DICTIONARY_TOKEN_BASE;
            let candidate_cost = current + costs[&token];
            let replace = candidate_cost < best[end as usize]
                || (candidate_cost == best[end as usize]
                    && prefer_dp_predecessor(
                        Some(candidate_index),
                        previous[end as usize].and_then(|pred| pred.candidate),
                        dictionary,
                    ));
            if replace {
                best[end as usize] = candidate_cost;
                previous[end as usize] = Some(DpPredecessor {
                    start: position,
                    token,
                    candidate: Some(candidate_index),
                });
            }
        }
    }
    if best[bits.bit_len as usize] == u64::MAX {
        return Err(CompressionError::Invalid(
            "actual-cost DP did not reach source end".to_string(),
        ));
    }
    let mut tokens = Vec::new();
    let mut end = bits.bit_len;
    while end > 0 {
        let predecessor = previous[end as usize].ok_or_else(|| {
            CompressionError::Invalid("actual-cost DP predecessor missing".to_string())
        })?;
        tokens.push((predecessor.token, predecessor.start, end));
        end = predecessor.start;
    }
    tokens.reverse();
    Ok(tokens)
}

fn remap_used_dictionary(
    tokens: &[TokenSpan],
    dictionary: &[BitPattern],
) -> Result<(Vec<BitPattern>, Vec<TokenSpan>), CompressionError> {
    let mut remap = vec![None; dictionary.len()];
    let mut compact = Vec::new();
    for (token, _, _) in tokens {
        if *token < DICTIONARY_TOKEN_BASE {
            continue;
        }
        let old_index = (*token - DICTIONARY_TOKEN_BASE) as usize;
        let pattern = dictionary.get(old_index).ok_or_else(|| {
            CompressionError::Invalid("DP token refers to missing dictionary entry".to_string())
        })?;
        if remap[old_index].is_none() {
            let new_index = compact.len() as u16;
            remap[old_index] = Some(new_index);
            compact.push(pattern.clone());
        }
    }
    let mut normalized = Vec::with_capacity(tokens.len());
    for (token, start, end) in tokens {
        if *token < DICTIONARY_TOKEN_BASE {
            normalized.push((*token, *start, *end));
        } else {
            let old_index = (*token - DICTIONARY_TOKEN_BASE) as usize;
            let new_index = remap[old_index].ok_or_else(|| {
                CompressionError::Invalid("dictionary remap entry missing".to_string())
            })?;
            normalized.push((new_index + DICTIONARY_TOKEN_BASE, *start, *end));
        }
    }
    Ok((compact, normalized))
}

fn hierarchy_bit_len(dictionary: &[BitPattern], token: u16) -> Result<u16, CompressionError> {
    if token < DICTIONARY_TOKEN_BASE {
        return Ok(1);
    }
    let index = (token - DICTIONARY_TOKEN_BASE) as usize;
    let entry = dictionary.get(index).ok_or_else(|| {
        CompressionError::Invalid("hierarchical dictionary reference is missing".to_string())
    })?;
    if entry.references.is_empty() {
        return Ok(entry.bit_len as u16);
    }
    let mut length = 0u16;
    for reference in &entry.references {
        length = length
            .checked_add(hierarchy_bit_len(dictionary, *reference)?)
            .ok_or_else(|| {
                CompressionError::Invalid("hierarchical bit length overflow".to_string())
            })?;
    }
    Ok(length)
}

fn hierarchical_optimize(
    base_dictionary: &[BitPattern],
    base_tokens: &[TokenSpan],
    config: &CompressionConfig,
) -> Result<HierarchicalResult, CompressionError> {
    let mut dictionary = base_dictionary.to_vec();
    let mut tokens = base_tokens.to_vec();
    let mut code_table = build_codes(&tokens);
    let mut best_dictionary = dictionary.clone();
    let mut best_tokens = tokens.clone();
    let mut best_code_table = code_table.clone();
    let mut best_total = serde_json::to_vec(&best_dictionary)?.len() as u64
        + serde_json::to_vec(&best_code_table)?.len() as u64
        + encode_tokens(&best_tokens, &best_code_table)?.0.byte_len() as u64;
    let maximum_entries = config.max_dictionary_entries;

    while dictionary.len() < maximum_entries {
        let mut pair_frequency = HashMap::<(u16, u16), u64>::new();
        for pair in tokens.windows(2) {
            if pair[0].2 == pair[1].1 {
                *pair_frequency.entry((pair[0].0, pair[1].0)).or_default() += 1;
            }
        }
        let costs = code_length_costs(dictionary.len(), Some(&code_table));
        let mut candidates = pair_frequency
            .into_iter()
            .filter(|(_, frequency)| *frequency >= 2)
            .filter_map(|((left, right), frequency)| {
                let bit_len = hierarchy_bit_len(&dictionary, left)
                    .ok()?
                    .checked_add(hierarchy_bit_len(&dictionary, right).ok()?)?;
                (bit_len <= 64).then_some((left, right, frequency, bit_len))
            })
            .filter_map(|(left, right, frequency, bit_len)| {
                let left_cost = *costs.get(&left)?;
                let right_cost = *costs.get(&right)?;
                let new_cost = fixed_code_width(dictionary.len() + 1);
                let saving = (left_cost + right_cost).saturating_sub(new_cost) * frequency;
                let metadata = serde_json::to_vec(&BitPattern {
                    value: 0,
                    bit_len: bit_len as u8,
                    references: vec![left, right],
                })
                .ok()?
                .len() as u64;
                (saving > metadata).then(|| (saving - metadata, left, right, frequency, bit_len))
            })
            .collect::<Vec<_>>();
        candidates.sort_by(|left, right| {
            right
                .0
                .cmp(&left.0)
                .then_with(|| right.3.cmp(&left.3))
                .then_with(|| left.1.cmp(&right.1))
                .then_with(|| left.2.cmp(&right.2))
        });
        let Some((_, left, right, _, bit_len)) = candidates.into_iter().next() else {
            break;
        };
        let token = DICTIONARY_TOKEN_BASE + dictionary.len() as u16;
        dictionary.push(BitPattern {
            value: 0,
            bit_len: bit_len as u8,
            references: vec![left, right],
        });
        let mut replaced = Vec::with_capacity(tokens.len());
        let mut index = 0usize;
        while index < tokens.len() {
            if index + 1 < tokens.len()
                && tokens[index].0 == left
                && tokens[index + 1].0 == right
                && tokens[index].2 == tokens[index + 1].1
            {
                replaced.push((token, tokens[index].1, tokens[index + 1].2));
                index += 2;
            } else {
                replaced.push(tokens[index]);
                index += 1;
            }
        }
        if replaced.len() == tokens.len() {
            dictionary.pop();
            break;
        }
        tokens = replaced;
        code_table = build_codes(&tokens);
        let encoded_bytes = encode_tokens(&tokens, &code_table)?.0.byte_len() as u64;
        let total = serde_json::to_vec(&dictionary)?.len() as u64
            + serde_json::to_vec(&code_table)?.len() as u64
            + encoded_bytes;
        if total < best_total {
            best_total = total;
            best_dictionary = dictionary.clone();
            best_tokens = tokens.clone();
            best_code_table = code_table.clone();
        }
    }
    Ok((best_dictionary, best_tokens, best_code_table))
}

#[derive(Clone)]
enum HuffmanNode {
    Leaf(u16),
    Branch(Box<HuffmanNode>, Box<HuffmanNode>),
}

fn build_codes(tokens: &[TokenSpan]) -> Vec<CodeEntry> {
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
    tokens: &[TokenSpan],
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

fn stage_one_greedy(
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
    let (dictionary, tokens, code_table) = hierarchical_optimize(&dictionary, &tokens, config)?;
    let stage1_encode_started = Instant::now();
    let dictionary_generation = generation_id("dictionary", &dictionary)?;
    let code_table_generation = generation_id("code-table", &code_table)?;
    let (encoded_bits, encoded_tokens) = encode_tokens(&tokens, &code_table)?;
    let stage1_encode_ms = stage1_encode_started.elapsed().as_millis();
    Ok((
        StageOneResult {
            header: StageOneHeader {
                format: if dictionary.iter().any(|entry| !entry.references.is_empty()) {
                    "pig-stage1-reference-v2".to_string()
                } else {
                    "pig-stage1-reference-v1".to_string()
                },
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

fn stage_one_actual_cost_dp(
    bits: &BitBuffer,
    config: &CompressionConfig,
) -> Result<(StageOneResult, u128, u128, Vec<OptimizationIteration>), CompressionError> {
    validate_config(config)?;
    let dictionary_started = Instant::now();
    let mut dictionary = select_dictionary(bits, config)?;
    let mut code_table: Option<Vec<CodeEntry>> = None;
    let mut seen_states = HashSet::new();
    let mut history = Vec::new();
    let mut best_total_bytes = u64::MAX;
    let mut best_encoded_bits = u64::MAX;
    let mut best_dictionary = Vec::new();
    let mut best_tokens = Vec::new();
    let iterations = config.max_optimization_iterations.max(1);

    for iteration in 0..iterations {
        let provisional = tokenize_actual_cost_dp(bits, &dictionary, code_table.as_deref())?;
        let (normalized_dictionary, tokens) = remap_used_dictionary(&provisional, &dictionary)?;
        dictionary = normalized_dictionary;
        let candidate_code_table = build_codes(&tokens);
        let (encoded_bits, _) = encode_tokens(&tokens, &candidate_code_table)?;
        let dictionary_bytes = serde_json::to_vec(&dictionary)?.len() as u64;
        let code_table_bytes = serde_json::to_vec(&candidate_code_table)?.len() as u64;
        let encoded_bytes = encoded_bits.byte_len() as u64;
        let total_estimated_bytes = dictionary_bytes + code_table_bytes + encoded_bytes;
        let state_id = sha256_hex(&serde_json::to_vec(&(
            &dictionary,
            &candidate_code_table,
            &tokens,
        ))?);
        let repeated_state = !seen_states.insert(state_id);
        history.push(OptimizationIteration {
            iteration,
            dictionary_entries: dictionary.len(),
            token_count: tokens.len() as u64,
            encoded_bits: encoded_bits.bit_len,
            dictionary_bytes,
            code_table_bytes,
            total_estimated_bytes,
            repeated_state,
        });
        if total_estimated_bytes < best_total_bytes
            || (total_estimated_bytes == best_total_bytes
                && encoded_bits.bit_len < best_encoded_bits)
        {
            best_total_bytes = total_estimated_bytes;
            best_encoded_bits = encoded_bits.bit_len;
            best_dictionary = dictionary.clone();
            best_tokens = tokens.clone();
        }
        code_table = Some(candidate_code_table);
        if repeated_state {
            break;
        }
    }

    let dictionary_generation_ms = dictionary_started.elapsed().as_millis();
    let stage1_encode_started = Instant::now();
    let (best_dictionary, best_tokens, best_code_table) =
        hierarchical_optimize(&best_dictionary, &best_tokens, config)?;
    let dictionary_generation = generation_id("dictionary", &best_dictionary)?;
    let code_table_generation = generation_id("code-table", &best_code_table)?;
    let (encoded_bits, encoded_tokens) = encode_tokens(&best_tokens, &best_code_table)?;
    let stage1_encode_ms = stage1_encode_started.elapsed().as_millis();
    Ok((
        StageOneResult {
            header: StageOneHeader {
                format: if best_dictionary
                    .iter()
                    .any(|entry| !entry.references.is_empty())
                {
                    "pig-stage1-reference-v2".to_string()
                } else {
                    "pig-stage1-reference-v1".to_string()
                },
                original_bit_len: bits.bit_len,
                original_bit_order: bits.order,
                dictionary: best_dictionary,
                code_table: best_code_table,
                token_count: best_tokens.len() as u64,
                dictionary_generation,
                code_table_generation,
            },
            encoded_bits,
            tokens: encoded_tokens,
        },
        dictionary_generation_ms,
        stage1_encode_ms,
        history,
    ))
}

fn stage_one(
    bits: &BitBuffer,
    config: &CompressionConfig,
) -> Result<(StageOneResult, u128, u128, Vec<OptimizationIteration>), CompressionError> {
    match config.partition_strategy {
        PartitionStrategy::GreedyLongest => {
            let (stage, dictionary_generation_ms, stage1_encode_ms) =
                stage_one_greedy(bits, config)?;
            Ok((
                stage,
                dictionary_generation_ms,
                stage1_encode_ms,
                Vec::new(),
            ))
        }
        PartitionStrategy::ActualCostDp => {
            let (stage, dictionary_generation_ms, stage1_encode_ms, history) =
                stage_one_actual_cost_dp(bits, config)?;
            Ok((stage, dictionary_generation_ms, stage1_encode_ms, history))
        }
    }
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

fn expand_dictionary_entry(
    header: &StageOneHeader,
    index: usize,
    cache: &mut [Option<BitBuffer>],
    active: &mut [bool],
) -> Result<BitBuffer, CompressionError> {
    if let Some(bits) = cache.get(index).and_then(Option::as_ref) {
        return Ok(bits.clone());
    }
    if active.get(index).copied().unwrap_or(false) {
        return Err(CompressionError::Invalid(
            "cyclic hierarchical dictionary reference".to_string(),
        ));
    }
    let entry = header
        .dictionary
        .get(index)
        .ok_or_else(|| CompressionError::Invalid("dictionary token is missing".to_string()))?;
    if let Some(active_entry) = active.get_mut(index) {
        *active_entry = true;
    }
    let expanded = if entry.references.is_empty() {
        entry.as_bits()?
    } else {
        let mut bits = BitBuffer::empty(header.original_bit_order);
        for reference in &entry.references {
            match *reference {
                LITERAL_ZERO | LITERAL_ONE => bits.push_bit(*reference as u8)?,
                value if value >= DICTIONARY_TOKEN_BASE => {
                    let referenced_index = (value - DICTIONARY_TOKEN_BASE) as usize;
                    bits.push_bits(&expand_dictionary_entry(
                        header,
                        referenced_index,
                        cache,
                        active,
                    )?)?;
                }
                _ => {
                    return Err(CompressionError::Invalid(
                        "unknown hierarchical dictionary reference".to_string(),
                    ));
                }
            }
        }
        if bits.bit_len != entry.bit_len as u64 {
            return Err(CompressionError::Invalid(
                "hierarchical dictionary bit length mismatch".to_string(),
            ));
        }
        bits
    };
    if let Some(active_entry) = active.get_mut(index) {
        *active_entry = false;
    }
    if let Some(cached_entry) = cache.get_mut(index) {
        *cached_entry = Some(expanded.clone());
    }
    Ok(expanded)
}

fn expand_tokens(header: &StageOneHeader, tokens: &[u16]) -> Result<BitBuffer, CompressionError> {
    let mut output = BitBuffer::empty(header.original_bit_order);
    let mut cache = vec![None; header.dictionary.len()];
    let mut active = vec![false; header.dictionary.len()];
    for token in tokens {
        match *token {
            LITERAL_ZERO | LITERAL_ONE => output.push_bit(*token as u8)?,
            value if value >= DICTIONARY_TOKEN_BASE => {
                let index = (value - DICTIONARY_TOKEN_BASE) as usize;
                output.push_bits(&expand_dictionary_entry(
                    header,
                    index,
                    &mut cache,
                    &mut active,
                )?)?;
            }
            _ => return Err(CompressionError::Invalid("unknown token".to_string())),
        }
    }
    Ok(output)
}

fn frame_codec(frame: &CompressionFrame) -> &str {
    if frame.payload_codec.is_empty() {
        STAGE1_FRAME_CODEC
    } else {
        &frame.payload_codec
    }
}

fn frame_index_bytes(frames: &[CompressionFrame]) -> u64 {
    serde_json::to_vec(&frames.iter().map(|frame| &frame.index).collect::<Vec<_>>())
        .map_or(0, |bytes| bytes.len() as u64)
}

fn frame_search_index_bytes(frames: &[CompressionFrame]) -> u64 {
    frames
        .iter()
        .map(|frame| (frame.search_bloom.len() * std::mem::size_of::<u64>()) as u64)
        .sum()
}

fn estimated_store_bytes(
    header: &StageOneHeader,
    frames: &[CompressionFrame],
) -> Result<u64, CompressionError> {
    Ok(serde_json::to_vec(header)?.len() as u64
        + frames
            .iter()
            .map(|frame| frame.payload.len() as u64)
            .sum::<u64>()
        + frame_index_bytes(frames)
        + frame_search_index_bytes(frames))
}

fn frame_token_ranges(
    stage: &StageOneResult,
    config: &CompressionConfig,
) -> Result<Vec<(usize, usize)>, CompressionError> {
    if stage.tokens.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(byte_limit) = config.frame_byte_limit {
        let mut ranges = Vec::new();
        let mut start = 0usize;
        while start < stage.tokens.len() {
            let start_byte = stage.tokens[start].input_start / 8;
            let mut end = start + 1;
            while end < stage.tokens.len() {
                let end_byte = stage.tokens[end - 1].input_end.div_ceil(8);
                if end_byte - start_byte > byte_limit as u64 {
                    break;
                }
                end += 1;
            }
            ranges.push((start, end));
            start = end;
        }
        Ok(ranges)
    } else {
        Ok((0..stage.tokens.len())
            .step_by(config.frame_token_limit)
            .map(|start| {
                (
                    start,
                    (start + config.frame_token_limit).min(stage.tokens.len()),
                )
            })
            .collect())
    }
}

fn raw_zstd_frames(
    bits: &BitBuffer,
    stage: &StageOneResult,
    config: &CompressionConfig,
) -> Result<Vec<CompressionFrame>, CompressionError> {
    let source_bytes = bits.to_bytes();
    let mut frames = Vec::new();
    let mut physical_offset = 0u64;
    for (ordinal, (token_start, token_end)) in
        frame_token_ranges(stage, config)?.into_iter().enumerate()
    {
        let chunk = &stage.tokens[token_start..token_end];
        let first = chunk.first().expect("non-empty chunk");
        let last = chunk.last().expect("non-empty chunk");
        let byte_start = (first.input_start / 8) as usize;
        let byte_end = last.input_end.div_ceil(8) as usize;
        let raw_encoded = source_bytes.get(byte_start..byte_end).ok_or_else(|| {
            CompressionError::Invalid("raw frame byte range is invalid".to_string())
        })?;
        let payload = zstd::stream::encode_all(Cursor::new(raw_encoded), config.zstd_level)?;
        let index = FrameIndexEntry {
            ordinal: ordinal as u32,
            token_start: token_start as u64,
            token_count: chunk.len() as u64,
            input_bit_start: first.input_start,
            input_bit_end: last.input_end,
            encoded_bit_len: (raw_encoded.len() as u64) * 8,
            physical_offset,
            physical_len: payload.len() as u64,
        };
        physical_offset += payload.len() as u64;
        frames.push(CompressionFrame {
            index,
            encoded_sha256: sha256_hex(raw_encoded),
            payload_sha256: sha256_hex(&payload),
            payload,
            payload_codec: RAW_FRAME_CODEC.to_string(),
            search_bloom: build_search_bloom(bits, first.input_start, last.input_end)?,
        });
    }
    Ok(frames)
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
        let (stage, dictionary_generation_ms, stage1_encode_ms, optimization_history) =
            stage_one(bits, config)?;
        let mut stage1_frames = Vec::new();
        let mut physical_offset = 0u64;
        let stage2_started = Instant::now();
        for (ordinal, (token_start, token_end)) in
            frame_token_ranges(&stage, config)?.into_iter().enumerate()
        {
            let chunk = &stage.tokens[token_start..token_end];
            let first = chunk.first().expect("non-empty chunk");
            let last = chunk.last().expect("non-empty chunk");
            let encoded = stage
                .encoded_bits
                .slice(BitRange::new(first.code_start, last.code_end)?)?;
            let raw_encoded = encoded.to_bytes();
            let payload = zstd::stream::encode_all(Cursor::new(&raw_encoded), config.zstd_level)?;
            let index = FrameIndexEntry {
                ordinal: ordinal as u32,
                token_start: token_start as u64,
                token_count: chunk.len() as u64,
                input_bit_start: first.input_start,
                input_bit_end: last.input_end,
                encoded_bit_len: encoded.bit_len,
                physical_offset,
                physical_len: payload.len() as u64,
            };
            physical_offset += payload.len() as u64;
            stage1_frames.push(CompressionFrame {
                index,
                payload_sha256: sha256_hex(&payload),
                encoded_sha256: sha256_hex(&raw_encoded),
                payload,
                payload_codec: STAGE1_FRAME_CODEC.to_string(),
                search_bloom: build_search_bloom(bits, first.input_start, last.input_end)?,
            });
        }
        let stage1_reference_encoded_bytes = stage1_frames
            .iter()
            .map(|frame| frame.index.encoded_bit_len.div_ceil(8))
            .sum::<u64>();
        let stage1_reference_total_bytes =
            serde_json::to_vec(&stage.header)?.len() as u64 + stage1_reference_encoded_bytes;
        let raw_frames = raw_zstd_frames(bits, &stage, config)?;
        let selected_raw = estimated_store_bytes(&stage.header, &raw_frames)?
            < estimated_store_bytes(&stage.header, &stage1_frames)?;
        let frames = if selected_raw {
            raw_frames
        } else {
            stage1_frames
        };
        let stage2_compress_ms = stage2_started.elapsed().as_millis();
        let direct_search_started = Instant::now();
        let fm_index =
            if config.build_direct_search_index {
                Some(FmIndex::build(bits).map_err(|error| {
                    CompressionError::Invalid(format!("FM-index build: {error}"))
                })?)
            } else {
                None
            };
        let direct_search_index_build_ms = direct_search_started.elapsed().as_millis();
        let direct_search_index_bytes = fm_index.as_ref().map_or(0, FmIndex::memory_bytes);
        let representation_generation = generation_id(
            "representation",
            &(
                &stage.header,
                &frames.iter().map(|frame| &frame.index).collect::<Vec<_>>(),
                frames.first().map(frame_codec),
            ),
        )?;
        let store = Self {
            format: "pig-stage2-zstd-frames-v2".to_string(),
            source_identity: identity,
            representation_generation,
            header: stage.header,
            frames,
            fm_index,
        };
        store.validate()?;
        Ok((
            store,
            CompressionTimings {
                dictionary_generation_ms,
                stage1_encode_ms,
                stage2_compress_ms,
                direct_search_index_build_ms,
                direct_search_index_bytes,
                stage1_reference_encoded_bytes,
                stage1_reference_total_bytes,
                optimization_history,
            },
        ))
    }

    fn validate_index(&self) -> Result<(), CompressionError> {
        if self.header.format != "pig-stage1-reference-v1"
            && self.header.format != "pig-stage1-reference-v2"
        {
            return Err(CompressionError::Invalid(
                "unsupported stage1 format".to_string(),
            ));
        }
        if self.format != "pig-stage2-zstd-frames-v1" && self.format != "pig-stage2-zstd-frames-v2"
        {
            return Err(CompressionError::Invalid(
                "unsupported stage2 format".to_string(),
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
            let codec = frame_codec(frame);
            if codec != STAGE1_FRAME_CODEC && codec != RAW_FRAME_CODEC {
                return Err(CompressionError::Invalid(format!(
                    "unsupported frame codec {codec}"
                )));
            }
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
            if codec == RAW_FRAME_CODEC {
                let byte_start = index.input_bit_start / 8;
                let byte_end = index.input_bit_end.div_ceil(8);
                if index.encoded_bit_len != (byte_end - byte_start) * 8 {
                    return Err(CompressionError::Invalid(
                        "raw frame byte coverage mismatch".to_string(),
                    ));
                }
            }
        }
        if previous_token_end != self.header.token_count
            || (self.header.token_count > 0 && previous_input_end != self.header.original_bit_len)
        {
            return Err(CompressionError::Invalid(
                "frame coverage does not match header".to_string(),
            ));
        }
        validate_code_table(&self.header.code_table)?;
        let mut dictionary_cache = vec![None; self.header.dictionary.len()];
        let mut dictionary_active = vec![false; self.header.dictionary.len()];
        for (index, pattern) in self.header.dictionary.iter().enumerate() {
            if pattern.bit_len == 0 || pattern.bit_len > 64 {
                return Err(CompressionError::Invalid(format!(
                    "invalid dictionary entry {index}"
                )));
            }
            if pattern.references.is_empty()
                && pattern.bit_len < 64
                && pattern.value >= (1u64 << pattern.bit_len)
            {
                return Err(CompressionError::Invalid(format!(
                    "dictionary value overflows entry {index}"
                )));
            }
            for reference in &pattern.references {
                if *reference >= DICTIONARY_TOKEN_BASE
                    && (*reference - DICTIONARY_TOKEN_BASE) as usize >= index
                {
                    return Err(CompressionError::Invalid(format!(
                        "hierarchical dictionary entry {index} references a future entry"
                    )));
                }
                if *reference > LITERAL_ONE && *reference < DICTIONARY_TOKEN_BASE {
                    return Err(CompressionError::Invalid(
                        "invalid hierarchical literal reference".to_string(),
                    ));
                }
            }
            expand_dictionary_entry(
                &self.header,
                index,
                &mut dictionary_cache,
                &mut dictionary_active,
            )?;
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

    fn expand_frame(&self, frame: &CompressionFrame) -> Result<BitBuffer, CompressionError> {
        let decoded = self.decode_frame_payload(frame)?;
        let index = &frame.index;
        match frame_codec(frame) {
            STAGE1_FRAME_CODEC => {
                let encoded =
                    BitBuffer::from_bytes(decoded, index.encoded_bit_len, BitOrder::Msb0)?;
                let tokens = decode_frame_tokens(&self.header, &encoded, index.token_count)?;
                let expanded = expand_tokens(&self.header, &tokens)?;
                if expanded.bit_len != index.input_bit_end - index.input_bit_start {
                    return Err(CompressionError::Invalid(
                        "frame input coverage mismatch".to_string(),
                    ));
                }
                Ok(expanded)
            }
            RAW_FRAME_CODEC => {
                let raw = BitBuffer::from_bytes(
                    decoded,
                    index.encoded_bit_len,
                    self.source_identity.bit_order,
                )?;
                let local_start = index.input_bit_start % 8;
                let local_end = local_start + index.input_bit_end - index.input_bit_start;
                let expanded = raw.slice(BitRange::new(local_start, local_end)?)?;
                if expanded.bit_len != index.input_bit_end - index.input_bit_start {
                    return Err(CompressionError::Invalid(
                        "raw frame input coverage mismatch".to_string(),
                    ));
                }
                Ok(expanded)
            }
            codec => Err(CompressionError::Invalid(format!(
                "unsupported frame codec {codec}"
            ))),
        }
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
            let expanded = self.expand_frame(frame)?;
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

    pub fn from_json_bytes_with_search_index(
        bytes: &[u8],
        search_index_bytes: &[u8],
    ) -> Result<Self, CompressionError> {
        Self::from_json_bytes_with_search_index_bound(bytes, search_index_bytes, None)
    }

    /// Reload a sidecar and, when a live SourceStore is available, bind it to
    /// that store's registration generation without changing the JSON artifact.
    pub fn from_json_bytes_with_search_index_bound(
        bytes: &[u8],
        search_index_bytes: &[u8],
        expected_source_generation: Option<&str>,
    ) -> Result<Self, CompressionError> {
        let mut store: Self = serde_json::from_slice(bytes)?;
        if let Some(expected) = expected_source_generation {
            store.source_identity.source_generation = Some(expected.to_string());
        }
        let (index, persisted_source_generation) = FmIndex::from_persisted_bytes_with_generation(
            &store.source_identity,
            &store.representation_generation,
            search_index_bytes,
        )
        .map_err(CompressionError::Invalid)?;
        if expected_source_generation.is_none() {
            store.source_identity.source_generation = Some(persisted_source_generation);
        }
        store.fm_index = Some(index);
        store.validate()?;
        Ok(store)
    }

    pub fn direct_search_index_sidecar_bytes(&self) -> Result<Vec<u8>, CompressionError> {
        self.fm_index.as_ref().map_or_else(
            || Ok(Vec::new()),
            |index| {
                index
                    .to_persisted_bytes(&self.source_identity, &self.representation_generation)
                    .map_err(CompressionError::Invalid)
            },
        )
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
        frame_index_bytes(&self.frames)
    }

    pub fn search_index_bytes(&self) -> u64 {
        frame_search_index_bytes(&self.frames)
    }

    pub fn bloom_statistics(&self) -> BloomStatistics {
        let bits_per_frame = (SEARCH_BLOOM_WORDS * 64) as u64;
        let set_bit_count = self
            .frames
            .iter()
            .flat_map(|frame| frame.search_bloom.iter())
            .map(|word| word.count_ones() as u64)
            .sum::<u64>();
        let total_bit_count = bits_per_frame * self.frames.len() as u64;
        let registered_window_count = self
            .frames
            .iter()
            .map(|frame| {
                SEARCH_BLOOM_LENGTHS
                    .iter()
                    .map(|length| {
                        let span = frame
                            .index
                            .input_bit_end
                            .saturating_sub(frame.index.input_bit_start);
                        span.saturating_sub((*length as u64).saturating_sub(1))
                    })
                    .sum::<u64>()
            })
            .sum();
        BloomStatistics {
            bits_per_frame,
            frame_count: self.frames.len() as u64,
            registered_window_count,
            set_bit_count,
            total_bit_count,
            occupancy_ratio: if total_bit_count == 0 {
                0.0
            } else {
                set_bit_count as f64 / total_bit_count as f64
            },
        }
    }

    pub fn storage_codec(&self) -> &str {
        self.frames
            .first()
            .map(frame_codec)
            .unwrap_or(STAGE1_FRAME_CODEC)
    }

    /// Search a short exact bit pattern while decoding only frames selected by
    /// the deterministic Bloom prefilter. Unsupported needle lengths and old
    /// artifacts without the index retain the complete-scan fallback.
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
        if let Some(index) = &self.fm_index {
            let matches_bit_starts = index
                .search(needle)
                .map_err(|error| CompressionError::Invalid(format!("FM-index search: {error}")))?;
            return Ok(CompressedSearchResult {
                needle_bits: needle.bit_len,
                matches_bit_starts,
                frames_scanned: 0,
                physical_bytes_read: 0,
                expanded_bytes: 0,
                search_mode: "fm-index".to_string(),
            });
        }
        let needle_value = needle.read_bits(0, needle.bit_len as u8)?;
        let mask = if needle.bit_len == 64 {
            u64::MAX
        } else {
            (1u64 << needle.bit_len) - 1
        };
        let bloom_usable = SEARCH_BLOOM_LENGTHS.contains(&(needle.bit_len as u8))
            && self
                .frames
                .iter()
                .any(|frame| frame.search_bloom.iter().any(|word| *word != 0));
        let mut selected = vec![!bloom_usable; self.frames.len()];
        if bloom_usable {
            for (index, frame) in self.frames.iter().enumerate() {
                if !search_bloom_might_contain(
                    &frame.search_bloom,
                    needle.bit_len as u8,
                    needle_value,
                ) {
                    continue;
                }
                selected[index] = true;
                let required_end = frame
                    .index
                    .input_bit_end
                    .saturating_add(needle.bit_len.saturating_sub(1));
                let mut extension = index + 1;
                while extension < self.frames.len()
                    && self.frames[extension].index.input_bit_start < required_end
                {
                    selected[extension] = true;
                    extension += 1;
                }
            }
        }
        let mut rolling = 0u64;
        let mut seen = 0u64;
        let mut result = CompressedSearchResult {
            needle_bits: needle.bit_len,
            matches_bit_starts: Vec::new(),
            frames_scanned: 0,
            physical_bytes_read: 0,
            expanded_bytes: 0,
            search_mode: if bloom_usable {
                "frame-bloom".to_string()
            } else {
                "frame-full-scan".to_string()
            },
        };
        for (frame_index, frame) in self.frames.iter().enumerate() {
            if !selected[frame_index] {
                rolling = 0;
                seen = 0;
                continue;
            }
            let expanded = self.expand_frame(frame)?;
            for position in 0..expanded.bit_len {
                rolling = ((rolling << 1) | expanded.get_bit(position)? as u64) & mask;
                seen += 1;
                if seen >= needle.bit_len && rolling == needle_value {
                    result
                        .matches_bit_starts
                        .push(frame.index.input_bit_start + position + 1 - needle.bit_len);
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

fn percentile(samples: &mut [u128], percent: usize) -> Option<u128> {
    if samples.is_empty() {
        return None;
    }
    samples.sort_unstable();
    let rank = (samples.len() * percent).div_ceil(100).saturating_sub(1);
    samples.get(rank).copied()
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
    let mut range_timing_statistics = Vec::new();
    for range in ranges {
        let mut warm_samples = Vec::new();
        let mut first_restored = None;
        let mut first_elapsed_us = 0;
        for repetition in 0..config.range_timing_repetitions {
            let started = Instant::now();
            let restored = store.restore_range(*range)?;
            let elapsed_us = started.elapsed().as_micros();
            if repetition == 0 {
                first_elapsed_us = elapsed_us;
                first_restored = Some(restored);
            } else {
                warm_samples.push(elapsed_us);
            }
        }
        let restored = first_restored.ok_or_else(|| {
            CompressionError::Invalid("range timing did not produce a first sample".to_string())
        })?;
        if restored.bits != bits.slice(*range)? {
            return Err(CompressionError::Invalid(
                "range restore differs from source bits".to_string(),
            ));
        }
        range_measurements.push(RangeMeasurement {
            requested_start_bit: range.start,
            requested_end_bit: range.end,
            frames_read: restored.frames_read,
            physical_read_bytes: restored.physical_bytes_read,
            expanded_bytes: restored.expanded_bytes,
            restored_bytes: restored.bits.byte_len() as u64,
            elapsed_us: first_elapsed_us,
        });
        range_timing_statistics.push(RangeTimingStatistics {
            requested_start_bit: range.start,
            requested_end_bit: range.end,
            repetitions: config.range_timing_repetitions,
            cold_first_us: first_elapsed_us,
            warm_p50_us: percentile(&mut warm_samples.clone(), 50),
            warm_p95_us: percentile(&mut warm_samples.clone(), 95),
            warm_p99_us: percentile(&mut warm_samples, 99),
        });
    }
    let header_bytes = serde_json::to_vec(&store.header)?;
    let dictionary_bytes = store.dictionary_bytes();
    let dictionary_reference_entries = store
        .header
        .dictionary
        .iter()
        .filter(|entry| !entry.references.is_empty())
        .count() as u64;
    let dictionary_reference_bytes = serde_json::to_vec(
        &store
            .header
            .dictionary
            .iter()
            .filter(|entry| !entry.references.is_empty())
            .collect::<Vec<_>>(),
    )?
    .len() as u64;
    let code_table_bytes = store.code_table_bytes();
    let stage1_encoded_bytes = timings.stage1_reference_encoded_bytes;
    let position_index_bytes = store.position_index_bytes();
    let stage1_total_bytes = timings.stage1_reference_total_bytes;
    let stage2_payload_bytes = store
        .frames
        .iter()
        .map(|frame| frame.payload.len() as u64)
        .sum::<u64>();
    let stage2_total_bytes = header_bytes.len() as u64
        + stage2_payload_bytes
        + position_index_bytes
        + store.search_index_bytes();
    let total_held_bytes = stage2_total_bytes;
    let persisted_direct_search_index_bytes =
        store.direct_search_index_sidecar_bytes()?.len() as u64;
    let total_with_persisted_direct_search_index_bytes =
        total_held_bytes + persisted_direct_search_index_bytes;
    Ok(CompressionMeasurements {
        raw_bytes,
        valid_bits: bits.bit_len,
        dictionary_bytes,
        dictionary_reference_entries,
        dictionary_reference_bytes,
        code_table_bytes,
        stage1_encoded_bytes,
        stage1_total_bytes,
        stage2_payload_bytes,
        stage2_total_bytes,
        stage2_codec: store.storage_codec().to_string(),
        stage2_frame_encoded_bytes: store.stage1_encoded_bytes(),
        frame_token_limit: config.frame_token_limit,
        frame_byte_limit: config.frame_byte_limit,
        frame_count: store.frames.len() as u64,
        frame_input_bytes: store
            .frames
            .iter()
            .map(|frame| (frame.index.input_bit_end - frame.index.input_bit_start).div_ceil(8))
            .collect(),
        frame_physical_bytes: store
            .frames
            .iter()
            .map(|frame| frame.index.physical_len)
            .collect(),
        bloom_statistics: store.bloom_statistics(),
        direct_search_index_build_ms: timings.direct_search_index_build_ms,
        direct_search_index_bytes: timings.direct_search_index_bytes,
        persisted_direct_search_index_bytes,
        total_with_persisted_direct_search_index_bytes,
        position_index_bytes,
        search_index_bytes: store.search_index_bytes(),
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
        partition_strategy: config.partition_strategy.clone(),
        optimization_history: timings.optimization_history,
        full_restore_ms,
        full_restore_sha256,
        full_restore_verified,
        peak_rss_kb: peak_rss_kb(),
        range_measurements,
        range_timing_statistics,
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
            source_generation: None,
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

    #[test]
    fn bloom_search_matches_independent_scan_and_old_artifacts_fallback() {
        let mut bytes = vec![0xde_u8, 0xad_u8];
        bytes.extend(
            (0..32)
                .flat_map(|_| [0xaa_u8, 0x55_u8, 0xaa_u8, 0x55_u8])
                .collect::<Vec<_>>(),
        );
        let bits =
            BitBuffer::from_bytes(bytes.clone(), (bytes.len() * 8) as u64, BitOrder::Msb0).unwrap();
        let config = CompressionConfig {
            frame_token_limit: 2,
            ..CompressionConfig::default()
        };
        let store = CompressionStore::compress(identity(&bits), &bits, &config).unwrap();
        assert_eq!(store.storage_codec(), STAGE1_FRAME_CODEC);
        let needle = BitBuffer::from_bytes(vec![0xde, 0xad], 16, BitOrder::Msb0).unwrap();
        let expected = (0..=bits.bit_len - needle.bit_len)
            .filter(|start| bits.read_bits(*start, 16).unwrap() == needle.read_bits(0, 16).unwrap())
            .collect::<Vec<_>>();
        let indexed = store.search_bits(&needle).unwrap();
        assert_eq!(indexed.matches_bit_starts, expected);
        assert!(indexed.frames_scanned < store.frames.len() as u32);

        let mut old_json: serde_json::Value =
            serde_json::from_slice(&store.to_json_bytes().unwrap()).unwrap();
        old_json["format"] = serde_json::Value::String("pig-stage2-zstd-frames-v1".to_string());
        for frame in old_json["frames"].as_array_mut().unwrap() {
            let object = frame.as_object_mut().unwrap();
            object.remove("payload_codec");
            object.remove("search_bloom");
        }
        let old_store =
            CompressionStore::from_json_bytes(&serde_json::to_vec(&old_json).unwrap()).unwrap();
        let fallback = old_store.search_bits(&needle).unwrap();
        assert_eq!(fallback.matches_bit_starts, expected);
        assert_eq!(fallback.frames_scanned, old_store.frames.len() as u32);
    }

    #[test]
    fn raw_frame_codec_round_trips_non_aligned_lsb0_source() {
        let mut bytes = Vec::with_capacity(4096);
        let mut state = 0x1234_5678u32;
        for _ in 0..4096 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            bytes.push(state as u8);
        }
        let source = BitBuffer::from_bytes(bytes, 4096 * 8, BitOrder::Lsb0)
            .unwrap()
            .slice(BitRange::new(3, 4096 * 8 - 5).unwrap())
            .unwrap();
        let store =
            CompressionStore::compress(identity(&source), &source, &CompressionConfig::default())
                .unwrap();
        assert_eq!(store.storage_codec(), RAW_FRAME_CODEC);
        assert_eq!(store.restore_all().unwrap().bits, source);

        let needle = source.slice(BitRange::new(11, 43).unwrap()).unwrap();
        let result = store.search_bits(&needle).unwrap();
        let expected = (0..=source.bit_len - needle.bit_len)
            .filter(|start| {
                source.read_bits(*start, needle.bit_len as u8).unwrap()
                    == needle.read_bits(0, needle.bit_len as u8).unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(result.matches_bit_starts, expected);
    }

    #[test]
    fn byte_limited_frames_are_bounded_and_restore() {
        let source_bytes = (0..=255u8).cycle().take(4096).collect::<Vec<_>>();
        let bits = BitBuffer::from_bytes(source_bytes, 4096 * 8, BitOrder::Msb0).unwrap();
        let config = CompressionConfig {
            frame_byte_limit: Some(128),
            ..CompressionConfig::default()
        };
        let store = CompressionStore::compress(identity(&bits), &bits, &config).unwrap();
        assert!(store.frames.len() > 1);
        assert!(store.frames.iter().all(|frame| {
            (frame.index.input_bit_end - frame.index.input_bit_start).div_ceil(8) <= 129
        }));
        assert_eq!(store.restore_all().unwrap().bits, bits);
        let reloaded = CompressionStore::from_json_bytes(&store.to_json_bytes().unwrap()).unwrap();
        assert!(reloaded.fm_index.is_none());
        assert_eq!(reloaded.restore_all().unwrap().bits, bits);
        let needle = bits.slice(BitRange::new(3, 67).unwrap()).unwrap();
        let indexed = store.search_bits(&needle).unwrap();
        let fallback = reloaded.search_bits(&needle).unwrap();
        assert_eq!(indexed.matches_bit_starts, fallback.matches_bit_starts);
        assert_eq!(fallback.search_mode, "frame-bloom");
    }

    #[test]
    fn persisted_search_sidecar_rehydrates_and_rejects_stale_data() {
        let bits = BitBuffer::from_bytes(vec![0xde, 0xad, 0xde, 0xad], 32, BitOrder::Msb0).unwrap();
        let store =
            CompressionStore::compress(identity(&bits), &bits, &CompressionConfig::default())
                .unwrap();
        assert!(store.fm_index.is_some());
        let artifact = store.to_json_bytes().unwrap();
        let artifact_value: serde_json::Value = serde_json::from_slice(&artifact).unwrap();
        assert!(artifact_value["source_identity"]
            .as_object()
            .unwrap()
            .get("source_generation")
            .is_none());
        let sidecar = store.direct_search_index_sidecar_bytes().unwrap();
        let reloaded =
            CompressionStore::from_json_bytes_with_search_index(&artifact, &sidecar).unwrap();
        let needle = BitBuffer::from_bytes(vec![0xde], 8, BitOrder::Msb0).unwrap();
        let result = reloaded.search_bits(&needle).unwrap();
        assert_eq!(result.search_mode, "fm-index");
        assert_eq!(result.matches_bit_starts, vec![0, 16]);

        let mut corrupted = sidecar.clone();
        *corrupted.last_mut().unwrap() ^= 1;
        assert!(
            CompressionStore::from_json_bytes_with_search_index(&artifact, &corrupted).is_err()
        );

        let mut stale = serde_json::from_slice::<serde_json::Value>(&artifact).unwrap();
        stale["source_identity"]["sha256"] = serde_json::Value::String("0".repeat(64));
        let stale_artifact = serde_json::to_vec(&stale).unwrap();
        assert!(
            CompressionStore::from_json_bytes_with_search_index(&stale_artifact, &sidecar).is_err()
        );

        let mut generation_one_store = store.clone();
        generation_one_store.source_identity.source_generation =
            Some("original:registration-one".to_string());
        let generation_artifact = generation_one_store.to_json_bytes().unwrap();
        let generation_sidecar = generation_one_store
            .direct_search_index_sidecar_bytes()
            .unwrap();
        assert!(CompressionStore::from_json_bytes_with_search_index_bound(
            &generation_artifact,
            &generation_sidecar,
            Some("original:registration-two"),
        )
        .is_err());
        assert!(CompressionStore::from_json_bytes_with_search_index_bound(
            &generation_artifact,
            &generation_sidecar,
            Some("original:registration-one"),
        )
        .is_ok());
    }
}
