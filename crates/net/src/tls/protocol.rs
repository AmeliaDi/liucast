pub(crate) const MAX_HANDSHAKE_MESSAGE: usize = 256 * 1024;
pub(crate) type HandshakeMessage = (u8, Vec<u8>, Vec<u8>);

pub(crate) struct Cursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.position == self.data.len()
    }

    pub(crate) fn take(&mut self, length: usize) -> Result<&'a [u8], String> {
        let end = self
            .position
            .checked_add(length)
            .filter(|end| *end <= self.data.len())
            .ok_or_else(|| "truncated TLS message".to_string())?;
        let result = &self.data[self.position..end];
        self.position = end;
        Ok(result)
    }

    pub(crate) fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    pub(crate) fn u16(&mut self) -> Result<u16, String> {
        let bytes: [u8; 2] = self
            .take(2)?
            .try_into()
            .map_err(|_| "truncated TLS u16".to_string())?;
        Ok(u16::from_be_bytes(bytes))
    }

    pub(crate) fn u24(&mut self) -> Result<usize, String> {
        let bytes = self.take(3)?;
        Ok((usize::from(bytes[0]) << 16) | (usize::from(bytes[1]) << 8) | usize::from(bytes[2]))
    }

    pub(crate) fn vector(&mut self, length_bytes: usize) -> Result<&'a [u8], String> {
        let length = match length_bytes {
            1 => usize::from(self.u8()?),
            2 => usize::from(self.u16()?),
            3 => self.u24()?,
            _ => return Err("internal TLS vector length error".into()),
        };
        self.take(length)
    }

    pub(crate) fn finish(self) -> Result<(), String> {
        if self.is_empty() {
            Ok(())
        } else {
            Err("trailing TLS message data".into())
        }
    }
}

pub(crate) fn handshake_bytes(message_type: u8, body: &[u8]) -> Result<Vec<u8>, String> {
    if body.len() > 0x00ff_ffff || body.len() > MAX_HANDSHAKE_MESSAGE {
        return Err("TLS handshake message exceeds its size limit".into());
    }
    let mut output = Vec::with_capacity(body.len() + 4);
    output.push(message_type);
    output.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    output.extend_from_slice(body);
    Ok(output)
}

#[derive(Default)]
pub(crate) struct HandshakeBuffer {
    bytes: Vec<u8>,
}

impl HandshakeBuffer {
    pub(crate) fn feed(&mut self, data: &[u8]) -> Result<(), String> {
        if self.bytes.len().saturating_add(data.len()) > MAX_HANDSHAKE_MESSAGE + 4 {
            return Err("buffered TLS handshake data exceeds 256 KiB".into());
        }
        self.bytes.extend_from_slice(data);
        Ok(())
    }

    pub(crate) fn next(&mut self) -> Result<Option<HandshakeMessage>, String> {
        if self.bytes.len() < 4 {
            return Ok(None);
        }
        let body_length = (usize::from(self.bytes[1]) << 16)
            | (usize::from(self.bytes[2]) << 8)
            | usize::from(self.bytes[3]);
        if body_length > MAX_HANDSHAKE_MESSAGE {
            return Err("TLS handshake message exceeds 256 KiB".into());
        }
        if self.bytes.len() < body_length + 4 {
            return Ok(None);
        }
        let message_type = self.bytes[0];
        let body = self.bytes[4..body_length + 4].to_vec();
        let raw = self.bytes[..body_length + 4].to_vec();
        self.bytes.drain(..body_length + 4);
        Ok(Some((message_type, body, raw)))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragmented_handshake_messages_are_bounded() {
        let message = handshake_bytes(20, &[7; 32]).unwrap();
        let mut buffer = HandshakeBuffer::default();
        buffer.feed(&message[..3]).unwrap();
        assert!(buffer.next().unwrap().is_none());
        buffer.feed(&message[3..]).unwrap();
        let (kind, body, raw) = buffer.next().unwrap().unwrap();
        assert_eq!(kind, 20);
        assert_eq!(body, vec![7; 32]);
        assert_eq!(raw, message);
        assert!(buffer.is_empty());
        assert!(handshake_bytes(11, &vec![0; MAX_HANDSHAKE_MESSAGE + 1]).is_err());
    }

    #[test]
    fn cursor_rejects_truncation_and_trailing_data() {
        let mut cursor = Cursor::new(&[0, 2, 1, 2, 0]);
        assert_eq!(cursor.vector(2).unwrap(), &[1, 2]);
        assert!(cursor.finish().is_err());
        assert!(Cursor::new(&[0]).u16().is_err());
    }
}
