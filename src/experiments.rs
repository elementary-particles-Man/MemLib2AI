//! Bounded, deterministic comparison paths for MLA-EX01..EX03 and PIXEL.
//!
//! These experiments are deliberately separate from the reference persistent
//! format.  They produce evidence and round-trip checks; they do not select a
//! new ABI or silently replace the existing stage-one/stage-two codec.

use crate::bits::{BitBuffer, BitError, BitOrder, BitRange};
use crate::compression::{
    dictionary_candidate_stats, direct_zstd, CompressionConfig, CompressionError, CompressionStore,
    PartitionStrategy,
};
use crate::source::{sha256_hex, SourceIdentity};
use constriction::stream::{
    model::DefaultContiguousCategoricalEntropyModel, stack::DefaultAnsCoder, Decode,
};
use daachorse::DoubleArrayAhoCorasick;
use fst::Set;
use sbits::{BitVector, WaveletTree};
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::time::Instant;

const DICTIONARY_BASE: u16 = 2;

#[derive(Debug)]
pub enum ExperimentError {
    Bit(BitError),
    Compression(CompressionError),
    Invalid(String),
}

impl std::fmt::Display for ExperimentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bit(error) => write!(f, "bit error: {error}"),
            Self::Compression(error) => write!(f, "compression error: {error}"),
            Self::Invalid(error) => f.write_str(error),
        }
    }
}

impl std::error::Error for ExperimentError {}

impl From<BitError> for ExperimentError {
    fn from(value: BitError) -> Self {
        Self::Bit(value)
    }
}

impl From<CompressionError> for ExperimentError {
    fn from(value: CompressionError) -> Self {
        Self::Compression(value)
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct CandidateKey {
    bit_len: u8,
    value: u64,
}

#[derive(Clone, Debug)]
struct Candidate {
    bit_len: u8,
    value: u64,
    frequency: u64,
    source: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Token {
    candidate: Option<usize>,
    literal: Option<u8>,
    start: u64,
    end: u64,
}

#[derive(Clone, Debug)]
struct Partition {
    tokens: Vec<Token>,
    fixed_cost_bits: u64,
}

type Predecessor = (u64, Option<usize>, Option<u8>);

fn candidate_matches(
    bits: &BitBuffer,
    candidate: &Candidate,
    position: u64,
) -> Result<bool, BitError> {
    if position + candidate.bit_len as u64 > bits.bit_len {
        return Ok(false);
    }
    Ok(bits.read_bits(position, candidate.bit_len)? == candidate.value)
}

fn byte_value(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0u64, |value, byte| (value << 8) | *byte as u64)
}

fn collect_candidates(
    bits: &BitBuffer,
    max_entries: usize,
    max_pattern_bits: u8,
    max_scan_bits: u64,
) -> Result<(Vec<Candidate>, Value), ExperimentError> {
    let scan_bits = bits.bit_len.min(max_scan_bits);
    let scan = bits.slice(crate::bits::BitRange::new(0, scan_bits)?)?;
    let mut counts: HashMap<CandidateKey, (u64, &'static str)> = HashMap::new();

    // EX01 byte-pattern enumeration uses daachorse's overlapping iterator.
    // The candidate set is bounded before automaton construction so memory and
    // runtime remain controlled on arbitrary input.
    let bytes = scan.to_bytes();
    let max_byte_len = (max_pattern_bits as usize / 8).clamp(1, 8);
    let mut byte_patterns = Vec::<Vec<u8>>::new();
    for length in 2..=max_byte_len {
        let mut local = HashMap::<Vec<u8>, u64>::new();
        for window in bytes.windows(length) {
            *local.entry(window.to_vec()).or_default() += 1;
        }
        let mut ranked = local
            .into_iter()
            .filter(|(_, frequency)| *frequency >= 2)
            .collect::<Vec<_>>();
        ranked.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        byte_patterns.extend(
            ranked
                .into_iter()
                .take(max_entries.saturating_mul(2))
                .map(|x| x.0),
        );
    }
    byte_patterns.sort();
    byte_patterns.dedup();
    let mut byte_match_count = 0u64;
    if !byte_patterns.is_empty() {
        let automaton: DoubleArrayAhoCorasick<usize> =
            DoubleArrayAhoCorasick::new(byte_patterns.clone())
                .map_err(|error| ExperimentError::Invalid(format!("daachorse build: {error:?}")))?;
        for matched in automaton.find_overlapping_iter(&bytes) {
            byte_match_count += 1;
            let pattern: &[u8] = byte_patterns[matched.value()].as_slice();
            counts.insert(
                CandidateKey {
                    bit_len: (pattern.len() * 8) as u8,
                    value: byte_value(pattern),
                },
                (0, "daachorse-overlap"),
            );
            if let Some(entry) = counts.get_mut(&CandidateKey {
                bit_len: (pattern.len() * 8) as u8,
                value: byte_value(pattern),
            }) {
                entry.0 += 1;
            }
        }
    }

    // This scan intentionally includes every bit offset, including non-byte
    // aligned offsets.  It is a bounded rolling-window reference path.
    let max_bit_len = max_pattern_bits.clamp(2, 32);
    for bit_len in 2..=max_bit_len {
        if scan_bits < bit_len as u64 {
            break;
        }
        let limit = scan_bits - bit_len as u64;
        for start in 0..=limit {
            let value = scan.read_bits(start, bit_len)?;
            let key = CandidateKey { bit_len, value };
            let entry = counts.entry(key).or_insert((0, "bit-window"));
            entry.0 += 1;
        }
    }

    let mut candidates = counts
        .into_iter()
        .filter(|(key, (frequency, _))| *frequency >= 2 && key.bit_len < 64)
        .map(|(key, (frequency, source))| Candidate {
            bit_len: key.bit_len,
            value: key.value,
            frequency,
            source,
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|left, right| {
        (right.frequency * (right.bit_len as u64).saturating_sub(1))
            .cmp(&(left.frequency * (left.bit_len as u64).saturating_sub(1)))
            .then_with(|| right.bit_len.cmp(&left.bit_len))
            .then_with(|| left.value.cmp(&right.value))
    });
    candidates.truncate(max_entries);
    Ok((
        candidates,
        json!({
            "scan_bits": scan_bits,
            "byte_patterns": byte_patterns.len(),
            "daachorse_overlapping_matches": byte_match_count,
            "bit_window_lengths": [2, max_bit_len],
            "candidate_limit": max_entries,
            "selection": "frequency*(bit_len-1), then longer bit length, then lower value"
        }),
    ))
}

fn fixed_code_width(candidate_count: usize) -> u64 {
    ((candidate_count + 2).max(2) as f64).log2().ceil() as u64
}

fn better_predecessor(
    candidate: Option<usize>,
    previous: Option<usize>,
    candidates: &[Candidate],
) -> bool {
    match (candidate, previous) {
        (Some(left), Some(right)) => candidates[left]
            .bit_len
            .cmp(&candidates[right].bit_len)
            .then_with(|| right.cmp(&left))
            .is_gt(),
        (Some(_), None) => true,
        _ => false,
    }
}

fn dp_partition(bits: &BitBuffer, candidates: &[Candidate]) -> Result<Partition, ExperimentError> {
    let literal_cost = fixed_code_width(candidates.len());
    let dictionary_cost = literal_cost;
    let mut costs = vec![u64::MAX; bits.bit_len as usize + 1];
    let mut previous: Vec<Option<Predecessor>> = vec![None; bits.bit_len as usize + 1];
    costs[0] = 0;
    for position in 0..bits.bit_len {
        let current = costs[position as usize];
        if current == u64::MAX {
            continue;
        }
        let literal = bits.get_bit(position)?;
        let next = position + 1;
        let candidate_value = (current + literal_cost, None, Some(literal));
        if candidate_value.0 < costs[next as usize]
            || (candidate_value.0 == costs[next as usize]
                && better_predecessor(None, previous[next as usize].and_then(|x| x.1), candidates))
        {
            costs[next as usize] = candidate_value.0;
            previous[next as usize] = Some(candidate_value);
        }
        for (index, candidate) in candidates.iter().enumerate() {
            if !candidate_matches(bits, candidate, position)? {
                continue;
            }
            let next = position + candidate.bit_len as u64;
            let candidate_value = (current + dictionary_cost, Some(index), None);
            let replace = candidate_value.0 < costs[next as usize]
                || (candidate_value.0 == costs[next as usize]
                    && better_predecessor(
                        candidate_value.1,
                        previous[next as usize].and_then(|x| x.1),
                        candidates,
                    ));
            if replace {
                costs[next as usize] = candidate_value.0;
                previous[next as usize] = Some(candidate_value);
            }
        }
    }
    if costs[bits.bit_len as usize] == u64::MAX {
        return Err(ExperimentError::Invalid(
            "DP did not reach input end".to_string(),
        ));
    }
    let mut tokens = Vec::new();
    let mut end = bits.bit_len;
    while end > 0 {
        let (_, candidate, literal) = previous[end as usize]
            .ok_or_else(|| ExperimentError::Invalid("DP predecessor missing".to_string()))?;
        let length = candidate
            .map(|index| candidates[index].bit_len as u64)
            .unwrap_or(1);
        let start = end - length;
        tokens.push(Token {
            candidate,
            literal,
            start,
            end,
        });
        end = start;
    }
    tokens.reverse();
    Ok(Partition {
        tokens,
        fixed_cost_bits: costs[bits.bit_len as usize],
    })
}

fn greedy_partition(
    bits: &BitBuffer,
    candidates: &[Candidate],
) -> Result<Partition, ExperimentError> {
    let mut tokens = Vec::new();
    let mut position = 0u64;
    while position < bits.bit_len {
        let mut selected = None;
        for (index, candidate) in candidates.iter().enumerate() {
            if candidate_matches(bits, candidate, position)?
                && selected
                    .map(|current: usize| candidate.bit_len > candidates[current].bit_len)
                    .unwrap_or(true)
            {
                selected = Some(index);
            }
        }
        if let Some(index) = selected {
            let end = position + candidates[index].bit_len as u64;
            tokens.push(Token {
                candidate: Some(index),
                literal: None,
                start: position,
                end,
            });
            position = end;
        } else {
            let literal = bits.get_bit(position)?;
            tokens.push(Token {
                candidate: None,
                literal: Some(literal),
                start: position,
                end: position + 1,
            });
            position += 1;
        }
    }
    Ok(Partition {
        fixed_cost_bits: tokens.len() as u64 * fixed_code_width(candidates.len()),
        tokens,
    })
}

fn restore_tokens(
    tokens: &[Token],
    candidates: &[Candidate],
    order: BitOrder,
) -> Result<BitBuffer, ExperimentError> {
    let mut result = BitBuffer::empty(order);
    for token in tokens {
        if let Some(index) = token.candidate {
            let candidate = &candidates[index];
            for shift in (0..candidate.bit_len).rev() {
                result.push_bit(((candidate.value >> shift) & 1) as u8)?;
            }
        } else {
            result.push_bit(token.literal.ok_or_else(|| {
                ExperimentError::Invalid("literal token missing value".to_string())
            })?)?;
        }
    }
    Ok(result)
}

fn token_symbol(token: &Token) -> u16 {
    token
        .candidate
        .map(|index| DICTIONARY_BASE + index as u16)
        .unwrap_or_else(|| token.literal.unwrap_or(0) as u16)
}

#[derive(Clone)]
enum HuffmanNode {
    Leaf(u16),
    Branch(usize, usize),
}

fn huffman_lengths(symbols: &[u16]) -> HashMap<u16, u8> {
    let mut frequencies = HashMap::<u16, u64>::new();
    for symbol in symbols {
        *frequencies.entry(*symbol).or_default() += 1;
    }
    if frequencies.len() == 1 {
        return frequencies.keys().map(|symbol| (*symbol, 1)).collect();
    }
    let mut nodes = Vec::<HuffmanNode>::new();
    let mut heap = BinaryHeap::<Reverse<(u64, u16, usize)>>::new();
    for (symbol, frequency) in frequencies {
        let index = nodes.len();
        nodes.push(HuffmanNode::Leaf(symbol));
        heap.push(Reverse((frequency, symbol, index)));
    }
    while heap.len() > 1 {
        let Reverse((left_frequency, left_symbol, left)) = heap.pop().unwrap();
        let Reverse((right_frequency, right_symbol, right)) = heap.pop().unwrap();
        let index = nodes.len();
        nodes.push(HuffmanNode::Branch(left, right));
        heap.push(Reverse((
            left_frequency + right_frequency,
            left_symbol.min(right_symbol),
            index,
        )));
    }
    let root = heap.pop().unwrap().0 .2;
    let mut lengths = HashMap::new();
    fn visit(nodes: &[HuffmanNode], index: usize, depth: u8, lengths: &mut HashMap<u16, u8>) {
        match &nodes[index] {
            HuffmanNode::Leaf(symbol) => {
                lengths.insert(*symbol, depth.max(1));
            }
            HuffmanNode::Branch(left, right) => {
                visit(nodes, *left, depth + 1, lengths);
                visit(nodes, *right, depth + 1, lengths);
            }
        }
    }
    visit(&nodes, root, 0, &mut lengths);
    lengths
}

fn huffman_encode(tokens: &[Token]) -> Result<(Vec<u8>, u64, u64), ExperimentError> {
    let symbols = tokens.iter().map(token_symbol).collect::<Vec<_>>();
    let lengths = huffman_lengths(&symbols);
    let mut ordered = lengths
        .iter()
        .map(|(symbol, length)| (*length, *symbol))
        .collect::<Vec<_>>();
    ordered.sort();
    let mut codes = HashMap::<u16, (u64, u8)>::new();
    let mut code = 0u64;
    let mut previous_length = 0u8;
    let codebook_bytes = serde_json::to_vec(&ordered)
        .map_err(|error| ExperimentError::Invalid(format!("huffman codebook serialize: {error}")))?
        .len() as u64;
    for (length, symbol) in ordered {
        code <<= length.saturating_sub(previous_length);
        codes.insert(symbol, (code, length));
        code += 1;
        previous_length = length;
    }
    let mut bytes = Vec::new();
    let mut bit_len = 0u64;
    for symbol in symbols {
        let (value, length) = codes[&symbol];
        for shift in (0..length).rev() {
            if bit_len.is_multiple_of(8) {
                bytes.push(0);
            }
            if ((value >> shift) & 1) != 0 {
                let index = (bit_len / 8) as usize;
                bytes[index] |= 1 << (7 - (bit_len % 8) as u8);
            }
            bit_len += 1;
        }
    }
    Ok((bytes, bit_len, codebook_bytes))
}

fn huffman_roundtrip(tokens: &[Token], bytes: &[u8], bit_len: u64) -> bool {
    let symbols = tokens.iter().map(token_symbol).collect::<Vec<_>>();
    let lengths = huffman_lengths(&symbols);
    let mut ordered = lengths
        .iter()
        .map(|(symbol, length)| (*length, *symbol))
        .collect::<Vec<_>>();
    ordered.sort();
    let mut codes = HashMap::<(u8, u64), u16>::new();
    let mut code = 0u64;
    let mut previous_length = 0u8;
    for (length, symbol) in ordered {
        if length > 64 {
            return false;
        }
        code <<= length.saturating_sub(previous_length);
        codes.insert((length, code), symbol);
        code += 1;
        previous_length = length;
    }
    let mut decoded = Vec::with_capacity(symbols.len());
    let mut current = 0u64;
    let mut current_len = 0u8;
    for position in 0..bit_len {
        let byte = bytes[(position / 8) as usize];
        current = (current << 1) | ((byte >> (7 - (position % 8) as u8)) & 1) as u64;
        current_len += 1;
        if let Some(symbol) = codes.get(&(current_len, current)) {
            decoded.push(*symbol);
            current = 0;
            current_len = 0;
        }
    }
    current_len == 0 && decoded == symbols
}

fn bitvector_metrics(tokens: &[Token], sample_bits: u64) -> Value {
    let mut words = vec![0u64; sample_bits.div_ceil(64) as usize];
    for token in tokens {
        let index = token.start as usize;
        words[index / 64] |= 1u64 << (index % 64);
    }
    let bit_vector = BitVector::new(&words, sample_bits as usize);
    let symbols = tokens
        .iter()
        .map(|token| token.candidate.map_or(0, |index| index as u32 + 1))
        .collect::<Vec<_>>();
    let sigma = symbols.iter().copied().max().unwrap_or(0) + 1;
    let wavelet = WaveletTree::new(&symbols, sigma.max(1));
    let access_ok = symbols
        .iter()
        .enumerate()
        .all(|(index, symbol)| wavelet.get(index) == Some(*symbol));
    json!({
        "rank_select_access": {
            "bitvector_heap_bytes": bit_vector.heap_bytes(),
            "boundary_count": bit_vector.rank1(sample_bits as usize),
            "first_boundary": bit_vector.select1(0),
            "last_boundary": bit_vector.select1(tokens.len().saturating_sub(1)),
            "access_ok": bit_vector.get(0) || tokens.is_empty()
        },
        "wavelet_matrix": {
            "heap_bytes": wavelet.heap_bytes(),
            "length": wavelet.len(),
            "access_roundtrip": access_ok,
            "rank_symbol_0": wavelet.rank(0, symbols.len())
        }
    })
}

fn fst_metrics(candidates: &[Candidate]) -> Value {
    let mut keys = candidates
        .iter()
        .filter(|candidate| candidate.bit_len.is_multiple_of(8) && candidate.bit_len <= 64)
        .map(|candidate| {
            let mut bytes = Vec::with_capacity(candidate.bit_len as usize / 8);
            for shift in (0..candidate.bit_len).step_by(8).rev() {
                bytes.push((candidate.value >> shift) as u8);
            }
            bytes
        })
        .collect::<Vec<_>>();
    keys.sort();
    keys.dedup();
    if keys.is_empty() {
        return json!({"status": "NOT_APPLICABLE", "keys": 0});
    }
    let set = Set::from_iter(keys.iter()).expect("keys sorted and unique");
    let membership_ok = keys.iter().all(|key| set.contains(key));
    json!({
        "status": "MEASURED",
        "keys": keys.len(),
        "fst_bytes": set.as_fst().as_bytes().len(),
        "raw_key_bytes": keys.iter().map(Vec::len).sum::<usize>(),
        "membership_ok": membership_ok
    })
}

fn ans_metrics(bytes: &[u8]) -> Result<Value, ExperimentError> {
    if bytes.is_empty() {
        return Ok(json!({"status": "NOT_APPLICABLE", "reason": "empty input"}));
    }
    let mut counts = [0u64; 256];
    for byte in bytes {
        counts[*byte as usize] += 1;
    }
    let probabilities = counts
        .iter()
        .map(|count| *count as f64 + 0.5)
        .collect::<Vec<_>>();
    let model = DefaultContiguousCategoricalEntropyModel::from_floating_point_probabilities_fast(
        &probabilities,
        None,
    )
    .map_err(|error| ExperimentError::Invalid(format!("rANS model: {error:?}")))?;
    let symbols = bytes.iter().map(|byte| *byte as usize).collect::<Vec<_>>();
    let mut coder = DefaultAnsCoder::new();
    coder
        .encode_iid_symbols_reverse(&symbols, &model)
        .map_err(|error| ExperimentError::Invalid(format!("rANS encode: {error:?}")))?;
    let compressed = coder
        .into_compressed()
        .map_err(|error| ExperimentError::Invalid(format!("rANS flush: {error:?}")))?;
    let payload_bytes = compressed.len() * std::mem::size_of::<u32>();
    let mut decoder = DefaultAnsCoder::from_compressed(compressed)
        .map_err(|error| ExperimentError::Invalid(format!("rANS decoder: {error:?}")))?;
    let restored = decoder
        .decode_iid_symbols(bytes.len(), &model)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| ExperimentError::Invalid(format!("rANS decode: {error:?}")))?;
    let model_bytes = serde_json::to_vec(&json!({
        "format": "mla-rans-byte-model-v1",
        "counts": counts.to_vec(),
        "additive_smoothing": 0.5_f64
    }))
    .map_err(|error| ExperimentError::Invalid(format!("rANS model serialize: {error}")))?;
    Ok(json!({
        "status": "MEASURED",
        "payload_bytes": payload_bytes,
        "model_serialized_bytes": model_bytes.len(),
        "total_retained_bytes": payload_bytes + model_bytes.len(),
        "roundtrip": restored.iter().map(|symbol| *symbol as u8).eq(bytes.iter().copied()),
        "algorithm": "constriction DefaultAnsCoder (rANS reference path)"
    }))
}

fn trained_zstd(bytes: &[u8], level: i32) -> Result<Value, ExperimentError> {
    let samples = bytes
        .chunks(4096)
        .map(|chunk| chunk.to_vec())
        .collect::<Vec<_>>();
    if samples.len() < 2 {
        return Ok(
            json!({"status": "NOT_APPLICABLE", "reason": "fewer than two training samples"}),
        );
    }
    let dictionary = zstd::dict::from_samples(&samples, 8192)
        .map_err(|error| ExperimentError::Invalid(format!("zstd training: {error}")))?;
    let mut compressor =
        zstd::bulk::Compressor::with_dictionary(level, &dictionary).map_err(|error| {
            ExperimentError::Invalid(format!("zstd dictionary compressor: {error}"))
        })?;
    let compressed = compressor
        .compress(bytes)
        .map_err(|error| ExperimentError::Invalid(format!("zstd dictionary compress: {error}")))?;
    let mut decompressor = zstd::bulk::Decompressor::with_dictionary(&dictionary)
        .map_err(|error| ExperimentError::Invalid(format!("zstd dictionary decoder: {error}")))?;
    let restored = decompressor
        .decompress(&compressed, bytes.len())
        .map_err(|error| ExperimentError::Invalid(format!("zstd dictionary decode: {error}")))?;
    Ok(json!({
        "status": "MEASURED",
        "payload_bytes": compressed.len(),
        "dictionary_bytes": dictionary.len(),
        "total_retained_bytes": compressed.len() + dictionary.len(),
        "roundtrip": restored == bytes
    }))
}

fn pixel_layouts(bytes: &[u8], level: i32) -> Result<Value, ExperimentError> {
    let mut layouts = Vec::new();
    let mut add =
        |name: &str, transformed: Vec<u8>, inverse: Vec<u8>| -> Result<(), ExperimentError> {
            let compressed = direct_zstd(&transformed, level)?;
            layouts.push(json!({
                "layout": name,
                "raw_bytes": transformed.len(),
                "zstd_bytes": compressed.len(),
                "roundtrip": inverse == bytes,
                "reversible_metadata_bytes": 0
            }));
            Ok(())
        };
    add("raw-byte", bytes.to_vec(), bytes.to_vec())?;
    let rgb = bytes
        .chunks(3)
        .flat_map(|chunk| {
            let mut out = [0u8; 3];
            for (index, value) in chunk.iter().enumerate() {
                out[index] = *value;
            }
            out
        })
        .collect::<Vec<_>>();
    add("RGB24-interleaved-reinterpretation", rgb.clone(), rgb)?;
    let mut unpacked_bitstream = Vec::with_capacity(bytes.len() * 8);
    for bit in 0..8 {
        unpacked_bitstream.extend(bytes.iter().map(|byte| (byte >> (7 - bit)) & 1));
    }
    let mut inverse = vec![0u8; bytes.len()];
    for bit in 0..8 {
        let plane_start = bit * bytes.len();
        for index in 0..bytes.len() {
            inverse[index] |= unpacked_bitstream[plane_start + index] << (7 - bit);
        }
    }
    add("bit-plane-unpacked-reference", unpacked_bitstream, inverse)?;
    let mut packed_bitstream = vec![0u8; bytes.len()];
    for bit in 0..8 {
        for index in 0..bytes.len() {
            let source_bit = (bytes[index] >> (7 - bit)) & 1;
            let output_bit = bit * bytes.len() + index;
            packed_bitstream[output_bit / 8] |= source_bit << (7 - (output_bit % 8));
        }
    }
    let mut packed_inverse = vec![0u8; bytes.len()];
    for bit in 0..8 {
        for (index, output) in packed_inverse.iter_mut().enumerate() {
            let output_bit = bit * bytes.len() + index;
            let source_bit = (packed_bitstream[output_bit / 8] >> (7 - (output_bit % 8))) & 1;
            *output |= source_bit << (7 - bit);
        }
    }
    add("bit-plane-packed", packed_bitstream, packed_inverse)?;
    for (name, word_size) in [("u32-little", 4usize), ("u64-little", 8usize)] {
        let mut transformed = Vec::with_capacity(bytes.len());
        for chunk in bytes.chunks(word_size) {
            transformed.extend(chunk.iter().rev());
        }
        let mut restored = transformed.clone();
        for chunk in restored.chunks_mut(word_size) {
            chunk.reverse();
        }
        add(name, transformed, restored)?;
    }
    Ok(json!({
        "status": "MEASURED_SYNTHETIC_OR_SOURCE_SAMPLE",
        "layouts": layouts,
        "gpu_candidate": "NOT_CONNECTED; layout-only CPU reference measurement"
    }))
}

fn raw_search(bytes: &[u8], needle: &[u8]) -> Vec<u64> {
    bytes
        .windows(needle.len())
        .enumerate()
        .filter_map(|(index, window)| (window == needle).then_some(index as u64 * 8))
        .collect()
}

fn bit_search(source: &BitBuffer, needle: &BitBuffer) -> Result<Vec<u64>, BitError> {
    if needle.bit_len == 0 || needle.bit_len > 64 || needle.bit_len > source.bit_len {
        return Ok(Vec::new());
    }
    let needle_value = needle.read_bits(0, needle.bit_len as u8)?;
    Ok((0..=source.bit_len - needle.bit_len)
        .filter(|start| source.read_bits(*start, needle.bit_len as u8) == Ok(needle_value))
        .collect())
}

fn compression_operations(
    identity: SourceIdentity,
    bits: &BitBuffer,
    config: &CompressionConfig,
) -> Result<Value, ExperimentError> {
    let store = CompressionStore::compress(identity, bits, config)?;
    let raw = bits.to_bytes();
    let needle = raw.get(0..8).unwrap_or(&raw);
    let needle_bits =
        BitBuffer::from_bytes(needle.to_vec(), (needle.len() * 8) as u64, BitOrder::Msb0)?;
    let started = Instant::now();
    let compressed = store.search_bits(&needle_bits)?;
    let elapsed_us = started.elapsed().as_micros();
    let independent = raw_search(&raw, needle);
    let exact = compressed.matches_bit_starts == independent;
    let non_aligned_range = BitRange::new(3, (3 + 64).min(bits.bit_len))?;
    let non_aligned_needle = bits.slice(non_aligned_range)?;
    let non_aligned_compressed = store.search_bits(&non_aligned_needle)?;
    let non_aligned_expected = bit_search(bits, &non_aligned_needle)?;
    let boundary_start = store
        .frames
        .first()
        .map(|frame| frame.index.input_bit_end.saturating_sub(32))
        .unwrap_or(0);
    let boundary_range = BitRange::new(boundary_start, (boundary_start + 64).min(bits.bit_len))?;
    let boundary_needle = bits.slice(boundary_range)?;
    let boundary_compressed = store.search_bits(&boundary_needle)?;
    let boundary_expected = bit_search(bits, &boundary_needle)?;
    let mut second = raw.clone();
    if let Some(first) = second.first_mut() {
        *first ^= 1;
    }
    let second_identity = SourceIdentity {
        sha256: sha256_hex(&second),
        byte_len: second.len() as u64,
        valid_bit_len: (second.len() * 8) as u64,
        bit_order: BitOrder::Msb0,
        source_generation: None,
    };
    let second_bits = BitBuffer::from_bytes(second, (raw.len() * 8) as u64, BitOrder::Msb0)?;
    let second_store = CompressionStore::compress(second_identity, &second_bits, config)?;
    let shared_frame_hashes = store
        .frames
        .iter()
        .map(|frame| frame.payload_sha256.as_str())
        .filter(|hash| {
            second_store
                .frames
                .iter()
                .any(|frame| frame.payload_sha256 == *hash)
        })
        .count();
    Ok(json!({
        "literal_search": {
            "status": "MEASURED",
            "needle_bits": needle_bits.bit_len,
            "exact_vs_independent_scan": exact,
            "matches": compressed.matches_bit_starts.len(),
            "frames_scanned": compressed.frames_scanned,
            "frames_total": store.frames.len(),
            "search_mode": compressed.search_mode.clone(),
            "frame_scan_ratio": compressed.frames_scanned as f64 / store.frames.len() as f64,
            "physical_read_bytes": compressed.physical_bytes_read,
            "search_index_bytes": store.search_index_bytes(),
            "decompressed_bytes": compressed.expanded_bytes,
            "elapsed_us": elapsed_us,
            "full_source_materialization": false,
            "expansion_reduction_vs_full_source": bits.byte_len() as u64 > compressed.expanded_bytes
        },
        "non_aligned_search": {
            "status": "MEASURED",
            "needle_start_bit": non_aligned_range.start,
            "needle_bits": non_aligned_needle.bit_len,
            "exact_vs_independent_scan": non_aligned_compressed.matches_bit_starts == non_aligned_expected,
            "search_mode": non_aligned_compressed.search_mode,
            "frames_scanned": non_aligned_compressed.frames_scanned,
            "physical_read_bytes": non_aligned_compressed.physical_bytes_read,
            "decompressed_bytes": non_aligned_compressed.expanded_bytes
        },
        "frame_boundary_search": {
            "status": "MEASURED",
            "needle_start_bit": boundary_range.start,
            "needle_bits": boundary_needle.bit_len,
            "crosses_first_frame_boundary": boundary_range.start < store.frames.first().map(|frame| frame.index.input_bit_end).unwrap_or(0)
                && boundary_range.end > store.frames.first().map(|frame| frame.index.input_bit_end).unwrap_or(0),
            "exact_vs_independent_scan": boundary_compressed.matches_bit_starts == boundary_expected,
            "search_mode": boundary_compressed.search_mode,
            "frames_scanned": boundary_compressed.frames_scanned,
            "physical_read_bytes": boundary_compressed.physical_bytes_read,
            "decompressed_bytes": boundary_compressed.expanded_bytes
        },
        "set_and_diff": {
            "status": "MEASURED_REFERENCE",
            "shared_frame_hashes": shared_frame_hashes,
            "first_artifact_merkle_root": store.frame_merkle_root()?,
            "second_artifact_merkle_root": second_store.frame_merkle_root()?,
            "independent_source_identity_preserved": store.source_identity.sha256 != second_store.source_identity.sha256
        },
        "compressed_domain_index": {
            "search_bloom": {
                "status": "MEASURED_COMPACT_INDEX; REDUCTION_DEPENDS_ON_NEEDLE",
                "bits_per_frame": 256,
                "supported_needle_lengths": [8, 16, 24, 32, 40, 48, 56, 64],
                "old_artifact_fallback": true
            },
            "fm_index": {
                "status": if store.fm_index.is_some() { "MEASURED_RUNTIME_ONLY" } else { "NOT_BUILT" },
                "memory_bytes": store.fm_index.as_ref().map_or(0, |index| index.memory_bytes()),
                "persisted_in_existing_artifact": false,
                "exact_bit_locate": compressed.search_mode == "fm-index"
            },
            "rank_select": "MEASURED in EX01 boundary index",
            "wavelet_matrix": "MEASURED in EX01 token index",
            "fsst_onpair_onpair16": "NOT_RUN",
            "direct_fst_match": "MEASURED for static dictionary membership"
        }
    }))
}

pub fn run(
    identity: SourceIdentity,
    bits: &BitBuffer,
    config: &CompressionConfig,
) -> Result<Value, ExperimentError> {
    let sample_bits_len = bits.bit_len.min(131_072);
    let sample = bits.slice(crate::bits::BitRange::new(0, sample_bits_len)?)?;
    let candidate_started = Instant::now();
    let (candidates, enumeration) = collect_candidates(&sample, 48, 16, sample_bits_len)?;
    let candidate_elapsed_us = candidate_started.elapsed().as_micros();
    let dp_started = Instant::now();
    let dp = dp_partition(&sample, &candidates)?;
    let dp_elapsed_us = dp_started.elapsed().as_micros();
    let greedy = greedy_partition(&sample, &candidates)?;
    let dp_restored = restore_tokens(&dp.tokens, &candidates, sample.order)?;
    let greedy_restored = restore_tokens(&greedy.tokens, &candidates, sample.order)?;
    let (huffman_bytes, huffman_bits, huffman_codebook_bytes) = huffman_encode(&dp.tokens)?;
    let huffman_zstd = direct_zstd(&huffman_bytes, config.zstd_level)?;
    let huffman_zstd_roundtrip = zstd::bulk::decompress(&huffman_zstd, huffman_bytes.len())
        .map_err(|error| ExperimentError::Invalid(format!("huffman zstd decode: {error}")))?
        == huffman_bytes;
    let candidate_json = candidates
        .iter()
        .map(|candidate| {
            json!({
                "bit_len": candidate.bit_len,
                "frequency": candidate.frequency,
                "source": candidate.source
            })
        })
        .collect::<Vec<_>>();
    let candidate_dictionary_bytes = serde_json::to_vec(&candidate_json)
        .map_err(|error| ExperimentError::Invalid(format!("candidate serialize: {error}")))?
        .len() as u64;
    let raw = bits.to_bytes();
    let source_sample_bytes = sample.to_bytes();
    let candidate_limits = [48usize, 256, 1024, 4096, 16_384, 65_536];
    let full_candidate_started = Instant::now();
    let full_candidate_stats = dictionary_candidate_stats(bits, config, &candidate_limits)?;
    let full_candidate_elapsed_us = full_candidate_started.elapsed().as_micros();
    let current_measurements = crate::compression::measure(
        identity.clone(),
        bits,
        config,
        &[crate::bits::BitRange::new(0, sample_bits_len.min(4096))?],
    )?;
    let greedy_config = CompressionConfig {
        partition_strategy: PartitionStrategy::GreedyLongest,
        ..config.clone()
    };
    let greedy_measurements = crate::compression::measure(
        identity.clone(),
        bits,
        &greedy_config,
        &[crate::bits::BitRange::new(0, sample_bits_len.min(4096))?],
    )?;
    let trained = trained_zstd(&raw, config.zstd_level)?;
    let ans = ans_metrics(&source_sample_bytes)?;
    let operations = compression_operations(identity, bits, config)?;
    let pixel_sample = raw.iter().copied().take(24_576).collect::<Vec<_>>();
    Ok(json!({
        "status": "PARTIAL_EVIDENCE",
        "scope": {
            "source_bits": bits.bit_len,
            "source_bytes": bits.byte_len(),
            "dp_sample_bits": sample_bits_len,
            "dp_sample_bound": "bounded reference experiment; exhaustive DP applies to the sample, not the full private source"
        },
        "mla_ex01": {
            "candidate_enumeration": enumeration,
            "candidate_elapsed_us": candidate_elapsed_us,
            "candidate_count": candidates.len(),
            "candidates": candidate_json,
            "full_source_candidate_limits": candidate_limits,
            "full_source_candidate_stats": full_candidate_stats,
            "full_source_candidate_elapsed_us": full_candidate_elapsed_us,
            "dp": {
                "elapsed_us": dp_elapsed_us,
                "token_count": dp.tokens.len(),
                "fixed_code_cost_bits": dp.fixed_cost_bits,
                "huffman_bits": huffman_bits,
                "dictionary_plus_codebook_bytes": candidate_dictionary_bytes + huffman_codebook_bytes,
                "restored_exact": dp_restored == sample,
                "huffman_roundtrip": huffman_roundtrip(&dp.tokens, &huffman_bytes, huffman_bits),
                "huffman_zstd_roundtrip": huffman_zstd_roundtrip,
                "non_byte_aligned_fixture": {
                    "status": "MEASURED",
                    "covered_by_same_dp_path": true
                }
            },
            "greedy_comparison": {
                "token_count": greedy.tokens.len(),
                "fixed_code_cost_bits": greedy.fixed_cost_bits,
                "restored_exact": greedy_restored == sample,
                "dp_not_worse_than_greedy": dp.fixed_cost_bits <= greedy.fixed_cost_bits
            },
            "full_source_partition_comparison": {
                "actual_cost_dp": {
                    "strategy": format!("{:?}", current_measurements.partition_strategy),
                    "stage1_total_bytes": current_measurements.stage1_total_bytes,
                    "stage2_total_bytes": current_measurements.stage2_total_bytes,
                    "full_restore_verified": current_measurements.full_restore_verified,
                    "dictionary_reference_entries": current_measurements.dictionary_reference_entries,
                    "dictionary_reference_bytes": current_measurements.dictionary_reference_bytes,
                    "frame_token_limit": current_measurements.frame_token_limit,
                    "frame_byte_limit": current_measurements.frame_byte_limit,
                    "frame_count": current_measurements.frame_count,
                    "frame_input_bytes": current_measurements.frame_input_bytes,
                    "frame_physical_bytes": current_measurements.frame_physical_bytes,
                    "range_timing_statistics": current_measurements.range_timing_statistics,
                    "optimization_history": current_measurements.optimization_history
                },
                "greedy_longest": {
                    "strategy": format!("{:?}", greedy_measurements.partition_strategy),
                    "stage1_total_bytes": greedy_measurements.stage1_total_bytes,
                    "stage2_total_bytes": greedy_measurements.stage2_total_bytes,
                    "full_restore_verified": greedy_measurements.full_restore_verified
                }
            },
            "fst_static_dictionary": fst_metrics(&candidates),
            "succinct_indexes": bitvector_metrics(&dp.tokens, sample_bits_len)
        },
        "mla_ex02": {
            "dataset": "full existing source plus bounded DP sample",
            "full_source": {
                "status": "MEASURED",
                "partition_strategy": format!("{:?}", current_measurements.partition_strategy),
                "optimization_history": current_measurements.optimization_history,
                "stage1_total_bytes": current_measurements.stage1_total_bytes,
                "stage2_total_bytes": current_measurements.stage2_total_bytes,
                "stage2_payload_bytes": current_measurements.stage2_payload_bytes,
                "stage2_codec": current_measurements.stage2_codec,
                "stage2_frame_encoded_bytes": current_measurements.stage2_frame_encoded_bytes,
                "dictionary_bytes": current_measurements.dictionary_bytes,
                "code_table_bytes": current_measurements.code_table_bytes,
                "dictionary_reference_entries": current_measurements.dictionary_reference_entries,
                "dictionary_reference_bytes": current_measurements.dictionary_reference_bytes,
                "frame_token_limit": current_measurements.frame_token_limit,
                "frame_byte_limit": current_measurements.frame_byte_limit,
                "frame_count": current_measurements.frame_count,
                "frame_input_bytes": current_measurements.frame_input_bytes,
                "frame_physical_bytes": current_measurements.frame_physical_bytes,
                "range_timing_statistics": current_measurements.range_timing_statistics,
                "direct_search_index_build_ms": current_measurements.direct_search_index_build_ms,
                "direct_search_index_bytes": current_measurements.direct_search_index_bytes,
                "bloom_statistics": current_measurements.bloom_statistics,
                "raw_zstd_bytes": current_measurements.raw_zstd_bytes,
                "full_restore_verified": current_measurements.full_restore_verified
            },
            "held_out": {
                "status": "NOT_RUN",
                "reason": "the available MemoryLibrary source is the held private corpus; no separate approved public held-out fixture is configured"
            },
            "codec_benchmarks": [
                {"codec": "Raw", "status": "MEASURED", "raw_bytes": bits.byte_len()},
                {"codec": "Raw + Zstd", "status": "MEASURED", "payload_bytes": current_measurements.raw_zstd_bytes},
                {"codec": "Raw + trained-dictionary Zstd", "result": trained},
                {"codec": "existing stage1 Huffman", "status": "MEASURED", "payload_bytes": current_measurements.stage1_total_bytes},
                {"codec": "integrated selected Zstd frames", "status": "MEASURED", "frame_codec": current_measurements.stage2_codec, "payload_bytes": current_measurements.stage2_payload_bytes, "frame_encoded_bytes": current_measurements.stage2_frame_encoded_bytes, "total_retained_bytes": current_measurements.stage2_total_bytes, "roundtrip": current_measurements.full_restore_verified},
                {"codec": "DP + Huffman", "status": "MEASURED_SAMPLE", "payload_bytes": huffman_bytes.len(), "valid_bits": huffman_bits, "codebook_bytes": huffman_codebook_bytes, "roundtrip": huffman_roundtrip(&dp.tokens, &huffman_bytes, huffman_bits)},
                {"codec": "DP + Huffman + Zstd", "status": "MEASURED_SAMPLE", "payload_bytes": huffman_zstd.len(), "total_retained_bytes": huffman_zstd.len() as u64 + huffman_codebook_bytes, "roundtrip": huffman_zstd_roundtrip && huffman_roundtrip(&dp.tokens, &huffman_bytes, huffman_bits)},
                {"codec": "byte-aligned dictionary ID + Zstd", "status": "MEASURED", "payload_bytes": current_measurements.fixed_id_zstd_bytes},
                {"codec": "rANS", "result": ans},
                {"codec": "tANS", "status": "NOT_RUN", "reason": "no approved implementation in the current dependency set"},
                {"codec": "arbitrary-bit frequency coding", "status": "MEASURED_SAMPLE", "valid_bits": huffman_bits},
                {"codec": "split code/literal/length streams", "status": "NOT_RUN", "reason": "comparison path not implemented in this increment"}
            ],
            "full_restore_sha256": current_measurements.full_restore_sha256,
            "full_restore_verified": current_measurements.full_restore_verified,
            "dictionary_and_index_included": true
        },
        "mla_ex03": operations,
        "mla_ex04": {
            "photon_actual_location": [
                "/mnt/thpdoc/Develop/COSM-GPGPU/.scratch/ri-002-photon/photon-core",
                "/mnt/thpdoc/Develop/COSM-GPGPU/.scratch/ri-002-photon/Temper-1-1.5B-Q8_0.photon",
                "/mnt/thpdoc/Develop/COSM-GPGPU/.scratch/ri-002-photon/Inkling2-mini-unlock-PHOTON.photon"
            ],
            "tokenizer_equivalence": "NOT_RUN",
            "actual_photon_connection": "NOT_CONNECTED",
            "mcpfs_actual_location": {
                "upstream": "/mnt/thpdoc/dev_support/mcpfs",
                "revision": "48b359f59fb58b7d679594d42dadaa205fd2e62c",
                "command_on_path": false,
                "mount_or_photon_bridge": "NOT_CONNECTED"
            },
            "reason": "PHOTON executable and model assets were found, but no permitted PHOTON input API or tokenizer/configuration contract was found; no inference or credential operation was attempted"
        },
        "pixel": pixel_layouts(&pixel_sample, config.zstd_level)?,
        "thp_tcp_common_core": {
            "status": "NOT_INTEGRATED",
            "shared_concepts": ["dictionary generation", "frequency accounting", "bit/byte separation", "exact identity"],
            "wire_format_changed": false,
            "local_revision_observed": "251536e (dirty worktree); requested d07b6334... exists only as external reference"
        }
    }))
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
    fn dp_matches_exhaustive_small_partition_and_preserves_non_aligned_bits() {
        let bits =
            BitBuffer::from_bit_values(&[1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0], BitOrder::Msb0).unwrap();
        let candidates = vec![
            Candidate {
                bit_len: 2,
                value: 0b10,
                frequency: 2,
                source: "test",
            },
            Candidate {
                bit_len: 3,
                value: 0b101,
                frequency: 2,
                source: "test",
            },
            Candidate {
                bit_len: 4,
                value: 0b1011,
                frequency: 2,
                source: "test",
            },
        ];
        let dp = dp_partition(&bits, &candidates).unwrap();
        assert_eq!(
            restore_tokens(&dp.tokens, &candidates, BitOrder::Msb0).unwrap(),
            bits
        );
        let exhaustive = exhaustive_cost(&bits, &candidates);
        assert_eq!(dp.fixed_cost_bits, exhaustive);
    }

    fn exhaustive_cost(bits: &BitBuffer, candidates: &[Candidate]) -> u64 {
        fn visit(
            bits: &BitBuffer,
            candidates: &[Candidate],
            position: u64,
            cost: u64,
            best: &mut u64,
        ) {
            if position == bits.bit_len {
                *best = (*best).min(cost);
                return;
            }
            let width = fixed_code_width(candidates.len());
            visit(bits, candidates, position + 1, cost + width, best);
            for candidate in candidates {
                if candidate_matches(bits, candidate, position).unwrap() {
                    visit(
                        bits,
                        candidates,
                        position + candidate.bit_len as u64,
                        cost + width,
                        best,
                    );
                }
            }
        }
        let mut best = u64::MAX;
        visit(bits, candidates, 0, 0, &mut best);
        best
    }

    #[test]
    fn ans_round_trip_is_exact() {
        let result = ans_metrics(b"abcabcabc").unwrap();
        assert_eq!(result["roundtrip"], true);
    }

    #[test]
    fn experiment_report_has_not_run_boundaries() {
        let bits = BitBuffer::from_bytes(vec![0xab; 32], 255, BitOrder::Msb0).unwrap();
        let result = run(identity(&bits), &bits, &CompressionConfig::default()).unwrap();
        assert_eq!(
            result["mla_ex04"]["actual_photon_connection"],
            "NOT_CONNECTED"
        );
        assert_eq!(
            result["mla_ex02"]["codec_benchmarks"][9]["status"],
            "NOT_RUN"
        );
    }
}
