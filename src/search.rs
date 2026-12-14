use crate::bits::{BitBuffer, BitOrder};
use crate::source::{sha256_hex, SourceIdentity};
use std::io::Cursor;

const RANK_CHECKPOINT_STRIDE: usize = 512;
const SAMPLE_STRIDE: usize = 512;
const PERSISTED_MAGIC: &[u8; 8] = b"PIGFMIDX";
const PERSISTED_VERSION: u32 = 2;
const PERSISTED_BUILD_CONDITIONS: &str =
    "fm-index-binary-doubling-v1;rank-checkpoint-stride=512;sample-stride=512";

/// A binary FM-index for exact bit-pattern search.
///
/// The index is an in-memory derived view. It has an independent sidecar
/// persistence format; the existing compression JSON artifact remains
/// unchanged and remains the source of truth.
#[derive(Clone, Debug)]
pub struct FmIndex {
    source_bit_len: u64,
    bwt: BitBuffer,
    sentinel_row: u64,
    zero_count: u64,
    zero_checkpoints: Vec<u32>,
    sampled_rows: Vec<u32>,
    sampled_suffixes: Vec<u32>,
}

impl FmIndex {
    pub fn build(source: &BitBuffer) -> Result<Self, String> {
        let source_len = usize::try_from(source.bit_len)
            .map_err(|_| "source bit length does not fit host memory".to_string())?;
        let suffix_count = source_len
            .checked_add(1)
            .ok_or_else(|| "FM-index suffix count overflow".to_string())?;
        if suffix_count > u32::MAX as usize {
            return Err("FM-index source is larger than u32 suffix offsets".to_string());
        }

        let mut ranks = vec![0u32; suffix_count];
        for (position, rank) in ranks.iter_mut().enumerate().take(source_len) {
            *rank = 1 + source
                .get_bit(position as u64)
                .map_err(|error| error.to_string())? as u32;
        }
        let mut suffixes = (0..suffix_count as u32).collect::<Vec<_>>();
        let mut next_ranks = vec![0u32; suffix_count];
        let mut classes = 3u32;
        let mut width = 1usize;
        while width < suffix_count && classes < suffix_count as u32 {
            let by_second = counting_sort(&suffixes, &ranks, width, classes)?;
            suffixes = counting_sort(&by_second, &ranks, 0, classes)?;
            next_ranks[suffixes[0] as usize] = 0;
            let mut next_classes = 1u32;
            for pair in suffixes.windows(2) {
                let left = pair[0] as usize;
                let right = pair[1] as usize;
                let left_pair = (ranks[left], rank_at(&ranks, left + width));
                let right_pair = (ranks[right], rank_at(&ranks, right + width));
                if left_pair != right_pair {
                    next_classes += 1;
                }
                next_ranks[right] = next_classes - 1;
            }
            std::mem::swap(&mut ranks, &mut next_ranks);
            classes = next_classes;
            width = width
                .checked_mul(2)
                .ok_or_else(|| "FM-index doubling overflow".to_string())?;
        }

        let mut bwt = BitBuffer::empty(BitOrder::Msb0);
        let mut sentinel_row = None;
        for (row, suffix) in suffixes.iter().copied().enumerate() {
            if suffix == 0 {
                sentinel_row = Some(row as u64);
                bwt.push_bit(0).map_err(|error| error.to_string())?;
            } else {
                bwt.push_bit(
                    source
                        .get_bit((suffix - 1) as u64)
                        .map_err(|error| error.to_string())?,
                )
                .map_err(|error| error.to_string())?;
            }
        }
        let sentinel_row =
            sentinel_row.ok_or_else(|| "FM-index sentinel row missing".to_string())?;
        let mut zero_count = 0u64;
        let mut zero_checkpoints =
            Vec::with_capacity(suffix_count.div_ceil(RANK_CHECKPOINT_STRIDE) + 1);
        for row in 0..=suffix_count {
            if row.is_multiple_of(RANK_CHECKPOINT_STRIDE) {
                zero_checkpoints.push(zero_count as u32);
            }
            if row < suffix_count
                && row as u64 != sentinel_row
                && bwt.get_bit(row as u64).map_err(|error| error.to_string())? == 0
            {
                zero_count += 1;
            }
        }

        let mut sampled_rows = Vec::new();
        let mut sampled_suffixes = Vec::new();
        for (row, suffix) in suffixes.iter().copied().enumerate() {
            if (suffix as usize).is_multiple_of(SAMPLE_STRIDE) {
                sampled_rows.push(row as u32);
                sampled_suffixes.push(suffix);
            }
        }
        Ok(Self {
            source_bit_len: source.bit_len,
            bwt,
            sentinel_row,
            zero_count,
            zero_checkpoints,
            sampled_rows,
            sampled_suffixes,
        })
    }

    pub fn search(&self, needle: &BitBuffer) -> Result<Vec<u64>, String> {
        if needle.bit_len == 0 {
            return Err("FM-index does not search an empty pattern".to_string());
        }
        let mut start = 0u64;
        let mut end = self.bwt.bit_len;
        for position in (0..needle.bit_len).rev() {
            let symbol = 1 + needle
                .get_bit(position)
                .map_err(|error| error.to_string())? as u64;
            let base = if symbol == 1 { 1 } else { 1 + self.zero_count };
            start = base + self.rank_symbol(symbol, start)?;
            end = base + self.rank_symbol(symbol, end)?;
            if start >= end {
                return Ok(Vec::new());
            }
        }
        let mut matches = Vec::with_capacity((end - start) as usize);
        for row in start..end {
            let mut current = row;
            let mut steps = 0u64;
            let suffix = loop {
                if let Ok(sample_index) = self.sampled_rows.binary_search(&(current as u32)) {
                    break self.sampled_suffixes[sample_index] as u64 + steps;
                }
                current = self.lf(current)?;
                steps += 1;
                if steps > SAMPLE_STRIDE as u64 {
                    return Err("FM-index locate exceeded suffix sample stride".to_string());
                }
            };
            if suffix < self.source_bit_len
                && suffix
                    .checked_add(needle.bit_len)
                    .is_some_and(|end| end <= self.source_bit_len)
            {
                matches.push(suffix);
            }
        }
        matches.sort_unstable();
        matches.dedup();
        Ok(matches)
    }

    pub fn memory_bytes(&self) -> u64 {
        self.bwt.byte_len() as u64
            + (self.zero_checkpoints.len() * std::mem::size_of::<u32>()) as u64
            + ((self.sampled_rows.len() + self.sampled_suffixes.len()) * std::mem::size_of::<u32>())
                as u64
    }

    /// Serialize the derived index into the versioned `.fmidx` sidecar format.
    /// The payload is compressed, identity-bound, and checksummed before it is
    /// returned to the caller for atomic publication.
    pub fn to_persisted_bytes(
        &self,
        identity: &SourceIdentity,
        representation_generation: &str,
    ) -> Result<Vec<u8>, String> {
        if self.source_bit_len != identity.valid_bit_len {
            return Err("FM-index/source valid bit length mismatch".to_string());
        }
        if representation_generation.is_empty() {
            return Err("FM-index representation generation is empty".to_string());
        }
        validate_sha256(&identity.sha256)?;
        self.validate_content_against_identity(identity)?;
        let mut raw = Vec::new();
        put_bytes(&mut raw, identity.sha256.as_bytes());
        put_bytes(&mut raw, identity.generation_id().as_bytes());
        put_u64(&mut raw, identity.byte_len);
        put_u64(&mut raw, identity.valid_bit_len);
        raw.push(match identity.bit_order {
            BitOrder::Msb0 => 0,
            BitOrder::Lsb0 => 1,
        });
        put_bytes(&mut raw, representation_generation.as_bytes());
        put_bytes(&mut raw, PERSISTED_BUILD_CONDITIONS.as_bytes());
        put_u64(&mut raw, self.source_bit_len);
        put_u64(&mut raw, self.sentinel_row);
        put_u64(&mut raw, self.zero_count);
        put_u64(&mut raw, self.bwt.bit_len);
        put_bytes(&mut raw, &self.bwt.bytes);
        put_u32_vec(&mut raw, &self.zero_checkpoints);
        put_u32_vec(&mut raw, &self.sampled_rows);
        put_u32_vec(&mut raw, &self.sampled_suffixes);
        let digest = sha256_hex(&raw);
        let compressed = zstd::stream::encode_all(Cursor::new(&raw), 3)
            .map_err(|error| format!("FM-index sidecar compression: {error}"))?;
        let mut result = Vec::with_capacity(8 + 4 + 8 + 64 + compressed.len());
        result.extend_from_slice(PERSISTED_MAGIC);
        result.extend_from_slice(&PERSISTED_VERSION.to_le_bytes());
        result.extend_from_slice(&(raw.len() as u64).to_le_bytes());
        result.extend_from_slice(digest.as_bytes());
        result.extend_from_slice(&compressed);
        Ok(result)
    }

    /// Rehydrate an index only when the sidecar identity matches the artifact
    /// identity exactly. This is used after process restart and rejects stale,
    /// truncated, or cross-generation indexes.
    pub fn from_persisted_bytes(
        identity: &SourceIdentity,
        representation_generation: &str,
        bytes: &[u8],
    ) -> Result<Self, String> {
        Self::from_persisted_bytes_with_generation(identity, representation_generation, bytes)
            .map(|(index, _)| index)
    }

    pub(crate) fn from_persisted_bytes_with_generation(
        identity: &SourceIdentity,
        representation_generation: &str,
        bytes: &[u8],
    ) -> Result<(Self, String), String> {
        let version_offset = PERSISTED_MAGIC.len();
        let raw_len_offset = version_offset + 4;
        let digest_start = raw_len_offset + 8;
        let digest_end = digest_start + 64;
        if bytes.len() < digest_end {
            return Err("FM-index sidecar is truncated".to_string());
        }
        if bytes.get(..PERSISTED_MAGIC.len()) != Some(PERSISTED_MAGIC.as_slice()) {
            return Err("FM-index sidecar magic mismatch".to_string());
        }
        let version = read_u32(bytes, version_offset)?;
        if version != PERSISTED_VERSION {
            return Err(format!("unsupported FM-index sidecar version {version}"));
        }
        let raw_len = usize::try_from(read_u64(bytes, raw_len_offset)?)
            .map_err(|_| "FM-index sidecar raw length does not fit host memory".to_string())?;
        if raw_len > max_persisted_raw_bytes(identity.valid_bit_len)? {
            return Err("FM-index sidecar raw length exceeds source-bound limit".to_string());
        }
        let expected_digest = std::str::from_utf8(&bytes[digest_start..digest_end])
            .map_err(|_| "FM-index sidecar checksum is not UTF-8".to_string())?;
        validate_sha256(expected_digest)?;
        let raw = zstd::stream::decode_all(Cursor::new(&bytes[digest_end..]))
            .map_err(|error| format!("FM-index sidecar decompression: {error}"))?;
        if raw.len() != raw_len || sha256_hex(&raw) != expected_digest {
            return Err("FM-index sidecar checksum or length mismatch".to_string());
        }
        let mut cursor = 0usize;
        let source_sha = String::from_utf8(read_bytes(&raw, &mut cursor)?.to_vec())
            .map_err(|_| "FM-index source identity is not UTF-8".to_string())?;
        let source_generation = String::from_utf8(read_bytes(&raw, &mut cursor)?.to_vec())
            .map_err(|_| "FM-index source generation is not UTF-8".to_string())?;
        if source_generation.is_empty() {
            return Err("FM-index source generation is empty".to_string());
        }
        let byte_len = read_u64_at(&raw, &mut cursor)?;
        let valid_bit_len = read_u64_at(&raw, &mut cursor)?;
        let bit_order = match read_byte(&raw, &mut cursor)? {
            0 => BitOrder::Msb0,
            1 => BitOrder::Lsb0,
            _ => return Err("FM-index sidecar BitOrder is invalid".to_string()),
        };
        if source_sha != identity.sha256
            || byte_len != identity.byte_len
            || valid_bit_len != identity.valid_bit_len
            || bit_order != identity.bit_order
            || identity
                .source_generation
                .as_ref()
                .is_some_and(|expected| expected != &source_generation)
        {
            return Err("FM-index sidecar Source Identity mismatch".to_string());
        }
        let persisted_representation_generation =
            String::from_utf8(read_bytes(&raw, &mut cursor)?.to_vec())
                .map_err(|_| "FM-index representation generation is not UTF-8".to_string())?;
        if persisted_representation_generation.is_empty() {
            return Err("FM-index representation generation is empty".to_string());
        }
        if persisted_representation_generation != representation_generation {
            return Err("FM-index sidecar representation generation mismatch".to_string());
        }
        let build_conditions = String::from_utf8(read_bytes(&raw, &mut cursor)?.to_vec())
            .map_err(|_| "FM-index build conditions are not UTF-8".to_string())?;
        if build_conditions != PERSISTED_BUILD_CONDITIONS {
            return Err("FM-index sidecar build conditions mismatch".to_string());
        }
        let source_bit_len = read_u64_at(&raw, &mut cursor)?;
        let sentinel_row = read_u64_at(&raw, &mut cursor)?;
        let zero_count = read_u64_at(&raw, &mut cursor)?;
        let bwt_bit_len = read_u64_at(&raw, &mut cursor)?;
        let bwt_bytes = read_bytes(&raw, &mut cursor)?.to_vec();
        let zero_checkpoints = read_u32_vec(&raw, &mut cursor)?;
        let sampled_rows = read_u32_vec(&raw, &mut cursor)?;
        let sampled_suffixes = read_u32_vec(&raw, &mut cursor)?;
        let expected_bwt_bit_len = source_bit_len
            .checked_add(1)
            .ok_or_else(|| "FM-index source bit length overflow".to_string())?;
        let expected_checkpoint_count = expected_checkpoint_count(bwt_bit_len)?;
        let expected_sample_count = expected_sample_count(source_bit_len)?;
        if cursor != raw.len()
            || source_bit_len != identity.valid_bit_len
            || bwt_bit_len != expected_bwt_bit_len
            || sentinel_row >= bwt_bit_len
            || zero_count > bwt_bit_len
            || zero_checkpoints.len() != expected_checkpoint_count
            || sampled_rows.len() != sampled_suffixes.len()
            || sampled_rows.len() != expected_sample_count
            || sampled_rows.windows(2).any(|pair| pair[0] >= pair[1])
            || sampled_rows.iter().any(|row| *row as u64 >= bwt_bit_len)
            || sampled_suffixes
                .iter()
                .any(|suffix| *suffix as u64 > source_bit_len)
            || sampled_suffixes
                .iter()
                .any(|suffix| !(*suffix as usize).is_multiple_of(SAMPLE_STRIDE))
        {
            return Err("FM-index sidecar structural validation failed".to_string());
        }
        validate_bit_padding(&bwt_bytes, bwt_bit_len)?;
        let bwt = BitBuffer::from_bytes(bwt_bytes, bwt_bit_len, BitOrder::Msb0)
            .map_err(|error| format!("FM-index BWT: {error}"))?;
        let mut computed_zero_count = 0u64;
        let mut checkpoint_index = 0usize;
        for row in 0..=bwt_bit_len {
            if row.is_multiple_of(RANK_CHECKPOINT_STRIDE as u64) {
                if zero_checkpoints[checkpoint_index] as u64 != computed_zero_count {
                    return Err("FM-index rank checkpoint contents mismatch".to_string());
                }
                checkpoint_index += 1;
            }
            if row < bwt_bit_len
                && row != sentinel_row
                && bwt.get_bit(row).map_err(|error| error.to_string())? == 0
            {
                computed_zero_count += 1;
            }
        }
        if checkpoint_index != zero_checkpoints.len() {
            return Err("FM-index rank checkpoint count mismatch".to_string());
        }
        if computed_zero_count != zero_count {
            return Err("FM-index BWT zero count mismatch".to_string());
        }
        let index = Self {
            source_bit_len,
            bwt,
            sentinel_row,
            zero_count,
            zero_checkpoints,
            sampled_rows,
            sampled_suffixes,
        };
        index.validate_content_against_identity(identity)?;
        Ok((index, source_generation))
    }

    fn rank_symbol(&self, symbol: u64, end: u64) -> Result<u64, String> {
        match symbol {
            1 => self.rank_zero(end),
            2 => {
                let before_sentinel = u64::from(self.sentinel_row < end);
                Ok(end - self.rank_zero(end)? - before_sentinel)
            }
            _ => Err("FM-index rank requested an unsupported symbol".to_string()),
        }
    }

    fn rank_zero(&self, end: u64) -> Result<u64, String> {
        let end = end.min(self.bwt.bit_len);
        let end_usize = end as usize;
        let block = end_usize / RANK_CHECKPOINT_STRIDE;
        let mut count = *self
            .zero_checkpoints
            .get(block)
            .ok_or_else(|| "FM-index rank checkpoint missing".to_string())?
            as u64;
        let block_start = block * RANK_CHECKPOINT_STRIDE;
        for row in block_start..end_usize {
            if row as u64 != self.sentinel_row
                && self
                    .bwt
                    .get_bit(row as u64)
                    .map_err(|error| error.to_string())?
                    == 0
            {
                count += 1;
            }
        }
        Ok(count)
    }

    fn lf(&self, row: u64) -> Result<u64, String> {
        if row >= self.bwt.bit_len {
            return Err("FM-index LF row out of bounds".to_string());
        }
        if row == self.sentinel_row {
            return Ok(0);
        }
        let symbol = if self.bwt.get_bit(row).map_err(|error| error.to_string())? == 0 {
            1
        } else {
            2
        };
        let base = if symbol == 1 { 1 } else { 1 + self.zero_count };
        Ok(base + self.rank_symbol(symbol, row)?)
    }

    fn validate_content_against_identity(&self, identity: &SourceIdentity) -> Result<(), String> {
        if self.source_bit_len != identity.valid_bit_len {
            return Err("FM-index/source valid bit length mismatch".to_string());
        }
        let mut row = self.lf(self.sentinel_row)?;
        let mut reverse_bits = Vec::with_capacity(
            usize::try_from(self.source_bit_len)
                .map_err(|_| "FM-index source length does not fit host memory".to_string())?,
        );
        for _ in 0..self.source_bit_len {
            row = self.lf(row)?;
            if row == 0 {
                return Err("FM-index BWT reconstruction reached sentinel early".to_string());
            }
            let bit = if row <= self.zero_count { 0 } else { 1 };
            reverse_bits.push(bit);
        }
        reverse_bits.reverse();
        let reconstructed = BitBuffer::from_bit_values(&reverse_bits, identity.bit_order)
            .map_err(|error| format!("FM-index BWT reconstruction: {error}"))?;
        if reconstructed.bit_len != identity.valid_bit_len
            || reconstructed.byte_len() as u64 != identity.byte_len
            || sha256_hex(&reconstructed.to_bytes()) != identity.sha256
        {
            return Err("FM-index content does not match Source Identity".to_string());
        }
        Ok(())
    }
}

fn validate_sha256(value: &str) -> Result<(), String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("FM-index SHA-256 must be 64 hexadecimal characters".to_string());
    }
    Ok(())
}

fn validate_bit_padding(bytes: &[u8], bit_len: u64) -> Result<(), String> {
    let expected_bytes = bit_len
        .checked_add(7)
        .ok_or_else(|| "FM-index bit length overflow".to_string())?
        / 8;
    if bytes.len()
        != usize::try_from(expected_bytes)
            .map_err(|_| "FM-index BWT byte length does not fit host memory".to_string())?
    {
        return Err("FM-index BWT byte length mismatch".to_string());
    }
    let used = (bit_len % 8) as u8;
    if used != 0 {
        let mask = 0xff_u8 << (8 - used);
        if bytes.last().is_some_and(|last| *last & !mask != 0) {
            return Err("FM-index BWT padding bits are non-zero".to_string());
        }
    }
    Ok(())
}

fn max_persisted_raw_bytes(source_bit_len: u64) -> Result<usize, String> {
    let bwt_bytes = source_bit_len
        .checked_add(8)
        .ok_or_else(|| "FM-index source length overflow".to_string())?
        / 8;
    let sample_count = source_bit_len
        .checked_div(SAMPLE_STRIDE as u64)
        .and_then(|value| value.checked_add(2))
        .ok_or_else(|| "FM-index sample count overflow".to_string())?;
    let bound = bwt_bytes
        .checked_add(
            sample_count
                .checked_mul(16)
                .ok_or_else(|| "FM-index sidecar bound overflow".to_string())?,
        )
        .and_then(|value| value.checked_add(64 * 1024))
        .ok_or_else(|| "FM-index sidecar bound overflow".to_string())?;
    usize::try_from(bound)
        .map_err(|_| "FM-index sidecar bound does not fit host memory".to_string())
}

fn expected_checkpoint_count(bwt_bit_len: u64) -> Result<usize, String> {
    let stride = RANK_CHECKPOINT_STRIDE as u64;
    let count = bwt_bit_len
        .checked_div(stride)
        .and_then(|value| value.checked_add(1))
        .ok_or_else(|| "FM-index checkpoint count overflow".to_string())?;
    usize::try_from(count)
        .map_err(|_| "FM-index checkpoint count does not fit host memory".to_string())
}

fn expected_sample_count(source_bit_len: u64) -> Result<usize, String> {
    let count = source_bit_len
        .checked_div(SAMPLE_STRIDE as u64)
        .and_then(|value| value.checked_add(1))
        .ok_or_else(|| "FM-index sample count overflow".to_string())?;
    usize::try_from(count).map_err(|_| "FM-index sample count does not fit host memory".to_string())
}

fn put_u64(output: &mut Vec<u8>, value: u64) {
    output.extend_from_slice(&value.to_le_bytes());
}

fn put_u32_vec(output: &mut Vec<u8>, values: &[u32]) {
    put_u64(output, values.len() as u64);
    for value in values {
        output.extend_from_slice(&value.to_le_bytes());
    }
}

fn put_bytes(output: &mut Vec<u8>, bytes: &[u8]) {
    put_u64(output, bytes.len() as u64);
    output.extend_from_slice(bytes);
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| "FM-index sidecar offset overflow".to_string())?;
    let value = bytes
        .get(offset..end)
        .ok_or_else(|| "FM-index sidecar is truncated".to_string())?;
    value
        .try_into()
        .map(u32::from_le_bytes)
        .map_err(|_| "FM-index sidecar integer width mismatch".to_string())
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, String> {
    let end = offset
        .checked_add(8)
        .ok_or_else(|| "FM-index sidecar offset overflow".to_string())?;
    let value = bytes
        .get(offset..end)
        .ok_or_else(|| "FM-index sidecar is truncated".to_string())?;
    value
        .try_into()
        .map(u64::from_le_bytes)
        .map_err(|_| "FM-index sidecar integer width mismatch".to_string())
}

fn read_u64_at(bytes: &[u8], cursor: &mut usize) -> Result<u64, String> {
    let value = read_u64(bytes, *cursor)?;
    *cursor = (*cursor)
        .checked_add(8)
        .ok_or_else(|| "FM-index sidecar cursor overflow".to_string())?;
    Ok(value)
}

fn read_byte(bytes: &[u8], cursor: &mut usize) -> Result<u8, String> {
    let value = *bytes
        .get(*cursor)
        .ok_or_else(|| "FM-index sidecar is truncated".to_string())?;
    *cursor = (*cursor)
        .checked_add(1)
        .ok_or_else(|| "FM-index sidecar cursor overflow".to_string())?;
    Ok(value)
}

fn read_bytes<'a>(bytes: &'a [u8], cursor: &mut usize) -> Result<&'a [u8], String> {
    let length = usize::try_from(read_u64_at(bytes, cursor)?)
        .map_err(|_| "FM-index sidecar length does not fit host memory".to_string())?;
    let end = cursor
        .checked_add(length)
        .ok_or_else(|| "FM-index sidecar length overflow".to_string())?;
    let value = bytes
        .get(*cursor..end)
        .ok_or_else(|| "FM-index sidecar is truncated".to_string())?;
    *cursor = end;
    Ok(value)
}

fn read_u32_vec(bytes: &[u8], cursor: &mut usize) -> Result<Vec<u32>, String> {
    let length = usize::try_from(read_u64_at(bytes, cursor)?)
        .map_err(|_| "FM-index sidecar vector length does not fit host memory".to_string())?;
    if length > bytes.len().saturating_sub(*cursor) / 4 {
        return Err("FM-index sidecar vector length is invalid".to_string());
    }
    let mut values = Vec::with_capacity(length);
    for _ in 0..length {
        let end = cursor
            .checked_add(4)
            .ok_or_else(|| "FM-index sidecar cursor overflow".to_string())?;
        let value = bytes
            .get(*cursor..end)
            .ok_or_else(|| "FM-index sidecar is truncated".to_string())?;
        let value = value
            .try_into()
            .map(u32::from_le_bytes)
            .map_err(|_| "FM-index sidecar integer width mismatch".to_string())?;
        values.push(value);
        *cursor = end;
    }
    Ok(values)
}

fn rank_at(ranks: &[u32], position: usize) -> u32 {
    ranks.get(position).copied().unwrap_or(u32::MAX)
}

fn counting_sort(
    input: &[u32],
    ranks: &[u32],
    offset: usize,
    classes: u32,
) -> Result<Vec<u32>, String> {
    let key_count = classes as usize + 1;
    let mut counts = vec![0usize; key_count];
    for value in input {
        let position = *value as usize;
        let key = if position + offset < ranks.len() {
            ranks[position + offset] as usize + 1
        } else {
            0
        };
        let count = counts
            .get_mut(key)
            .ok_or_else(|| "FM-index counting-sort key out of bounds".to_string())?;
        *count += 1;
    }
    let mut total = 0usize;
    for count in &mut counts {
        let current = *count;
        *count = total;
        total += current;
    }
    let mut output = vec![0u32; input.len()];
    for value in input {
        let position = *value as usize;
        let key = if position + offset < ranks.len() {
            ranks[position + offset] as usize + 1
        } else {
            0
        };
        let destination = &mut counts[key];
        output[*destination] = *value;
        *destination += 1;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fm_index_locates_aligned_and_non_aligned_patterns() {
        let source = BitBuffer::from_bit_values(
            &[1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 0, 0, 1, 1],
            BitOrder::Msb0,
        )
        .unwrap();
        let index = FmIndex::build(&source).unwrap();
        let needle = source
            .slice(crate::bits::BitRange::new(1, 5).unwrap())
            .unwrap();
        assert_eq!(index.search(&needle).unwrap(), vec![1, 4, 7]);
        let second = source
            .slice(crate::bits::BitRange::new(6, 11).unwrap())
            .unwrap();
        assert_eq!(index.search(&second).unwrap(), vec![0, 3, 6]);
    }

    #[test]
    fn persisted_fm_index_is_identity_bound_and_restart_safe() {
        let source = BitBuffer::from_bit_values(
            &[1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 0, 0, 1, 1],
            BitOrder::Msb0,
        )
        .unwrap();
        let identity = SourceIdentity {
            sha256: crate::source::sha256_hex(&source.to_bytes()),
            byte_len: source.byte_len() as u64,
            valid_bit_len: source.bit_len,
            bit_order: source.order,
            source_generation: None,
        };
        let index = FmIndex::build(&source).unwrap();
        let representation_generation = "representation:test";
        let persisted = index
            .to_persisted_bytes(&identity, representation_generation)
            .unwrap();
        let restored =
            FmIndex::from_persisted_bytes(&identity, representation_generation, &persisted)
                .unwrap();
        let needle = source
            .slice(crate::bits::BitRange::new(1, 5).unwrap())
            .unwrap();
        assert_eq!(
            restored.search(&needle).unwrap(),
            index.search(&needle).unwrap()
        );

        let mut corrupted = persisted.clone();
        *corrupted.last_mut().unwrap() ^= 1;
        assert!(
            FmIndex::from_persisted_bytes(&identity, representation_generation, &corrupted)
                .is_err()
        );

        let mut other_identity = identity.clone();
        other_identity.sha256 = "0".repeat(64);
        assert!(FmIndex::from_persisted_bytes(
            &other_identity,
            representation_generation,
            &persisted,
        )
        .is_err());
        assert!(
            FmIndex::from_persisted_bytes(&identity, "representation:stale", &persisted).is_err()
        );

        let mut generation_one = identity.clone();
        generation_one.source_generation = Some("original:registration-one".to_string());
        let mut generation_two = identity.clone();
        generation_two.source_generation = Some("original:registration-two".to_string());
        let generation_sidecar = index
            .to_persisted_bytes(&generation_one, representation_generation)
            .unwrap();
        assert!(FmIndex::from_persisted_bytes(
            &generation_two,
            representation_generation,
            &generation_sidecar,
        )
        .is_err());
    }

    #[test]
    fn persisted_index_rejects_valid_checksum_for_wrong_content() {
        let source = BitBuffer::from_bit_values(
            &[1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 0, 0, 1, 1],
            BitOrder::Msb0,
        )
        .unwrap();
        let other_source = BitBuffer::from_bit_values(
            &[0, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 0, 0, 1, 1],
            BitOrder::Msb0,
        )
        .unwrap();
        let identity = SourceIdentity {
            sha256: crate::source::sha256_hex(&source.to_bytes()),
            byte_len: source.byte_len() as u64,
            valid_bit_len: source.bit_len,
            bit_order: source.order,
            source_generation: None,
        };
        let other_identity = SourceIdentity {
            sha256: crate::source::sha256_hex(&other_source.to_bytes()),
            byte_len: other_source.byte_len() as u64,
            valid_bit_len: other_source.bit_len,
            bit_order: other_source.order,
            source_generation: None,
        };
        let representation_generation = "representation:test";
        let other_persisted = FmIndex::build(&other_source)
            .unwrap()
            .to_persisted_bytes(&other_identity, representation_generation)
            .unwrap();
        let digest_start = PERSISTED_MAGIC.len() + 4 + 8;
        let body_start = digest_start + 64;
        let mut raw =
            zstd::stream::decode_all(Cursor::new(&other_persisted[body_start..])).unwrap();
        let mut cursor = 0;
        let source_sha_range = {
            let length = read_u64_at(&raw, &mut cursor).unwrap() as usize;
            let start = cursor;
            cursor += length;
            start..cursor
        };
        assert_eq!(source_sha_range.len(), identity.sha256.len());
        raw[source_sha_range].copy_from_slice(identity.sha256.as_bytes());
        let source_generation_range = {
            let length = read_u64_at(&raw, &mut cursor).unwrap() as usize;
            let start = cursor;
            cursor += length;
            start..cursor
        };
        assert_eq!(
            source_generation_range.len(),
            identity.generation_id().len()
        );
        raw[source_generation_range].copy_from_slice(identity.generation_id().as_bytes());
        let digest = sha256_hex(&raw);
        let compressed = zstd::stream::encode_all(Cursor::new(&raw), 3).unwrap();
        let mut forged = Vec::new();
        forged.extend_from_slice(PERSISTED_MAGIC);
        forged.extend_from_slice(&PERSISTED_VERSION.to_le_bytes());
        forged.extend_from_slice(&(raw.len() as u64).to_le_bytes());
        forged.extend_from_slice(digest.as_bytes());
        forged.extend_from_slice(&compressed);
        assert_eq!(sha256_hex(&raw), digest);
        let error = FmIndex::from_persisted_bytes(&identity, representation_generation, &forged)
            .unwrap_err();
        assert!(error.contains("content") || error.contains("checkpoint"));
    }

    #[test]
    fn persisted_index_rejects_oversized_raw_length_before_decode() {
        let source = BitBuffer::from_bit_values(&[1, 0, 1, 1, 0, 1, 1, 0], BitOrder::Msb0).unwrap();
        let identity = SourceIdentity {
            sha256: crate::source::sha256_hex(&source.to_bytes()),
            byte_len: source.byte_len() as u64,
            valid_bit_len: source.bit_len,
            bit_order: source.order,
            source_generation: None,
        };
        let representation_generation = "representation:test";
        let mut persisted = FmIndex::build(&source)
            .unwrap()
            .to_persisted_bytes(&identity, representation_generation)
            .unwrap();
        let raw_len_start = PERSISTED_MAGIC.len() + 4;
        persisted[raw_len_start..raw_len_start + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        let error = FmIndex::from_persisted_bytes(&identity, representation_generation, &persisted)
            .unwrap_err();
        assert!(error.contains("raw length"));
    }
}
