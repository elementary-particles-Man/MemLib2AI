//! Deterministic THP-DICT-PACK v1 profile-0 codec.
//!
//! The pack is a derived carrier for a caller-owned semantic dictionary.  It
//! does not assign meaning to IDs and it does not replace the authoritative
//! source.  The byte layout is:
//!
//! ```text
//! deterministic-CBOR header-map || encoded payload
//! ```
//!
//! Profile 0 deliberately carries the raw/id-delta payload.  Small LIVE
//! deltas therefore do not pay a compression setup cost.  PIG's larger
//! compression artifacts remain a separate profile and are rejected here
//! until their decoder contract is implemented.

use crate::bits::BitOrder;
use sha2::{Digest, Sha256};
use std::fmt;

pub const THP_DICT_PACK_FORMAT: u64 = 1;
pub const THP_DICT_PACK_PROFILE_RAW_ID_DELTA: u64 = 0;
pub const THP_DICT_PACK_PROFILE_PIG_STORAGE: u64 = 1;
const HEADER_FIELD_COUNT: usize = 11;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ThpDictPackHeader {
    pub semantic_dict_hash: [u8; 32],
    pub protocol_spec_hash: [u8; 32],
    pub dictionary_generation: u64,
    pub entry_count: u64,
    pub bit_order: BitOrder,
    pub valid_bit_len: u64,
    pub raw_byte_len: u64,
    pub pack_profile: u64,
    pub pack_hash: [u8; 32],
    pub representation_generation: [u8; 32],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ThpDictPack {
    pub header: ThpDictPackHeader,
    pub payload: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ThpDictPackRawInput<'a> {
    pub semantic_dict_hash: [u8; 32],
    pub protocol_spec_hash: [u8; 32],
    pub dictionary_generation: u64,
    pub entry_count: u64,
    pub bit_order: BitOrder,
    pub valid_bit_len: u64,
    pub representation_generation: [u8; 32],
    pub payload: &'a [u8],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThpDictPackError {
    Truncated,
    InvalidCbor,
    NonCanonicalCbor,
    InvalidHeader,
    UnsupportedProfile,
    PayloadLengthMismatch,
    PayloadHashMismatch,
    BindingMismatch,
}

impl fmt::Display for ThpDictPackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Truncated => "truncated THP-DICT-PACK",
            Self::InvalidCbor => "invalid THP-DICT-PACK CBOR",
            Self::NonCanonicalCbor => "non-canonical THP-DICT-PACK CBOR",
            Self::InvalidHeader => "invalid THP-DICT-PACK header",
            Self::UnsupportedProfile => "unsupported THP-DICT-PACK profile",
            Self::PayloadLengthMismatch => "THP-DICT-PACK payload length mismatch",
            Self::PayloadHashMismatch => "THP-DICT-PACK payload hash mismatch",
            Self::BindingMismatch => "THP-DICT-PACK semantic binding mismatch",
        };
        f.write_str(message)
    }
}

impl std::error::Error for ThpDictPackError {}

impl ThpDictPack {
    /// Build and encode the uncompressed profile-0 pack.
    pub fn encode_raw(input: &ThpDictPackRawInput<'_>) -> Result<Vec<u8>, ThpDictPackError> {
        let header = ThpDictPackHeader {
            semantic_dict_hash: input.semantic_dict_hash,
            protocol_spec_hash: input.protocol_spec_hash,
            dictionary_generation: input.dictionary_generation,
            entry_count: input.entry_count,
            bit_order: input.bit_order,
            valid_bit_len: input.valid_bit_len,
            raw_byte_len: input.payload.len() as u64,
            pack_profile: THP_DICT_PACK_PROFILE_RAW_ID_DELTA,
            pack_hash: sha256_digest(input.payload),
            representation_generation: input.representation_generation,
        };
        Self::encode(&header, input.payload)
    }

    /// Encode a validated header and payload.
    pub fn encode(header: &ThpDictPackHeader, payload: &[u8]) -> Result<Vec<u8>, ThpDictPackError> {
        validate_header(header, payload)?;
        let mut out = Vec::with_capacity(payload.len() + 160);
        encode_header(&mut out, header);
        out.extend_from_slice(payload);
        Ok(out)
    }

    /// Decode and validate a complete pack, including the payload hash.
    pub fn decode(bytes: &[u8]) -> Result<Self, ThpDictPackError> {
        let (header, payload_offset) = decode_header(bytes)?;
        let payload = bytes
            .get(payload_offset..)
            .ok_or(ThpDictPackError::Truncated)?
            .to_vec();
        validate_header(&header, &payload)?;
        Ok(Self { header, payload })
    }

    pub fn restore_payload(&self) -> Result<&[u8], ThpDictPackError> {
        validate_header(&self.header, &self.payload)?;
        Ok(&self.payload)
    }

    pub fn validate_binding(
        &self,
        semantic_dict_hash: &[u8; 32],
        protocol_spec_hash: &[u8; 32],
        dictionary_generation: u64,
    ) -> Result<(), ThpDictPackError> {
        self.restore_payload()?;
        if &self.header.semantic_dict_hash != semantic_dict_hash
            || &self.header.protocol_spec_hash != protocol_spec_hash
            || self.header.dictionary_generation != dictionary_generation
        {
            return Err(ThpDictPackError::BindingMismatch);
        }
        Ok(())
    }
}

fn validate_header(header: &ThpDictPackHeader, payload: &[u8]) -> Result<(), ThpDictPackError> {
    if header.pack_profile != THP_DICT_PACK_PROFILE_RAW_ID_DELTA {
        return Err(ThpDictPackError::UnsupportedProfile);
    }
    if header.raw_byte_len != payload.len() as u64 {
        return Err(ThpDictPackError::PayloadLengthMismatch);
    }
    if header.valid_bit_len > header.raw_byte_len.saturating_mul(8) {
        return Err(ThpDictPackError::InvalidHeader);
    }
    if sha256_digest(payload) != header.pack_hash {
        return Err(ThpDictPackError::PayloadHashMismatch);
    }
    Ok(())
}

fn sha256_digest(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut result = [0u8; 32];
    result.copy_from_slice(&digest);
    result
}

fn encode_header(out: &mut Vec<u8>, header: &ThpDictPackHeader) {
    push_type_len(out, 5, HEADER_FIELD_COUNT as u64);
    push_uint(out, 0);
    push_uint(out, THP_DICT_PACK_FORMAT);
    push_uint(out, 1);
    push_bytes(out, &header.semantic_dict_hash);
    push_uint(out, 2);
    push_bytes(out, &header.protocol_spec_hash);
    push_uint(out, 3);
    push_uint(out, header.dictionary_generation);
    push_uint(out, 4);
    push_uint(out, header.entry_count);
    push_uint(out, 5);
    push_uint(
        out,
        match header.bit_order {
            BitOrder::Msb0 => 0,
            BitOrder::Lsb0 => 1,
        },
    );
    push_uint(out, 6);
    push_uint(out, header.valid_bit_len);
    push_uint(out, 7);
    push_uint(out, header.raw_byte_len);
    push_uint(out, 8);
    push_uint(out, header.pack_profile);
    push_uint(out, 9);
    push_bytes(out, &header.pack_hash);
    push_uint(out, 10);
    push_bytes(out, &header.representation_generation);
}

fn decode_header(bytes: &[u8]) -> Result<(ThpDictPackHeader, usize), ThpDictPackError> {
    let mut reader = Reader::new(bytes);
    if reader.read_map_len()? != HEADER_FIELD_COUNT {
        return Err(ThpDictPackError::InvalidHeader);
    }
    let mut previous_key = None;
    let mut seen = [false; HEADER_FIELD_COUNT];
    let mut format = None;
    let mut semantic_dict_hash = None;
    let mut protocol_spec_hash = None;
    let mut dictionary_generation = None;
    let mut entry_count = None;
    let mut bit_order = None;
    let mut valid_bit_len = None;
    let mut raw_byte_len = None;
    let mut pack_profile = None;
    let mut pack_hash = None;
    let mut representation_generation = None;

    for _ in 0..HEADER_FIELD_COUNT {
        let key = reader.read_uint()?;
        if key >= HEADER_FIELD_COUNT as u64 || previous_key.is_some_and(|previous| key <= previous)
        {
            return Err(ThpDictPackError::NonCanonicalCbor);
        }
        previous_key = Some(key);
        seen[key as usize] = true;
        match key {
            0 => format = Some(reader.read_uint()?),
            1 => semantic_dict_hash = Some(reader.read_digest()?),
            2 => protocol_spec_hash = Some(reader.read_digest()?),
            3 => dictionary_generation = Some(reader.read_uint()?),
            4 => entry_count = Some(reader.read_uint()?),
            5 => bit_order = Some(reader.read_uint()?),
            6 => valid_bit_len = Some(reader.read_uint()?),
            7 => raw_byte_len = Some(reader.read_uint()?),
            8 => pack_profile = Some(reader.read_uint()?),
            9 => pack_hash = Some(reader.read_digest()?),
            10 => representation_generation = Some(reader.read_digest()?),
            _ => return Err(ThpDictPackError::InvalidHeader),
        }
    }
    if !seen.iter().all(|present| *present) || format != Some(THP_DICT_PACK_FORMAT) {
        return Err(ThpDictPackError::InvalidHeader);
    }
    let bit_order = match bit_order.ok_or(ThpDictPackError::InvalidHeader)? {
        0 => BitOrder::Msb0,
        1 => BitOrder::Lsb0,
        _ => return Err(ThpDictPackError::InvalidHeader),
    };
    Ok((
        ThpDictPackHeader {
            semantic_dict_hash: semantic_dict_hash.ok_or(ThpDictPackError::InvalidHeader)?,
            protocol_spec_hash: protocol_spec_hash.ok_or(ThpDictPackError::InvalidHeader)?,
            dictionary_generation: dictionary_generation.ok_or(ThpDictPackError::InvalidHeader)?,
            entry_count: entry_count.ok_or(ThpDictPackError::InvalidHeader)?,
            bit_order,
            valid_bit_len: valid_bit_len.ok_or(ThpDictPackError::InvalidHeader)?,
            raw_byte_len: raw_byte_len.ok_or(ThpDictPackError::InvalidHeader)?,
            pack_profile: pack_profile.ok_or(ThpDictPackError::InvalidHeader)?,
            pack_hash: pack_hash.ok_or(ThpDictPackError::InvalidHeader)?,
            representation_generation: representation_generation
                .ok_or(ThpDictPackError::InvalidHeader)?,
        },
        reader.position(),
    ))
}

fn push_uint(out: &mut Vec<u8>, value: u64) {
    push_type_len(out, 0, value);
}

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    push_type_len(out, 2, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn push_type_len(out: &mut Vec<u8>, major: u8, value: u64) {
    let prefix = major << 5;
    if value <= 23 {
        out.push(prefix | value as u8);
    } else if value <= u8::MAX as u64 {
        out.extend_from_slice(&[prefix | 24, value as u8]);
    } else if value <= u16::MAX as u64 {
        out.push(prefix | 25);
        out.extend_from_slice(&(value as u16).to_be_bytes());
    } else if value <= u32::MAX as u64 {
        out.push(prefix | 26);
        out.extend_from_slice(&(value as u32).to_be_bytes());
    } else {
        out.push(prefix | 27);
        out.extend_from_slice(&value.to_be_bytes());
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn position(&self) -> usize {
        self.offset
    }

    fn read_initial(&mut self) -> Result<(u8, u8), ThpDictPackError> {
        let byte = *self
            .bytes
            .get(self.offset)
            .ok_or(ThpDictPackError::Truncated)?;
        self.offset += 1;
        Ok((byte >> 5, byte & 0x1f))
    }

    fn read_argument(&mut self, additional: u8) -> Result<u64, ThpDictPackError> {
        let (value, width) = match additional {
            0..=23 => (additional as u64, 0),
            24 => (self.read_fixed::<1>()?[0] as u64, 1),
            25 => (u16::from_be_bytes(self.read_fixed::<2>()?) as u64, 2),
            26 => (u32::from_be_bytes(self.read_fixed::<4>()?) as u64, 4),
            27 => (u64::from_be_bytes(self.read_fixed::<8>()?), 8),
            _ => return Err(ThpDictPackError::InvalidCbor),
        };
        let minimal = match width {
            0 => true,
            1 => value >= 24,
            2 => value > u8::MAX as u64,
            4 => value > u16::MAX as u64,
            8 => value > u32::MAX as u64,
            _ => false,
        };
        if !minimal {
            return Err(ThpDictPackError::NonCanonicalCbor);
        }
        Ok(value)
    }

    fn read_fixed<const N: usize>(&mut self) -> Result<[u8; N], ThpDictPackError> {
        let end = self
            .offset
            .checked_add(N)
            .ok_or(ThpDictPackError::Truncated)?;
        let bytes = self
            .bytes
            .get(self.offset..end)
            .ok_or(ThpDictPackError::Truncated)?;
        let mut result = [0u8; N];
        result.copy_from_slice(bytes);
        self.offset = end;
        Ok(result)
    }

    fn read_uint(&mut self) -> Result<u64, ThpDictPackError> {
        let (major, additional) = self.read_initial()?;
        if major != 0 {
            return Err(ThpDictPackError::InvalidCbor);
        }
        self.read_argument(additional)
    }

    fn read_map_len(&mut self) -> Result<usize, ThpDictPackError> {
        let (major, additional) = self.read_initial()?;
        if major != 5 {
            return Err(ThpDictPackError::InvalidCbor);
        }
        let length = self.read_argument(additional)?;
        usize::try_from(length).map_err(|_| ThpDictPackError::InvalidHeader)
    }

    fn read_bytes(&mut self) -> Result<&'a [u8], ThpDictPackError> {
        let (major, additional) = self.read_initial()?;
        if major != 2 {
            return Err(ThpDictPackError::InvalidCbor);
        }
        let length = usize::try_from(self.read_argument(additional)?)
            .map_err(|_| ThpDictPackError::InvalidHeader)?;
        let end = self
            .offset
            .checked_add(length)
            .ok_or(ThpDictPackError::Truncated)?;
        let value = self
            .bytes
            .get(self.offset..end)
            .ok_or(ThpDictPackError::Truncated)?;
        self.offset = end;
        Ok(value)
    }

    fn read_digest(&mut self) -> Result<[u8; 32], ThpDictPackError> {
        let bytes = self.read_bytes()?;
        if bytes.len() != 32 {
            return Err(ThpDictPackError::InvalidHeader);
        }
        let mut digest = [0u8; 32];
        digest.copy_from_slice(bytes);
        Ok(digest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(value: u8) -> [u8; 32] {
        [value; 32]
    }

    #[test]
    fn raw_pack_roundtrip_preserves_non_byte_aligned_identity() {
        let encoded = ThpDictPack::encode_raw(&ThpDictPackRawInput {
            semantic_dict_hash: digest(1),
            protocol_spec_hash: digest(2),
            dictionary_generation: 7,
            entry_count: 12,
            bit_order: BitOrder::Lsb0,
            valid_bit_len: 17,
            representation_generation: digest(3),
            payload: &[0xa5, 0x81, 0x00],
        })
        .unwrap();
        let decoded = ThpDictPack::decode(&encoded).unwrap();
        assert_eq!(decoded.header.semantic_dict_hash, digest(1));
        assert_eq!(decoded.header.protocol_spec_hash, digest(2));
        assert_eq!(decoded.header.bit_order, BitOrder::Lsb0);
        assert_eq!(decoded.header.valid_bit_len, 17);
        assert_eq!(decoded.restore_payload().unwrap(), &[0xa5, 0x81, 0x00]);
        decoded.validate_binding(&digest(1), &digest(2), 7).unwrap();
    }

    #[test]
    fn tampered_payload_and_binding_are_rejected() {
        let mut encoded = ThpDictPack::encode_raw(&ThpDictPackRawInput {
            semantic_dict_hash: digest(1),
            protocol_spec_hash: digest(2),
            dictionary_generation: 1,
            entry_count: 1,
            bit_order: BitOrder::Msb0,
            valid_bit_len: 8,
            representation_generation: digest(3),
            payload: &[0x42],
        })
        .unwrap();
        *encoded.last_mut().unwrap() ^= 1;
        assert_eq!(
            ThpDictPack::decode(&encoded),
            Err(ThpDictPackError::PayloadHashMismatch)
        );
        let pack = ThpDictPack::decode(
            &ThpDictPack::encode_raw(&ThpDictPackRawInput {
                semantic_dict_hash: digest(1),
                protocol_spec_hash: digest(2),
                dictionary_generation: 1,
                entry_count: 1,
                bit_order: BitOrder::Msb0,
                valid_bit_len: 8,
                representation_generation: digest(3),
                payload: &[0x42],
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            pack.validate_binding(&digest(1), &digest(2), 2),
            Err(ThpDictPackError::BindingMismatch)
        );
    }

    #[test]
    fn noncanonical_header_is_rejected_before_payload_use() {
        let mut encoded = ThpDictPack::encode_raw(&ThpDictPackRawInput {
            semantic_dict_hash: digest(1),
            protocol_spec_hash: digest(2),
            dictionary_generation: 1,
            entry_count: 1,
            bit_order: BitOrder::Msb0,
            valid_bit_len: 8,
            representation_generation: digest(3),
            payload: &[0x42],
        })
        .unwrap();
        // Replace the canonical format value 0x01 with uint(1) in two bytes.
        let format_pos = encoded.iter().position(|byte| *byte == 0x01).unwrap();
        encoded.splice(format_pos..format_pos + 1, [0x18, 0x01]);
        assert_eq!(
            ThpDictPack::decode(&encoded),
            Err(ThpDictPackError::NonCanonicalCbor)
        );
    }
}
