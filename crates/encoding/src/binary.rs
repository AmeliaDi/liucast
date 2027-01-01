use alloc::vec::Vec;
use core::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EncodingError {
    UnexpectedEnd,
    InvalidVarint,
    InvalidBase64,
    InvalidUtf8,
    InvalidJson(&'static str),
    InvalidNumber,
    InvalidEscape,
    DepthLimit,
}

impl fmt::Display for EncodingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEnd => write!(f, "unexpected end of input"),
            Self::InvalidVarint => write!(f, "invalid variable-length integer"),
            Self::InvalidBase64 => write!(f, "invalid base64"),
            Self::InvalidUtf8 => write!(f, "invalid UTF-8"),
            Self::InvalidJson(reason) => write!(f, "invalid JSON: {reason}"),
            Self::InvalidNumber => write!(f, "invalid number"),
            Self::InvalidEscape => write!(f, "invalid escape sequence"),
            Self::DepthLimit => write!(f, "nesting depth limit exceeded"),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ByteWriter {
    bytes: Vec<u8>,
}

impl ByteWriter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
        }
    }

    pub fn push_u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    pub fn push_u16_le(&mut self, value: u16) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn push_u32_le(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn push_u64_le(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn push_u16_be(&mut self, value: u16) {
        self.bytes.extend_from_slice(&value.to_be_bytes());
    }

    pub fn push_u32_be(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_be_bytes());
    }

    pub fn push_u64_be(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_be_bytes());
    }

    pub fn push_bytes(&mut self, value: &[u8]) {
        self.bytes.extend_from_slice(value);
    }

    // TODO(opt-hw): generic varint encoding; consider a fixed-width fast path or
    // vectorized batch encoding if protocol serialization becomes hot.
    pub fn push_var_u64(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.bytes.push((value as u8) | 0x80);
            value >>= 7;
        }
        self.bytes.push(value as u8);
    }

    pub fn into_vec(self) -> Vec<u8> {
        self.bytes
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.bytes
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

pub struct ByteReader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> ByteReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    pub fn position(&self) -> usize {
        self.position
    }

    pub fn remaining(&self) -> usize {
        self.remaining_bytes().len()
    }

    pub fn remaining_bytes(&self) -> &'a [u8] {
        &self.data[self.position..]
    }

    pub fn read_u8(&mut self) -> Result<u8, EncodingError> {
        let value = *self
            .data
            .get(self.position)
            .ok_or(EncodingError::UnexpectedEnd)?;
        self.position += 1;
        Ok(value)
    }

    pub fn read_u16_le(&mut self) -> Result<u16, EncodingError> {
        let bytes = self.read_array::<2>()?;
        Ok(u16::from_le_bytes(bytes))
    }

    pub fn read_u32_le(&mut self) -> Result<u32, EncodingError> {
        let bytes = self.read_array::<4>()?;
        Ok(u32::from_le_bytes(bytes))
    }

    pub fn read_u64_le(&mut self) -> Result<u64, EncodingError> {
        let bytes = self.read_array::<8>()?;
        Ok(u64::from_le_bytes(bytes))
    }

    pub fn read_u16_be(&mut self) -> Result<u16, EncodingError> {
        let bytes = self.read_array::<2>()?;
        Ok(u16::from_be_bytes(bytes))
    }

    pub fn read_u32_be(&mut self) -> Result<u32, EncodingError> {
        let bytes = self.read_array::<4>()?;
        Ok(u32::from_be_bytes(bytes))
    }

    pub fn read_u64_be(&mut self) -> Result<u64, EncodingError> {
        let bytes = self.read_array::<8>()?;
        Ok(u64::from_be_bytes(bytes))
    }

    pub fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], EncodingError> {
        let end = self
            .position
            .checked_add(len)
            .ok_or(EncodingError::UnexpectedEnd)?;
        if end > self.data.len() {
            return Err(EncodingError::UnexpectedEnd);
        }
        let slice = &self.data[self.position..end];
        self.position = end;
        Ok(slice)
    }

    // TODO(opt-hw): per-byte varint decoding is bounded and portable; consider
    // unrolled 1–10-byte decoding or batch SIMD for network payloads.
    pub fn read_var_u64(&mut self) -> Result<u64, EncodingError> {
        let mut value = 0_u64;
        for shift in (0..70).step_by(7) {
            let byte = self.read_u8()?;
            if shift == 63 && byte > 1 {
                return Err(EncodingError::InvalidVarint);
            }
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(EncodingError::InvalidVarint)
    }

    fn read_array<const N: usize>(&mut self) -> Result<[u8; N], EncodingError> {
        let mut out = [0_u8; N];
        out.copy_from_slice(self.read_bytes(N)?);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_round_trip_and_varint() {
        let mut writer = ByteWriter::new();
        writer.push_u32_le(0x1234_5678);
        writer.push_u64_be(0x0102_0304_0506_0708);
        writer.push_var_u64(624_485);
        let bytes = writer.into_vec();
        let mut reader = ByteReader::new(&bytes);
        assert_eq!(reader.read_u32_le().unwrap(), 0x1234_5678);
        assert_eq!(reader.read_u64_be().unwrap(), 0x0102_0304_0506_0708);
        assert_eq!(reader.read_var_u64().unwrap(), 624_485);
        assert_eq!(reader.remaining(), 0);
    }
}
