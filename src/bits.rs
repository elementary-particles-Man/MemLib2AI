use serde::{Deserialize, Serialize};
use std::fmt;

/// Bit numbering for a byte.  The source identity records this explicitly so
/// byte offsets and bit offsets cannot be silently interchanged.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum BitOrder {
    #[default]
    Msb0,
    Lsb0,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BitRange {
    pub start: u64,
    pub end: u64,
}

impl BitRange {
    pub fn new(start: u64, end: u64) -> Result<Self, BitError> {
        if start > end {
            return Err(BitError::InvalidRange { start, end });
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

/// A byte-backed bit string with an independent valid bit length.
///
/// The final byte may contain padding bits.  Padding is never considered part
/// of the value and is cleared when a new buffer is created.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BitBuffer {
    pub bytes: Vec<u8>,
    pub bit_len: u64,
    pub order: BitOrder,
}

#[derive(Debug, Eq, PartialEq)]
pub enum BitError {
    InvalidRange { start: u64, end: u64 },
    OutOfBounds { position: u64, bit_len: u64 },
    InvalidBit(u8),
    TooLarge,
}

impl fmt::Display for BitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRange { start, end } => write!(f, "invalid bit range {start}..{end}"),
            Self::OutOfBounds { position, bit_len } => {
                write!(f, "bit position {position} outside 0..{bit_len}")
            }
            Self::InvalidBit(bit) => write!(f, "bit value {bit} is not 0 or 1"),
            Self::TooLarge => write!(f, "bit length does not fit in memory"),
        }
    }
}

impl std::error::Error for BitError {}

impl BitBuffer {
    pub fn empty(order: BitOrder) -> Self {
        Self {
            bytes: Vec::new(),
            bit_len: 0,
            order,
        }
    }

    pub fn from_bytes(mut bytes: Vec<u8>, bit_len: u64, order: BitOrder) -> Result<Self, BitError> {
        let required = bit_len.checked_add(7).ok_or(BitError::TooLarge)? / 8;
        if required > bytes.len() as u64 {
            return Err(BitError::OutOfBounds {
                position: bit_len,
                bit_len: (bytes.len() as u64) * 8,
            });
        }
        bytes.truncate(required as usize);
        let mut result = Self {
            bytes,
            bit_len,
            order,
        };
        result.clear_padding();
        Ok(result)
    }

    pub fn from_bit_values(values: &[u8], order: BitOrder) -> Result<Self, BitError> {
        let mut result = Self::empty(order);
        for value in values {
            result.push_bit(*value)?;
        }
        Ok(result)
    }

    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }

    pub fn valid_bit_len(&self) -> u64 {
        self.bit_len
    }

    pub fn get_bit(&self, position: u64) -> Result<u8, BitError> {
        if position >= self.bit_len {
            return Err(BitError::OutOfBounds {
                position,
                bit_len: self.bit_len,
            });
        }
        let byte = self.bytes[(position / 8) as usize];
        let offset = (position % 8) as u8;
        Ok(match self.order {
            BitOrder::Msb0 => (byte >> (7 - offset)) & 1,
            BitOrder::Lsb0 => (byte >> offset) & 1,
        })
    }

    pub fn push_bit(&mut self, bit: u8) -> Result<(), BitError> {
        if bit > 1 {
            return Err(BitError::InvalidBit(bit));
        }
        let position = self.bit_len;
        if position.is_multiple_of(8) {
            self.bytes.push(0);
        }
        let index = (position / 8) as usize;
        let offset = (position % 8) as u8;
        if bit == 1 {
            match self.order {
                BitOrder::Msb0 => self.bytes[index] |= 1 << (7 - offset),
                BitOrder::Lsb0 => self.bytes[index] |= 1 << offset,
            }
        }
        self.bit_len += 1;
        Ok(())
    }

    pub fn push_bits(&mut self, other: &BitBuffer) -> Result<(), BitError> {
        for position in 0..other.bit_len {
            self.push_bit(other.get_bit(position)?)?;
        }
        Ok(())
    }

    pub fn read_bits(&self, start: u64, length: u8) -> Result<u64, BitError> {
        if length > 64 {
            return Err(BitError::TooLarge);
        }
        let end = start.checked_add(length as u64).ok_or(BitError::TooLarge)?;
        if end > self.bit_len {
            return Err(BitError::OutOfBounds {
                position: end,
                bit_len: self.bit_len,
            });
        }
        let mut value = 0u64;
        for position in start..end {
            value = (value << 1) | self.get_bit(position)? as u64;
        }
        Ok(value)
    }

    pub fn slice(&self, range: BitRange) -> Result<Self, BitError> {
        if range.end > self.bit_len {
            return Err(BitError::OutOfBounds {
                position: range.end,
                bit_len: self.bit_len,
            });
        }
        let mut result = Self::empty(self.order);
        for position in range.start..range.end {
            result.push_bit(self.get_bit(position)?)?;
        }
        Ok(result)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.bytes.clone()
    }

    pub fn clear_padding(&mut self) {
        if self.bit_len == 0 || self.bytes.is_empty() || self.bit_len.is_multiple_of(8) {
            return;
        }
        let used = (self.bit_len % 8) as u8;
        let mask = match self.order {
            BitOrder::Msb0 => 0xff << (8 - used),
            BitOrder::Lsb0 => (1u16 << used) as u8 - 1,
        };
        if let Some(last) = self.bytes.last_mut() {
            *last &= mask;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_byte_aligned_msb0_round_trips() {
        let bits = BitBuffer::from_bit_values(&[1, 0, 1, 1, 0], BitOrder::Msb0).unwrap();
        assert_eq!(bits.bytes, vec![0b10110000]);
        assert_eq!(
            bits.slice(BitRange::new(1, 4).unwrap()).unwrap().bytes,
            vec![0b01100000]
        );
        assert_eq!(bits.read_bits(0, 5).unwrap(), 0b10110);
    }

    #[test]
    fn non_byte_aligned_lsb0_round_trips() {
        let bits = BitBuffer::from_bit_values(&[1, 0, 1, 1, 0], BitOrder::Lsb0).unwrap();
        assert_eq!(bits.bytes, vec![0b00001101]);
        assert_eq!(bits.get_bit(3).unwrap(), 1);
    }
}
