use liucast_encoding::{ByteReader, ByteWriter, EncodingError};

use crate::RtmpError;

#[derive(Clone, Debug, PartialEq)]
pub enum AmfValue {
    Number(f64),
    Boolean(bool),
    String(String),
    Object(Vec<(String, AmfValue)>),
    Null,
    Undefined,
}

impl AmfValue {
    pub fn get(&self, key: &str) -> Option<&AmfValue> {
        match self {
            Self::Object(entries) => entries
                .iter()
                .find_map(|(name, value)| (name == key).then_some(value)),
            _ => None,
        }
    }
}

pub fn encode_amf(values: &[AmfValue], output: &mut ByteWriter) -> Result<(), RtmpError> {
    for value in values {
        encode_value(value, output)?;
    }
    Ok(())
}

pub fn decode_amf(input: &[u8]) -> Result<Vec<AmfValue>, RtmpError> {
    let mut reader = ByteReader::new(input);
    let mut values = Vec::new();
    while reader.remaining() > 0 {
        values.push(decode_value(&mut reader)?);
    }
    Ok(values)
}

// TODO(opt-hw): AMF0 dispatch is branchy and byte-oriented; flatten string/object
// writes into reusable buffers and profile before considering vectorization.
fn encode_value(value: &AmfValue, output: &mut ByteWriter) -> Result<(), RtmpError> {
    match value {
        AmfValue::Number(number) => {
            output.push_u8(0x00);
            output.push_u64_be(number.to_bits());
        }
        AmfValue::Boolean(value) => {
            output.push_u8(0x01);
            output.push_u8(u8::from(*value));
        }
        AmfValue::String(value) => encode_string(value, output)?,
        AmfValue::Object(entries) => {
            output.push_u8(0x03);
            for (key, value) in entries {
                encode_key(key, output)?;
                encode_value(value, output)?;
            }
            output.push_u16_be(0);
            output.push_u8(0x09);
        }
        AmfValue::Null => output.push_u8(0x05),
        AmfValue::Undefined => output.push_u8(0x06),
    }
    Ok(())
}

fn encode_string(value: &str, output: &mut ByteWriter) -> Result<(), RtmpError> {
    if value.len() > u16::MAX as usize {
        return Err(RtmpError::Encode("AMF string too long"));
    }
    output.push_u8(0x02);
    output.push_u16_be(value.len() as u16);
    output.push_bytes(value.as_bytes());
    Ok(())
}

fn encode_key(value: &str, output: &mut ByteWriter) -> Result<(), RtmpError> {
    if value.len() > u16::MAX as usize {
        return Err(RtmpError::Encode("AMF key too long"));
    }
    output.push_u16_be(value.len() as u16);
    output.push_bytes(value.as_bytes());
    Ok(())
}

// TODO(opt-hw): AMF0 parsing uses per-value allocation; use borrowed strings
// and reusable collections if profiling shows command parsing is hot.
fn decode_value(reader: &mut ByteReader<'_>) -> Result<AmfValue, RtmpError> {
    let marker = reader.read_u8()?;
    match marker {
        0x00 => Ok(AmfValue::Number(f64::from_bits(reader.read_u64_be()?))),
        0x01 => Ok(AmfValue::Boolean(reader.read_u8()? != 0)),
        0x02 => {
            let len = reader.read_u16_be()? as usize;
            let bytes = reader.read_bytes(len)?;
            let value = core::str::from_utf8(bytes).map_err(|_| RtmpError::Amf("invalid UTF-8"))?;
            Ok(AmfValue::String(value.to_string()))
        }
        0x03 => {
            let mut entries = Vec::new();
            loop {
                let len = reader.read_u16_be()?;
                if len == 0 {
                    let end = reader.read_u8()?;
                    if end != 0x09 {
                        return Err(RtmpError::Amf("bad object terminator"));
                    }
                    break;
                }
                let key = reader.read_bytes(len as usize)?;
                let key = core::str::from_utf8(key)
                    .map_err(|_| RtmpError::Amf("invalid key"))?
                    .to_string();
                entries.push((key, decode_value(reader)?));
            }
            Ok(AmfValue::Object(entries))
        }
        0x05 => Ok(AmfValue::Null),
        0x06 => Ok(AmfValue::Undefined),
        _ => Err(RtmpError::Amf("unsupported AMF0 marker")),
    }
}

impl From<EncodingError> for RtmpError {
    fn from(error: EncodingError) -> Self {
        match error {
            EncodingError::UnexpectedEnd => Self::Amf("unexpected end"),
            _ => Self::Amf("invalid AMF payload"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amf_round_trip() {
        let values = vec![
            AmfValue::String("connect".into()),
            AmfValue::Number(1.0),
            AmfValue::Object(vec![
                ("app".into(), AmfValue::String("live".into())),
                ("flashVer".into(), AmfValue::String("FMLE/3.0".into())),
                ("answer".into(), AmfValue::Number(42.0)),
            ]),
        ];
        let mut writer = ByteWriter::new();
        encode_amf(&values, &mut writer).unwrap();
        let decoded = decode_amf(writer.as_slice()).unwrap();
        assert_eq!(decoded, values);
        assert_eq!(decoded[2].get("answer"), Some(&AmfValue::Number(42.0)));
    }
}
