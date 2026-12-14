use crate::bits::{BitBuffer, BitOrder};
use crate::source::{sha256_hex, SourceIdentity};
use std::io::Cursor;

const RANK_CHECKPOINT_STRIDE: usize = 512;
const SAMPLE_STRIDE: usize = 512;
const PERSISTED_MAGIC: &[u8; 8] = b"PIGFMIDX";
const PERSISTED_VERSION: u32 = 1;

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
    pub fn to_persisted_bytes(&self, identity: &SourceIdentity) -> Result<Vec<u8>, String> {
        if self.source_bit_len != identity.valid_bit_len {
            return Err("FM-index/source valid bit length mismatch".to_string());
        }
        let mut raw = Vec::new();
        put_bytes(&mut raw, identity.sha256.as_bytes());
        put_u64(&mut raw, identity.byte_len);
        put_u64(&mut raw, identity.valid_bit_len);
        raw.push(match identity.bit_order {
            BitOrder::Msb0 => 0,
            BitOrder::Lsb0 => 1,
        });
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
    pub fn from_persisted_bytes(identity: &SourceIdentity, bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < PERSISTED_MAGIC.len() + 4 + 8 + 64 {
            return Err("FM-index sidecar is truncated".to_string());
        }
        if &bytes[..8] != PERSISTED_MAGIC {
            return Err("FM-index sidecar magic mismatch".to_string());
        }
        let version = read_u32(bytes, 8)?;
        if version != PERSISTED_VERSION {
            return Err(format!("unsupported FM-index sidecar version {version}"));
        }
        let raw_len = read_u64(bytes, 12)? as usize;
        let digest_start = 20;
        let digest_end = digest_start + 64;
        let expected_digest = std::str::from_utf8(&bytes[digest_start..digest_end])
            .map_err(|_| "FM-index sidecar checksum is not UTF-8".to_string())?;
        let raw = zstd::stream::decode_all(Cursor::new(&bytes[digest_end..]))
            .map_err(|error| format!("FM-index sidecar decompression: {error}"))?;
        if raw.len() != raw_len || sha256_hex(&raw) != expected_digest {
            return Err("FM-index sidecar checksum or length mismatch".to_string());
        }
        let mut cursor = 0usize;
        let source_sha = String::from_utf8(read_bytes(&raw, &mut cursor)?.to_vec())
            .map_err(|_| "FM-index source identity is not UTF-8".to_string())?;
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
        {
            return Err("FM-index sidecar Source Identity mismatch".to_string());
        }
        let source_bit_len = read_u64_at(&raw, &mut cursor)?;
        let sentinel_row = read_u64_at(&raw, &mut cursor)?;
        let zero_count = read_u64_at(&raw, &mut cursor)?;
        let bwt_bit_len = read_u64_at(&raw, &mut cursor)?;
        let bwt_bytes = read_bytes(&raw, &mut cursor)?.to_vec();
        let zero_checkpoints = read_u32_vec(&raw, &mut cursor)?;
        let sampled_rows = read_u32_vec(&raw, &mut cursor)?;
        let sampled_suffixes = read_u32_vec(&raw, &mut cursor)?;
        if cursor != raw.len()
            || source_bit_len != identity.valid_bit_len
            || bwt_bit_len != source_bit_len.saturating_add(1)
            || sentinel_row >= bwt_bit_len
            || zero_count > bwt_bit_len
            || zero_checkpoints.is_empty()
            || sampled_rows.len() != sampled_suffixes.len()
            || sampled_rows.windows(2).any(|pair| pair[0] >= pair[1])
            || sampled_suffixes
                .iter()
                .any(|suffix| *suffix as u64 > source_bit_len)
        {
            return Err("FM-index sidecar structural validation failed".to_string());
        }
        let bwt = BitBuffer::from_bytes(bwt_bytes, bwt_bit_len, BitOrder::Msb0)
            .map_err(|error| format!("FM-index BWT: {error}"))?;
        Ok(Self {
            source_bit_len,
            bwt,
            sentinel_row,
            zero_count,
            zero_checkpoints,
            sampled_rows,
            sampled_suffixes,
        })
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
    if length > bytes.len() / 4 {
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
        };
        let index = FmIndex::build(&source).unwrap();
        let persisted = index.to_persisted_bytes(&identity).unwrap();
        let restored = FmIndex::from_persisted_bytes(&identity, &persisted).unwrap();
        let needle = source
            .slice(crate::bits::BitRange::new(1, 5).unwrap())
            .unwrap();
        assert_eq!(
            restored.search(&needle).unwrap(),
            index.search(&needle).unwrap()
        );

        let mut corrupted = persisted.clone();
        *corrupted.last_mut().unwrap() ^= 1;
        assert!(FmIndex::from_persisted_bytes(&identity, &corrupted).is_err());

        let mut other_identity = identity.clone();
        other_identity.sha256 = "0".repeat(64);
        assert!(FmIndex::from_persisted_bytes(&other_identity, &persisted).is_err());
    }
}
