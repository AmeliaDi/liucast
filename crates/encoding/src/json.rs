use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use crate::EncodingError;

const MAX_DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        match self {
            Self::Object(entries) => entries
                .iter()
                .find_map(|(name, value)| (name == key).then_some(value)),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }
}

pub fn parse_json(input: &str) -> Result<JsonValue, EncodingError> {
    let mut parser = Parser {
        bytes: input.as_bytes(),
        position: 0,
    };
    let value = parser.parse_value(0)?;
    parser.skip_whitespace();
    if parser.position != parser.bytes.len() {
        return Err(EncodingError::InvalidJson("trailing characters"));
    }
    Ok(value)
}

pub fn to_json(value: &JsonValue) -> Result<String, EncodingError> {
    let mut output = String::new();
    write_value(&mut output, value)?;
    Ok(output)
}

fn write_value(output: &mut String, value: &JsonValue) -> Result<(), EncodingError> {
    match value {
        JsonValue::Null => output.push_str("null"),
        JsonValue::Bool(true) => output.push_str("true"),
        JsonValue::Bool(false) => output.push_str("false"),
        JsonValue::Number(number) => {
            if !number.is_finite() {
                return Err(EncodingError::InvalidNumber);
            }
            let _ = write!(output, "{number}");
        }
        JsonValue::String(value) => write_string(output, value),
        JsonValue::Array(values) => {
            output.push('[');
            for (index, value) in values.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                write_value(output, value)?;
            }
            output.push(']');
        }
        JsonValue::Object(entries) => {
            output.push('{');
            for (index, (key, value)) in entries.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                write_string(output, key);
                output.push(':');
                write_value(output, value)?;
            }
            output.push('}');
        }
    }
    Ok(())
}

fn write_string(output: &mut String, value: &str) {
    output.push('"');
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\u{08}' => output.push_str("\\b"),
            '\u{0c}' => output.push_str("\\f"),
            character if character < '\u{20}' => {
                let _ = write!(output, "\\u{:04x}", character as u32);
            }
            character => output.push(character),
        }
    }
    output.push('"');
}

struct Parser<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Parser<'a> {
    // TODO(opt-hw): `skip_whitespace` and token dispatch are scalar; evaluate SIMD
    // whitespace/structural-character scanning for large API payloads.
    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, EncodingError> {
        if depth > MAX_DEPTH {
            return Err(EncodingError::DepthLimit);
        }
        self.skip_whitespace();
        match self.peek() {
            Some(b'n') => {
                self.expect_keyword(b"null")?;
                Ok(JsonValue::Null)
            }
            Some(b't') => {
                self.expect_keyword(b"true")?;
                Ok(JsonValue::Bool(true))
            }
            Some(b'f') => {
                self.expect_keyword(b"false")?;
                Ok(JsonValue::Bool(false))
            }
            Some(b'"') => self.parse_string().map(JsonValue::String),
            Some(b'[') => self.parse_array(depth + 1),
            Some(b'{') => self.parse_object(depth + 1),
            Some(b'-' | b'0'..=b'9') => self.parse_number().map(JsonValue::Number),
            _ => Err(EncodingError::InvalidJson("unexpected token")),
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, EncodingError> {
        self.position += 1;
        let mut values = Vec::new();
        self.skip_whitespace();
        if self.consume_if(b']') {
            return Ok(JsonValue::Array(values));
        }
        loop {
            values.push(self.parse_value(depth)?);
            self.skip_whitespace();
            if self.consume_if(b']') {
                break;
            }
            if !self.consume_if(b',') {
                return Err(EncodingError::InvalidJson("expected ',' or ']'"));
            }
        }
        Ok(JsonValue::Array(values))
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, EncodingError> {
        self.position += 1;
        let mut entries = Vec::new();
        self.skip_whitespace();
        if self.consume_if(b'}') {
            return Ok(JsonValue::Object(entries));
        }
        loop {
            self.skip_whitespace();
            if self.peek() != Some(b'"') {
                return Err(EncodingError::InvalidJson("expected object key"));
            }
            let key = self.parse_string()?;
            self.skip_whitespace();
            if !self.consume_if(b':') {
                return Err(EncodingError::InvalidJson("expected ':'"));
            }
            let value = self.parse_value(depth)?;
            entries.push((key, value));
            self.skip_whitespace();
            if self.consume_if(b'}') {
                break;
            }
            if !self.consume_if(b',') {
                return Err(EncodingError::InvalidJson("expected ',' or '}'"));
            }
        }
        Ok(JsonValue::Object(entries))
    }

    fn parse_string(&mut self) -> Result<String, EncodingError> {
        self.position += 1;
        let mut bytes = Vec::new();
        loop {
            let byte = self
                .peek()
                .ok_or(EncodingError::InvalidJson("unterminated string"))?;
            self.position += 1;
            match byte {
                b'"' => break,
                b'\\' => self.parse_escape(&mut bytes)?,
                0x00..=0x1f => return Err(EncodingError::InvalidJson("control in string")),
                _ => bytes.push(byte),
            }
        }
        String::from_utf8(bytes).map_err(|_| EncodingError::InvalidUtf8)
    }

    fn parse_escape(&mut self, output: &mut Vec<u8>) -> Result<(), EncodingError> {
        let escape = self.peek().ok_or(EncodingError::InvalidEscape)?;
        self.position += 1;
        match escape {
            b'"' => output.push(b'"'),
            b'\\' => output.push(b'\\'),
            b'/' => output.push(b'/'),
            b'b' => output.push(0x08),
            b'f' => output.push(0x0c),
            b'n' => output.push(b'\n'),
            b'r' => output.push(b'\r'),
            b't' => output.push(b'\t'),
            b'u' => {
                let high = self.parse_hex_quad()?;
                let code = if (0xd800..=0xdbff).contains(&high) {
                    if !self.consume_if(b'\\') || !self.consume_if(b'u') {
                        return Err(EncodingError::InvalidEscape);
                    }
                    let low = self.parse_hex_quad()?;
                    if !(0xdc00..=0xdfff).contains(&low) {
                        return Err(EncodingError::InvalidEscape);
                    }
                    0x1_0000 + (((high - 0xd800) as u32) << 10) + (low - 0xdc00) as u32
                } else if (0xdc00..=0xdfff).contains(&high) {
                    return Err(EncodingError::InvalidEscape);
                } else {
                    high as u32
                };
                let character = char::from_u32(code).ok_or(EncodingError::InvalidEscape)?;
                let mut buffer = [0_u8; 4];
                output.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
            }
            _ => return Err(EncodingError::InvalidEscape),
        }
        Ok(())
    }

    fn parse_hex_quad(&mut self) -> Result<u16, EncodingError> {
        let mut value = 0_u16;
        for _ in 0..4 {
            let byte = self.peek().ok_or(EncodingError::InvalidEscape)?;
            self.position += 1;
            let digit = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => return Err(EncodingError::InvalidEscape),
            };
            value = (value << 4) | u16::from(digit);
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<f64, EncodingError> {
        let start = self.position;
        if self.consume_if(b'-') && self.position >= self.bytes.len() {
            return Err(EncodingError::InvalidNumber);
        }
        match self.peek() {
            Some(b'0') => {
                self.position += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(EncodingError::InvalidNumber);
                }
            }
            Some(b'1'..=b'9') => {
                self.position += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.position += 1;
                }
            }
            _ => return Err(EncodingError::InvalidNumber),
        }
        if self.consume_if(b'.') {
            let fraction_start = self.position;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.position += 1;
            }
            if self.position == fraction_start {
                return Err(EncodingError::InvalidNumber);
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.position += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.position += 1;
            }
            let exponent_start = self.position;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.position += 1;
            }
            if self.position == exponent_start {
                return Err(EncodingError::InvalidNumber);
            }
        }
        let token = core::str::from_utf8(&self.bytes[start..self.position])
            .map_err(|_| EncodingError::InvalidNumber)?;
        let number = token
            .parse::<f64>()
            .map_err(|_| EncodingError::InvalidNumber)?;
        if !number.is_finite() {
            return Err(EncodingError::InvalidNumber);
        }
        Ok(number)
    }

    fn expect_keyword(&mut self, keyword: &[u8]) -> Result<(), EncodingError> {
        if self.bytes.get(self.position..self.position + keyword.len()) == Some(keyword) {
            self.position += keyword.len();
            Ok(())
        } else {
            Err(EncodingError::InvalidJson("invalid keyword"))
        }
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.position += 1;
        }
    }

    fn consume_if(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.position += 1;
            true
        } else {
            false
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn parse_and_serialize_nested_json() {
        let value = parse_json(
            r#"{"name":"LiuCast","ok":true,"n":-12.5e2,"items":[1,null,"x"],"unicode":"\u00e1\ud83d\ude00"}"#,
        )
        .unwrap();
        let object = match &value {
            JsonValue::Object(entries) => entries,
            _ => panic!("expected object"),
        };
        assert_eq!(object[0].0, "name");
        assert_eq!(value.get("ok").and_then(JsonValue::as_bool), Some(true));
        assert_eq!(
            value.get("unicode").and_then(JsonValue::as_str),
            Some("á😀")
        );
        let encoded = to_json(&value).unwrap();
        assert_eq!(parse_json(&encoded).unwrap(), value);
    }

    #[test]
    fn rejects_invalid_json() {
        assert!(parse_json("{\"a\":01}").is_err());
        assert!(parse_json("{\"a\":\"\\uD800\"}").is_err());
        assert!(parse_json("[1,]").is_err());
        assert!(parse_json("true false").is_err());
    }

    #[test]
    fn parse_json_rejects_non_finite_overflow() {
        let parsed = parse_json("1e999");
        assert!(
            parsed.is_err(),
            "JSON numbers that overflow f64 must be rejected, got {parsed:?}"
        );
    }

    #[test]
    fn arrays_and_objects_round_trip() {
        let value = JsonValue::Object(vec![(
            "items".into(),
            JsonValue::Array(vec![JsonValue::Null, JsonValue::Bool(false)]),
        )]);
        assert_eq!(parse_json(&to_json(&value).unwrap()).unwrap(), value);
    }
}
