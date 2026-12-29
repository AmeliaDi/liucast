use crate::{NetError, Transport};

use super::aes_gcm::Aes128Gcm;
use super::crypto::{derive_secret, hkdf_expand_label};

pub(crate) const MAX_PLAINTEXT_RECORD: usize = 16 * 1024;
const MAX_CIPHERTEXT_RECORD: usize = MAX_PLAINTEXT_RECORD + 256;

pub(crate) struct WireRecord {
    pub(crate) content_type: u8,
    pub(crate) payload: Vec<u8>,
}

pub(crate) struct TrafficState {
    secret: [u8; 32],
    cipher: Aes128Gcm,
    iv: [u8; 12],
    sequence: u64,
}

impl TrafficState {
    pub(crate) fn new(secret: [u8; 32]) -> Result<Self, NetError> {
        let key_bytes = hkdf_expand_label(&secret, "key", b"", 16).map_err(NetError::Tls)?;
        let iv_bytes = hkdf_expand_label(&secret, "iv", b"", 12).map_err(NetError::Tls)?;
        let key: [u8; 16] = key_bytes
            .try_into()
            .map_err(|_| NetError::Tls("invalid derived AES key length".into()))?;
        let iv = iv_bytes
            .try_into()
            .map_err(|_| NetError::Tls("invalid derived nonce length".into()))?;
        Ok(Self {
            secret,
            cipher: Aes128Gcm::new(&key),
            iv,
            sequence: 0,
        })
    }

    pub(crate) fn update(&mut self) -> Result<(), NetError> {
        let secret = derive_secret(&self.secret, "traffic upd", b"").map_err(NetError::Tls)?;
        *self = Self::new(secret)?;
        Ok(())
    }

    fn nonce(&self) -> [u8; 12] {
        let mut nonce = self.iv;
        let sequence = self.sequence.to_be_bytes();
        for index in 0..8 {
            nonce[4 + index] ^= sequence[index];
        }
        nonce
    }

    fn advance(&mut self) -> Result<(), NetError> {
        self.sequence = self.sequence.checked_add(1).ok_or_else(|| {
            NetError::Tls("TLS record sequence exhausted; KeyUpdate required".into())
        })?;
        Ok(())
    }

    pub(crate) fn seal(
        &mut self,
        content_type: u8,
        plaintext: &[u8],
    ) -> Result<WireRecord, NetError> {
        if plaintext.len() > MAX_PLAINTEXT_RECORD {
            return Err(NetError::Tls("TLS plaintext record exceeds 16 KiB".into()));
        }
        let mut inner = Vec::with_capacity(plaintext.len() + 1);
        inner.extend_from_slice(plaintext);
        inner.push(content_type);
        let header = record_header(23, inner.len() + 16)?;
        let mut payload = self.cipher.seal(&self.nonce(), &header, &inner);
        self.advance()?;
        let mut full = Vec::with_capacity(header.len() + payload.len());
        full.extend_from_slice(&header);
        full.append(&mut payload);
        Ok(WireRecord {
            content_type: 0,
            payload: full,
        })
    }

    pub(crate) fn open(&mut self, record: &WireRecord) -> Result<(u8, Vec<u8>), NetError> {
        if record.content_type != 23 || record.payload.len() < 17 {
            return Err(NetError::Tls("expected an encrypted TLS record".into()));
        }
        let header = record_header(23, record.payload.len())?;
        let plaintext = self
            .cipher
            .open(&self.nonce(), &header, &record.payload)
            .ok_or_else(|| NetError::Tls("TLS AEAD authentication failed".into()))?;
        self.advance()?;
        let content_end = plaintext
            .iter()
            .rposition(|byte| *byte != 0)
            .ok_or_else(|| NetError::Tls("empty TLSInnerPlaintext".into()))?;
        let content_type = plaintext[content_end];
        if content_type == 0 {
            return Err(NetError::Tls("invalid TLSInnerPlaintext type".into()));
        }
        let content = plaintext[..content_end].to_vec();
        if content.len() > MAX_PLAINTEXT_RECORD {
            return Err(NetError::Tls("TLS plaintext record exceeds 16 KiB".into()));
        }
        Ok((content_type, content))
    }
}

pub(crate) fn record_header(content_type: u8, length: usize) -> Result<[u8; 5], NetError> {
    if length > u16::MAX as usize {
        return Err(NetError::Tls("TLS record is too large".into()));
    }
    let mut header = [0_u8; 5];
    header[0] = content_type;
    header[1..3].copy_from_slice(&0x0303_u16.to_be_bytes());
    header[3..5].copy_from_slice(&(length as u16).to_be_bytes());
    Ok(header)
}

pub(crate) const WIRE_HEADER_LEN: usize = 5;

pub(crate) fn parse_wire_record(buffer: &[u8]) -> Result<Option<(WireRecord, usize)>, NetError> {
    if buffer.len() < WIRE_HEADER_LEN {
        return Ok(None);
    }
    let header = &buffer[..WIRE_HEADER_LEN];
    if header[1..3] != 0x0303_u16.to_be_bytes() {
        return Err(NetError::Tls(
            "TLS record legacy version is not 0x0303".into(),
        ));
    }
    let length = usize::from(u16::from_be_bytes([header[3], header[4]]));
    if length > MAX_CIPHERTEXT_RECORD {
        return Err(NetError::Tls(
            "TLS record exceeds the ciphertext limit".into(),
        ));
    }
    let total = WIRE_HEADER_LEN + length;
    if buffer.len() < total {
        return Ok(None);
    }
    Ok(Some((
        WireRecord {
            content_type: header[0],
            payload: buffer[WIRE_HEADER_LEN..total].to_vec(),
        },
        total,
    )))
}

pub(crate) fn read_wire_record(transport: &mut dyn Transport) -> Result<WireRecord, NetError> {
    let mut header = [0_u8; WIRE_HEADER_LEN];
    read_exact(transport, &mut header)?;
    if header[1..3] != 0x0303_u16.to_be_bytes() {
        return Err(NetError::Tls(
            "TLS record legacy version is not 0x0303".into(),
        ));
    }
    let length = usize::from(u16::from_be_bytes([header[3], header[4]]));
    if length > MAX_CIPHERTEXT_RECORD {
        return Err(NetError::Tls(
            "TLS record exceeds the ciphertext limit".into(),
        ));
    }
    let mut payload = vec![0_u8; length];
    read_exact(transport, &mut payload)?;
    Ok(WireRecord {
        content_type: header[0],
        payload,
    })
}

pub(crate) fn write_wire_record(
    transport: &mut dyn Transport,
    content_type: u8,
    legacy_version: u16,
    payload: &[u8],
) -> Result<(), NetError> {
    if payload.len() > MAX_CIPHERTEXT_RECORD {
        return Err(NetError::Tls(
            "outgoing TLS record exceeds its limit".into(),
        ));
    }
    let mut header = record_header(content_type, payload.len())?;
    header[1..3].copy_from_slice(&legacy_version.to_be_bytes());
    transport.write_all(&header)?;
    transport.write_all(payload)?;
    Ok(())
}

pub(crate) fn send_encrypted(
    transport: &mut dyn Transport,
    cipher: &mut TrafficState,
    content_type: u8,
    plaintext: &[u8],
) -> Result<(), NetError> {
    let sealed = cipher.seal(content_type, plaintext)?;
    // TrafficState::seal returns a complete record in payload. Keeping this
    // conversion internal avoids accidentally treating encrypted bytes as text.
    transport.write_all(&sealed.payload)
}

fn read_exact(transport: &mut dyn Transport, mut output: &mut [u8]) -> Result<(), NetError> {
    while !output.is_empty() {
        let read = transport.read(output)?;
        if read == 0 {
            return Err(NetError::Tls("unexpected EOF inside a TLS record".into()));
        }
        output = &mut output[read..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_records_roundtrip_and_reject_tampering() {
        let mut sender = TrafficState::new([7; 32]).unwrap();
        let sealed = sender.seal(23, b"authenticated").unwrap();
        let wire = WireRecord {
            content_type: 23,
            payload: sealed.payload[5..].to_vec(),
        };
        let mut receiver = TrafficState::new([7; 32]).unwrap();
        assert_eq!(
            receiver.open(&wire).unwrap(),
            (23, b"authenticated".to_vec())
        );

        let mut tampered = WireRecord {
            content_type: 23,
            payload: wire.payload,
        };
        let last = tampered.payload.len() - 1;
        tampered.payload[last] ^= 1;
        let mut receiver = TrafficState::new([7; 32]).unwrap();
        assert!(receiver.open(&tampered).is_err());
    }

    #[test]
    fn record_header_and_size_limits_are_enforced() {
        assert_eq!(record_header(22, 5).unwrap(), [22, 3, 3, 0, 5]);
        assert!(record_header(23, 65_536).is_err());
        let mut state = TrafficState::new([0; 32]).unwrap();
        assert!(state.seal(23, &vec![0; MAX_PLAINTEXT_RECORD + 1]).is_err());
    }

    #[test]
    fn incremental_record_parser_waits_for_complete_records() {
        let mut sender = TrafficState::new([7; 32]).unwrap();
        let sealed = sender.seal(23, b"hola").unwrap();
        let full = sealed.payload;
        for split in 0..full.len() {
            assert!(parse_wire_record(&full[..split]).unwrap().is_none());
        }
        let (record, consumed) = parse_wire_record(&full).unwrap().unwrap();
        assert_eq!(consumed, full.len());
        assert_eq!(record.content_type, 23);
        assert!(parse_wire_record(&[0, 3, 4, 0, 0]).is_err());
    }
}
