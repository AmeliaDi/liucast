use alloc::vec;
use alloc::vec::Vec;

use crate::CodecError;

#[derive(Clone)]
pub struct BitWriter {
    bytes: Vec<u8>,
    current: u8,
    used: u8,
}

impl BitWriter {
    pub fn new() -> Self {
        Self {
            bytes: Vec::new(),
            current: 0,
            used: 0,
        }
    }

    pub fn write_bit(&mut self, bit: bool) {
        if bit {
            self.current |= 1 << (7 - self.used);
        }
        self.used += 1;
        if self.used == 8 {
            self.bytes.push(self.current);
            self.current = 0;
            self.used = 0;
        }
    }

    pub fn write_bits(&mut self, value: u64, count: u8) {
        assert!(count <= 64);
        for shift in (0..count).rev() {
            self.write_bit((value >> shift) & 1 != 0);
        }
    }

    pub fn write_ue(&mut self, value: u32) {
        let code_num = value as u64 + 1;
        let leading_zeros = 63 - code_num.leading_zeros();
        self.write_bits(0, leading_zeros as u8);
        self.write_bits(code_num, leading_zeros as u8 + 1);
    }

    pub fn write_se(&mut self, value: i32) {
        let code_num = if value <= 0 {
            (-(value as i64) * 2) as u32
        } else {
            (value as i64 * 2 - 1) as u32
        };
        self.write_ue(code_num);
    }

    /// Write rbsp_trailing_bits: one 1 bit followed by zero alignment bits.
    pub fn finish_rbsp(mut self) -> Vec<u8> {
        self.write_bit(true);
        while self.used != 0 {
            self.write_bit(false);
        }
        self.bytes
    }

    /// Number of bits written so far, including the pending partial byte.
    pub fn bit_len(&self) -> usize {
        self.bytes.len() * 8 + usize::from(self.used)
    }

    pub fn finish(self) -> Vec<u8> {
        if self.used == 0 {
            self.bytes
        } else {
            let mut bytes = self.bytes;
            bytes.push(self.current);
            bytes
        }
    }
}

impl Default for BitWriter {
    fn default() -> Self {
        Self::new()
    }
}

pub struct BitReader<'a> {
    bytes: &'a [u8],
    bit_position: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            bit_position: 0,
        }
    }

    pub fn read_bit(&mut self) -> Result<bool, CodecError> {
        if self.bit_position >= self.bytes.len() * 8 {
            return Err(CodecError::InvalidBitstream("unexpected end of bitstream"));
        }
        let byte = self.bytes[self.bit_position / 8];
        let bit = (byte >> (7 - self.bit_position % 8)) & 1 != 0;
        self.bit_position += 1;
        Ok(bit)
    }

    pub fn read_bits(&mut self, count: u8) -> Result<u64, CodecError> {
        if count > 64 {
            return Err(CodecError::InvalidBitstream("bit read wider than 64 bits"));
        }
        let mut value = 0_u64;
        for _ in 0..count {
            value = (value << 1) | u64::from(self.read_bit()?);
        }
        Ok(value)
    }

    pub fn read_ue(&mut self) -> Result<u32, CodecError> {
        let mut leading_zeros = 0_u8;
        while !self.read_bit()? {
            leading_zeros += 1;
            if leading_zeros > 31 {
                return Err(CodecError::InvalidBitstream("oversized Exp-Golomb value"));
            }
        }
        let suffix = self.read_bits(leading_zeros)? as u32;
        Ok((1_u32 << leading_zeros) - 1 + suffix)
    }

    pub fn remaining_bits(&self) -> usize {
        self.bytes.len() * 8 - self.bit_position
    }
}

/// Remove emulation-prevention bytes from an RBSP NAL payload (not including
/// the NAL header).
pub fn escape_rbsp(rbsp: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(rbsp.len());
    let mut zero_count = 0_u8;
    for byte in rbsp {
        if zero_count >= 2 && *byte <= 0x03 {
            output.push(0x03);
            zero_count = 0;
        }
        output.push(*byte);
        if *byte == 0 {
            zero_count = zero_count.saturating_add(1);
        } else {
            zero_count = 0;
        }
    }
    output
}

/// Remove emulation-prevention bytes from an RBSP NAL payload (not including
/// the NAL header). Handles consecutive escapes (e.g. long zero runs) the way
/// H.264/H.265 specify: a `0x03` following two output zero bytes is dropped and
/// the next byte is copied verbatim.
pub fn unescape_rbsp(payload: &[u8]) -> Result<Vec<u8>, CodecError> {
    let mut output = Vec::with_capacity(payload.len());
    let mut zeros = 0_u8;
    for &byte in payload {
        if zeros >= 2 && byte == 0x03 {
            // Emulation-prevention byte; the following byte is data.
            zeros = 0;
            continue;
        }
        output.push(byte);
        if byte == 0 {
            zeros = zeros.saturating_add(1);
        } else {
            zeros = 0;
        }
    }
    Ok(output)
}

pub fn annexb_from_nal(nal: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(4 + nal.len());
    output.extend_from_slice(&[0, 0, 0, 1]);
    output.extend_from_slice(nal);
    output
}

pub fn annexb_nal(header: &[u8], rbsp: &[u8]) -> Vec<u8> {
    let escaped = escape_rbsp(rbsp);
    let mut output = Vec::with_capacity(4 + header.len() + escaped.len());
    output.extend_from_slice(&[0, 0, 0, 1]);
    output.extend_from_slice(header);
    output.extend_from_slice(&escaped);
    output
}

pub fn split_annex_b(data: &[u8]) -> Result<Vec<&[u8]>, CodecError> {
    let mut starts = Vec::new();
    let mut index = 0;
    while index < data.len() {
        if data[index..].starts_with(&[0, 0, 1]) {
            starts.push((index, 3));
            index += 3;
        } else if data[index..].starts_with(&[0, 0, 0, 1]) {
            starts.push((index, 4));
            index += 4;
        } else {
            index += 1;
        }
    }
    if starts.is_empty() {
        return Err(CodecError::InvalidBitstream("missing Annex-B start code"));
    }
    let mut nals = Vec::with_capacity(starts.len());
    for (position, (start, prefix)) in starts.iter().copied().enumerate() {
        let begin = start + prefix;
        let end = starts
            .get(position + 1)
            .map(|(next, _)| *next)
            .unwrap_or(data.len());
        if begin < end {
            nals.push(&data[begin..end]);
        }
    }
    Ok(nals)
}

pub fn annexb_to_length_prefixed(data: &[u8], length_size: u8) -> Result<Vec<u8>, CodecError> {
    if !matches!(length_size, 1 | 2 | 4) {
        return Err(CodecError::Invalid("length size must be 1, 2 or 4"));
    }
    let nals = split_annex_b(data)?;
    let mut output = Vec::new();
    for nal in nals {
        let length = nal.len();
        let max = (1_usize << (length_size * 8)) - 1;
        if length > max {
            return Err(CodecError::InvalidBitstream("NAL exceeds length field"));
        }
        match length_size {
            1 => output.push(length as u8),
            2 => output.extend_from_slice(&(length as u16).to_be_bytes()),
            _ => output.extend_from_slice(&(length as u32).to_be_bytes()),
        }
        output.extend_from_slice(nal);
    }
    Ok(output)
}

pub fn length_prefixed_to_annex_b(data: &[u8], length_size: u8) -> Result<Vec<u8>, CodecError> {
    if !matches!(length_size, 1 | 2 | 4) {
        return Err(CodecError::Invalid("length size must be 1, 2 or 4"));
    }
    let mut offset = 0;
    let mut output = Vec::new();
    while offset < data.len() {
        if offset + length_size as usize > data.len() {
            return Err(CodecError::InvalidBitstream("truncated NAL length"));
        }
        let length = match length_size {
            1 => data[offset] as usize,
            2 => u16::from_be_bytes([data[offset], data[offset + 1]]) as usize,
            _ => u32::from_be_bytes([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            ]) as usize,
        };
        offset += length_size as usize;
        if offset + length > data.len() {
            return Err(CodecError::InvalidBitstream("truncated NAL payload"));
        }
        output.extend_from_slice(&annexb_from_nal(&data[offset..offset + length]));
        offset += length;
    }
    Ok(output)
}

pub fn write_leb128(mut value: u64, output: &mut Vec<u8>) {
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        output.push(byte);
        if value == 0 {
            break;
        }
    }
}

pub fn obu(obu_type: u8, payload: &[u8]) -> Result<Vec<u8>, CodecError> {
    if obu_type > 15 {
        return Err(CodecError::Invalid("OBU type exceeds 4 bits"));
    }
    let mut output = vec![(obu_type << 3) | 0x02];
    write_leb128(payload.len() as u64, &mut output);
    output.extend_from_slice(payload);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exp_golomb_round_trip() {
        for value in [0_u32, 1, 2, 3, 10, 255, 1024] {
            let mut writer = BitWriter::new();
            writer.write_ue(value);
            let bytes = writer.finish();
            let mut reader = BitReader::new(&bytes);
            assert_eq!(reader.read_ue().unwrap(), value);
        }
        for value in [0_i32, -1, 1, -2, 2, -100] {
            let mut writer = BitWriter::new();
            writer.write_se(value);
            let bytes = writer.finish();
            let mut reader = BitReader::new(&bytes);
            let code = reader.read_ue().unwrap();
            let decoded = if code.is_multiple_of(2) {
                -(code as i32 / 2)
            } else {
                (code as i32 + 1) / 2
            };
            assert_eq!(decoded, value);
        }
    }

    #[test]
    fn annexb_and_length_prefixed_round_trip() {
        let mut first = annexb_nal(&[0x67], &[0x64, 0x00, 0x00, 0x03, 0x01]);
        first.extend_from_slice(&annexb_nal(&[0x68], &[0xee, 0x01]));
        let nals = split_annex_b(&first).unwrap();
        assert_eq!(nals.len(), 2);
        let avcc = annexb_to_length_prefixed(&first, 4).unwrap();
        let round_trip = length_prefixed_to_annex_b(&avcc, 4).unwrap();
        assert_eq!(round_trip, first);
    }

    #[test]
    fn emulation_prevention_and_obu_are_deterministic() {
        assert_eq!(escape_rbsp(&[0, 0, 0, 3, 1]), [0, 0, 3, 0, 3, 1]);
        let encoded = obu(1, &[0xaa]).unwrap();
        assert_eq!(encoded, [0x0a, 0x01, 0xaa]);
        assert!(obu(16, &[]).is_err());
    }

    #[test]
    fn escape_and_unescape_round_trip_consecutive_escapes() {
        // Long zero runs produce chained `00 00 03` sequences; the previous
        // unescape implementation failed to strip the second escape.
        for length in 0..=16_usize {
            let rbsp: Vec<u8> = core::iter::repeat_n(0_u8, length).collect();
            let escaped = escape_rbsp(&rbsp);
            assert_eq!(unescape_rbsp(&escaped).unwrap(), rbsp, "length {length}");
        }
        let adversarial = [
            0x90, 0, 0, 0, 0, 0, 0x78, 0, 0, 3, 0, 0, 0, 0x01, 0, 0, 2, 0, 0, 1, 0x00,
        ];
        let escaped = escape_rbsp(&adversarial);
        assert_eq!(unescape_rbsp(&escaped).unwrap(), adversarial);
        // Trailing escape with no following byte must also be stripped.
        assert_eq!(unescape_rbsp(&[0, 0, 3]).unwrap(), [0, 0]);
        // A legitimate `00 00 03` in the RBSP survives as `00 00 03 03`.
        let with_three = [0, 0, 3, 0];
        let escaped = escape_rbsp(&with_three);
        assert_eq!(escaped, [0, 0, 3, 3, 0]);
        assert_eq!(unescape_rbsp(&escaped).unwrap(), with_three);
    }
}
