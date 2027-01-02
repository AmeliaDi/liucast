use alloc::string::String;
use alloc::vec::Vec;

use crate::EncodingError;

// TODO(opt-hw): scalar byte loop; evaluate SIMD/base64 lookup tables for OAuth
// and thumbnail payloads once profiling shows this is a hot path.
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let triple = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        output.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        output.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        output.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        output.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    output
}

// TODO(opt-hw): per-byte validation is portable but allocation-heavy; consider
// SIMD validation and preallocated decode buffers for large payloads.
pub fn base64_decode(input: &str) -> Result<Vec<u8>, EncodingError> {
    let bytes = input.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return Err(EncodingError::InvalidBase64);
    }
    let mut output = Vec::with_capacity(bytes.len() / 4 * 3);
    for (index, chunk) in bytes.chunks(4).enumerate() {
        let is_last = index + 1 == bytes.len() / 4;
        let mut values = [0_u8; 4];
        for (offset, byte) in chunk.iter().enumerate() {
            values[offset] = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' if is_last && offset >= 2 => 0,
                _ => return Err(EncodingError::InvalidBase64),
            };
        }
        if chunk[2] == b'=' {
            if chunk[3] != b'=' || values[1] & 0x0f != 0 {
                return Err(EncodingError::InvalidBase64);
            }
        } else if chunk[3] == b'=' && values[2] & 0x03 != 0 {
            return Err(EncodingError::InvalidBase64);
        }
        let triple = (u32::from(values[0]) << 18)
            | (u32::from(values[1]) << 12)
            | (u32::from(values[2]) << 6)
            | u32::from(values[3]);
        output.push((triple >> 16) as u8);
        if chunk[2] != b'=' {
            output.push((triple >> 8) as u8);
        }
        if chunk[3] != b'=' {
            output.push(triple as u8);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_decode("Zm9vYmFy").unwrap(), b"foobar");
        assert!(base64_decode("Zg=").is_err());
    }

    #[test]
    fn base64_decode_rejects_nonzero_padding_bits() {
        assert!(
            base64_decode("Zh==").is_err(),
            "non-canonical base64 pad bits must be rejected"
        );
    }
}
