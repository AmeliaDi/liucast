use alloc::string::String;
use alloc::vec::Vec;

use crate::EncodingError;

// TODO(opt-hw): byte-at-a-time UTF-8 scanning; evaluate SIMD delimiter/escape
// scanning for large configuration and API payloads.
pub fn percent_encode(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            output.push(char::from(byte));
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            output.push('%');
            output.push(HEX[(byte >> 4) as usize] as char);
            output.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    output
}

// TODO(opt-hw): decode is scalar and reallocates through Vec growth; use a
// sized output buffer or SIMD hex decoding after profiling.
pub fn percent_decode(input: &str) -> Result<String, EncodingError> {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return Err(EncodingError::InvalidEscape);
            }
            let high = hex_value(bytes[index + 1])?;
            let low = hex_value(bytes[index + 2])?;
            output.push((high << 4) | low);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(output).map_err(|_| EncodingError::InvalidUtf8)
}

fn hex_value(byte: u8) -> Result<u8, EncodingError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(EncodingError::InvalidEscape),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_round_trip() {
        let encoded = percent_encode("a b/c?d=e&f");
        assert_eq!(encoded, "a%20b%2Fc%3Fd%3De%26f");
        assert_eq!(percent_decode(&encoded).unwrap(), "a b/c?d=e&f");
    }
}
