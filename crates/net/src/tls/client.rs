use std::collections::VecDeque;
use std::time::Duration;

use crate::{NetError, TcpTransport, TlsConnector, Transport};

use super::crypto::{derive_secret, hkdf_expand_label, hkdf_extract, hmac, sha256};
use super::protocol::{handshake_bytes, Cursor, HandshakeBuffer, MAX_HANDSHAKE_MESSAGE};
use super::random::fill_random;
use super::record::{
    parse_wire_record, read_wire_record, send_encrypted, write_wire_record, TrafficState,
    WIRE_HEADER_LEN,
};
use super::trust::load_system_roots;
use super::x25519::x25519;
use super::x509::validate_server_certificate;

const TLS_AES_128_GCM_SHA256: u16 = 0x1301;
const HANDSHAKE_ENCRYPTED_EXTENSIONS: u8 = 8;
const HANDSHAKE_CERTIFICATE: u8 = 11;
const HANDSHAKE_CERTIFICATE_VERIFY: u8 = 15;
const HANDSHAKE_FINISHED: u8 = 20;
const HANDSHAKE_NEW_SESSION_TICKET: u8 = 4;
const HANDSHAKE_KEY_UPDATE: u8 = 24;

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemTls;

impl SystemTls {
    pub const fn new() -> Self {
        Self
    }

    pub fn connect(
        &self,
        host: &str,
        port: u16,
        timeout: Duration,
    ) -> Result<TlsTransport, NetError> {
        liucast_log::info!(
            "net::tls",
            "connect host={host} port={port} timeout_ms={}",
            timeout.as_millis()
        );
        let result = self.connect_inner(host, port, timeout);
        match &result {
            Ok(_) => liucast_log::info!("net::tls", "handshake ok host={host} port={port}"),
            Err(error) => liucast_log::warn!(
                "net::tls",
                "connect failed host={host} port={port}: {error}"
            ),
        }
        result
    }

    fn connect_inner(
        &self,
        host: &str,
        port: u16,
        timeout: Duration,
    ) -> Result<TlsTransport, NetError> {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        let roots = load_system_roots().map_err(NetError::Tls)?;
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let roots = load_system_roots().map_err(|_| {
            NetError::Unsupported("system TLS roots are implemented only for Linux and Windows")
        })?;
        liucast_log::debug!(
            "net::tls",
            "loaded {} system root certificate(s) for host={host}",
            roots.len()
        );
        let transport = TcpTransport::connect(host, port, timeout)?;
        liucast_log::debug!(
            "net::tls",
            "TCP connected host={host} port={port}, starting TLS 1.3 handshake"
        );
        TlsTransport::handshake(Box::new(transport), host, &roots)
    }
}

impl TlsConnector for SystemTls {
    fn connect_tls(
        &self,
        host: &str,
        port: u16,
        timeout: Duration,
    ) -> Result<Box<dyn Transport + Send>, NetError> {
        Ok(Box::new(self.connect(host, port, timeout)?))
    }
}

pub struct TlsTransport {
    transport: Box<dyn Transport + Send>,
    read_traffic: TrafficState,
    write_traffic: TrafficState,
    application_data: VecDeque<u8>,
    /// Wire bytes received from the underlying transport that do not yet form
    /// a complete TLS record. Keeping them lets callers poll with read
    /// timeouts without losing partial records between calls.
    pending: Vec<u8>,
    post_handshake: HandshakeBuffer,
    peer_closed: bool,
    sent_close_notify: bool,
}

#[cfg(test)]
#[path = "../../tests/support/tls_loopback.rs"]
mod loopback_tests;

impl TlsTransport {
    pub(super) fn handshake(
        transport: Box<dyn Transport + Send>,
        host: &str,
        roots: &[Vec<u8>],
    ) -> Result<Self, NetError> {
        let mut random = [0_u8; 32];
        let mut session_id = [0_u8; 32];
        let mut private_key = [0_u8; 32];
        fill_random(&mut random)?;
        fill_random(&mut session_id)?;
        fill_random(&mut private_key)?;
        let base_point = {
            let mut point = [0_u8; 32];
            point[0] = 9;
            point
        };
        let public_key = x25519(&private_key, &base_point)
            .ok_or_else(|| NetError::Tls("failed to generate X25519 public key".into()))?;
        let client_hello = build_client_hello(host, &random, &session_id, &public_key)?;
        let mut transport = transport;
        write_wire_record(&mut *transport, 22, 0x0301, &client_hello)?;
        transport.flush()?;

        let mut server_messages = HandshakeBuffer::default();
        let (message_type, server_hello, server_hello_raw) =
            next_server_handshake(&mut *transport, &mut server_messages, None)?;
        if message_type != 2 {
            return Err(NetError::Tls("expected TLS ServerHello".into()));
        }
        let server_public = parse_server_hello(&server_hello, &session_id)?;
        let shared = x25519(&private_key, &server_public)
            .ok_or_else(|| NetError::Tls("X25519 produced an invalid all-zero secret".into()))?;

        let mut transcript = Vec::with_capacity(MAX_HANDSHAKE_MESSAGE + 1024);
        transcript.extend_from_slice(&client_hello);
        transcript.extend_from_slice(&server_hello_raw);
        let zeros = [0_u8; 32];
        let early_secret = hkdf_extract(&zeros, &zeros);
        let empty_derived = derive_secret(&early_secret, "derived", b"").map_err(NetError::Tls)?;
        let handshake_secret = hkdf_extract(&empty_derived, &shared);
        let client_handshake_secret =
            derive_secret(&handshake_secret, "c hs traffic", &transcript).map_err(NetError::Tls)?;
        let server_handshake_secret =
            derive_secret(&handshake_secret, "s hs traffic", &transcript).map_err(NetError::Tls)?;
        let mut client_handshake = TrafficState::new(client_handshake_secret)?;
        let mut server_handshake = TrafficState::new(server_handshake_secret)?;

        let (kind, encrypted_extensions, raw) = next_server_handshake(
            &mut *transport,
            &mut server_messages,
            Some(&mut server_handshake),
        )?;
        if kind != HANDSHAKE_ENCRYPTED_EXTENSIONS {
            return Err(NetError::Tls("expected TLS EncryptedExtensions".into()));
        }
        parse_encrypted_extensions(&encrypted_extensions)?;
        transcript.extend_from_slice(&raw);

        let (kind, certificate_body, raw) = next_server_handshake(
            &mut *transport,
            &mut server_messages,
            Some(&mut server_handshake),
        )?;
        if kind != HANDSHAKE_CERTIFICATE {
            return Err(NetError::Tls("expected a TLS server Certificate".into()));
        }
        let certificates = parse_certificate_list(&certificate_body)?;
        let certificate_refs = certificates.iter().map(Vec::as_slice).collect::<Vec<_>>();
        let public_key = validate_server_certificate(&certificate_refs, roots, host)
            .map_err(|error| NetError::Tls(format!("certificate validation failed: {error}")))?;
        transcript.extend_from_slice(&raw);

        let (kind, certificate_verify, raw) = next_server_handshake(
            &mut *transport,
            &mut server_messages,
            Some(&mut server_handshake),
        )?;
        if kind != HANDSHAKE_CERTIFICATE_VERIFY {
            return Err(NetError::Tls("expected TLS CertificateVerify".into()));
        }
        let mut verify_cursor = Cursor::new(&certificate_verify);
        let algorithm = verify_cursor.u16().map_err(NetError::Tls)?;
        let signature = verify_cursor.vector(2).map_err(NetError::Tls)?;
        verify_cursor.finish().map_err(NetError::Tls)?;
        let mut signed = vec![0x20; 64];
        signed.extend_from_slice(b"TLS 1.3, server CertificateVerify");
        signed.push(0);
        signed.extend_from_slice(&sha256(&transcript));
        if !public_key.verify_certificate_verify(algorithm, &signed, signature) {
            return Err(NetError::Tls(format!(
                "CertificateVerify signature verification failed or algorithm 0x{algorithm:04x} is unsupported"
            )));
        }
        transcript.extend_from_slice(&raw);

        let (kind, server_finished, raw) = next_server_handshake(
            &mut *transport,
            &mut server_messages,
            Some(&mut server_handshake),
        )?;
        if kind != HANDSHAKE_FINISHED || server_finished.len() != 32 {
            return Err(NetError::Tls("expected a valid-length TLS Finished".into()));
        }
        let finished_key = hkdf_expand_label(&server_handshake_secret, "finished", b"", 32)
            .map_err(NetError::Tls)?;
        let expected = hmac(&finished_key, &sha256(&transcript));
        if !super::crypto::constant_time_eq(&server_finished, &expected) {
            return Err(NetError::Tls(
                "server Finished transcript verification failed".into(),
            ));
        }
        transcript.extend_from_slice(&raw);
        if !server_messages.is_empty() {
            return Err(NetError::Tls(
                "unexpected data after server Finished".into(),
            ));
        }

        let derived = derive_secret(&handshake_secret, "derived", b"").map_err(NetError::Tls)?;
        let master_secret = hkdf_extract(&derived, &zeros);
        let client_application_secret =
            derive_secret(&master_secret, "c ap traffic", &transcript).map_err(NetError::Tls)?;
        let server_application_secret =
            derive_secret(&master_secret, "s ap traffic", &transcript).map_err(NetError::Tls)?;

        let client_finished_key = hkdf_expand_label(&client_handshake_secret, "finished", b"", 32)
            .map_err(NetError::Tls)?;
        let verify_data = hmac(&client_finished_key, &sha256(&transcript));
        let client_finished =
            handshake_bytes(HANDSHAKE_FINISHED, &verify_data).map_err(NetError::Tls)?;
        send_encrypted(&mut *transport, &mut client_handshake, 22, &client_finished)?;
        transport.flush()?;

        Ok(Self {
            transport,
            read_traffic: TrafficState::new(server_application_secret)?,
            write_traffic: TrafficState::new(client_application_secret)?,
            application_data: VecDeque::new(),
            pending: Vec::new(),
            post_handshake: HandshakeBuffer::default(),
            peer_closed: false,
            sent_close_notify: false,
        })
    }

    pub fn close_notify(&mut self) -> Result<(), NetError> {
        if !self.sent_close_notify {
            send_encrypted(&mut *self.transport, &mut self.write_traffic, 21, &[1, 0])?;
            self.transport.flush()?;
            self.sent_close_notify = true;
        }
        Ok(())
    }

    fn process_post_handshake(&mut self, data: &[u8]) -> Result<(), NetError> {
        self.post_handshake.feed(data).map_err(NetError::Tls)?;
        while let Some((kind, body, _)) = self.post_handshake.next().map_err(NetError::Tls)? {
            match kind {
                HANDSHAKE_KEY_UPDATE => {
                    if body.len() != 1 || body[0] > 1 {
                        return Err(NetError::Tls("invalid TLS KeyUpdate request".into()));
                    }
                    self.read_traffic.update()?;
                    if body[0] == 1 {
                        let response =
                            handshake_bytes(HANDSHAKE_KEY_UPDATE, &[0]).map_err(NetError::Tls)?;
                        send_encrypted(
                            &mut *self.transport,
                            &mut self.write_traffic,
                            22,
                            &response,
                        )?;
                        self.transport.flush()?;
                        self.write_traffic.update()?;
                    }
                }
                HANDSHAKE_NEW_SESSION_TICKET => {
                    // Tickets are bounded by the handshake parser and discarded.
                    // The client never offers PSK, resumption, or 0-RTT.
                }
                _ => return Err(NetError::Tls("unsupported post-handshake message".into())),
            }
        }
        Ok(())
    }
}

impl TlsTransport {
    /// Drains already-buffered wire bytes into application data without
    /// touching the socket. Returns `Ok(true)` when a full record was handled.
    fn drain_pending(&mut self) -> Result<bool, NetError> {
        let Some((record, consumed)) = parse_wire_record(&self.pending)? else {
            if self.pending.len() > WIRE_HEADER_LEN + super::record::MAX_PLAINTEXT_RECORD + 256 {
                return Err(NetError::Tls("pending TLS record exceeds its limit".into()));
            }
            return Ok(false);
        };
        self.pending.drain(..consumed);
        if record.content_type == 20 {
            if record.payload != [1] {
                return Err(NetError::Tls(
                    "invalid compatibility ChangeCipherSpec".into(),
                ));
            }
            return Ok(true);
        }
        let (content_type, content) = self.read_traffic.open(&record)?;
        match content_type {
            23 => self.application_data.extend(content),
            22 => self.process_post_handshake(&content)?,
            21 => {
                if content.len() != 2 {
                    return Err(NetError::Tls("malformed TLS alert".into()));
                }
                if content[1] == 0 {
                    self.peer_closed = true;
                } else {
                    return Err(NetError::Tls(format!(
                        "server TLS alert: level {}, description {}",
                        content[0], content[1]
                    )));
                }
            }
            _ => {
                return Err(NetError::Tls(
                    "unexpected encrypted TLS content type".into(),
                ))
            }
        }
        Ok(true)
    }

    /// Appends raw bytes from the transport into the pending record buffer.
    /// Reports `Ok(0)` at EOF, `Err(NetError::Timeout)` when the caller's read
    /// timeout expired.
    fn fill_pending(&mut self) -> Result<usize, NetError> {
        let mut chunk = [0_u8; 4096];
        match self.transport.read(&mut chunk) {
            Ok(0) => Ok(0),
            Ok(read) => {
                self.pending.extend_from_slice(&chunk[..read]);
                Ok(read)
            }
            Err(error) => Err(error),
        }
    }
}

impl Transport for TlsTransport {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, NetError> {
        if buffer.is_empty() {
            return Ok(0);
        }
        loop {
            if !self.application_data.is_empty() {
                let count = buffer.len().min(self.application_data.len());
                for slot in &mut buffer[..count] {
                    *slot = self.application_data.pop_front().unwrap_or_default();
                }
                return Ok(count);
            }
            if self.peer_closed {
                return Ok(0);
            }
            // Process any complete record already buffered from an earlier
            // read before asking the socket for more bytes.
            while self.drain_pending()? {
                if !self.application_data.is_empty() || self.peer_closed {
                    break;
                }
            }
            if !self.application_data.is_empty() {
                continue;
            }
            if self.peer_closed {
                return Ok(0);
            }
            let read = self.fill_pending()?;
            if read == 0 {
                return Err(NetError::Tls("unexpected EOF inside a TLS record".into()));
            }
        }
    }

    fn write_all(&mut self, buffer: &[u8]) -> Result<(), NetError> {
        if self.sent_close_notify {
            return Err(NetError::Closed);
        }
        for chunk in buffer.chunks(super::record::MAX_PLAINTEXT_RECORD) {
            send_encrypted(&mut *self.transport, &mut self.write_traffic, 23, chunk)?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), NetError> {
        self.transport.flush()
    }

    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> Result<(), NetError> {
        self.transport.set_read_timeout(timeout)
    }
}

impl Drop for TlsTransport {
    fn drop(&mut self) {
        let _ = self.close_notify();
    }
}

fn next_server_handshake(
    transport: &mut dyn Transport,
    buffer: &mut HandshakeBuffer,
    mut cipher: Option<&mut TrafficState>,
) -> Result<(u8, Vec<u8>, Vec<u8>), NetError> {
    loop {
        if let Some(message) = buffer.next().map_err(NetError::Tls)? {
            return Ok(message);
        }
        let record = read_wire_record(transport)?;
        match record.content_type {
            20 => {
                if record.payload != [1] {
                    return Err(NetError::Tls(
                        "invalid compatibility ChangeCipherSpec".into(),
                    ));
                }
            }
            21 => return Err(parse_plaintext_alert(&record.payload)),
            22 if cipher.is_none() => buffer.feed(&record.payload).map_err(NetError::Tls)?,
            22 => {
                return Err(NetError::Tls(
                    "plaintext handshake after ServerHello".into(),
                ))
            }
            23 => {
                let cipher = cipher.as_deref_mut().ok_or_else(|| {
                    NetError::Tls("encrypted record before keys were derived".into())
                })?;
                let (content_type, content) = cipher.open(&record)?;
                match content_type {
                    22 => buffer.feed(&content).map_err(NetError::Tls)?,
                    21 => return Err(parse_plaintext_alert(&content)),
                    _ => {
                        return Err(NetError::Tls(
                            "unexpected content during TLS handshake".into(),
                        ))
                    }
                }
            }
            _ => {
                return Err(NetError::Tls(
                    "unexpected TLS record during handshake".into(),
                ))
            }
        }
    }
}

fn parse_plaintext_alert(payload: &[u8]) -> NetError {
    if payload.len() == 2 {
        NetError::Tls(format!(
            "server TLS alert during handshake: level {}, description {}",
            payload[0], payload[1]
        ))
    } else {
        NetError::Tls("malformed TLS alert".into())
    }
}

fn build_client_hello(
    host: &str,
    random: &[u8; 32],
    session_id: &[u8; 32],
    public_key: &[u8; 32],
) -> Result<Vec<u8>, NetError> {
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.is_empty() || host.len() > 253 || !host.is_ascii() {
        return Err(NetError::InvalidAddress(host.into()));
    }
    let mut extensions = Vec::new();
    if host.parse::<std::net::IpAddr>().is_err() {
        let mut server_name = Vec::new();
        server_name.extend_from_slice(&(host.len() as u16 + 3).to_be_bytes());
        server_name.push(0);
        server_name.extend_from_slice(&(host.len() as u16).to_be_bytes());
        server_name.extend_from_slice(host.as_bytes());
        add_extension(&mut extensions, 0, &server_name)?;
    }
    add_extension(&mut extensions, 10, &[0, 2, 0, 0x1d])?;
    add_extension(&mut extensions, 13, &[0, 4, 0x04, 0x03, 0x08, 0x04])?;
    add_extension(&mut extensions, 43, &[2, 3, 4])?;
    let mut key_share = Vec::new();
    key_share.extend_from_slice(&36_u16.to_be_bytes());
    key_share.extend_from_slice(&0x001d_u16.to_be_bytes());
    key_share.extend_from_slice(&32_u16.to_be_bytes());
    key_share.extend_from_slice(public_key);
    add_extension(&mut extensions, 51, &key_share)?;

    let mut body = Vec::new();
    body.extend_from_slice(&0x0303_u16.to_be_bytes());
    body.extend_from_slice(random);
    body.push(32);
    body.extend_from_slice(session_id);
    body.extend_from_slice(&2_u16.to_be_bytes());
    body.extend_from_slice(&TLS_AES_128_GCM_SHA256.to_be_bytes());
    body.extend_from_slice(&[1, 0]);
    body.extend_from_slice(&(extensions.len() as u16).to_be_bytes());
    body.extend_from_slice(&extensions);
    handshake_bytes(1, &body).map_err(NetError::Tls)
}

fn add_extension(output: &mut Vec<u8>, kind: u16, body: &[u8]) -> Result<(), NetError> {
    let length = u16::try_from(body.len())
        .map_err(|_| NetError::Tls("TLS extension exceeds u16 length".into()))?;
    output.extend_from_slice(&kind.to_be_bytes());
    output.extend_from_slice(&length.to_be_bytes());
    output.extend_from_slice(body);
    Ok(())
}

fn parse_server_hello(body: &[u8], session_id: &[u8; 32]) -> Result<[u8; 32], NetError> {
    let mut cursor = Cursor::new(body);
    if cursor.u16().map_err(NetError::Tls)? != 0x0303 {
        return Err(NetError::Tls(
            "ServerHello legacy version is not TLS 1.2 compatibility mode".into(),
        ));
    }
    let random: [u8; 32] = cursor
        .take(32)
        .map_err(NetError::Tls)?
        .try_into()
        .map_err(|_| NetError::Tls("truncated ServerHello random".into()))?;
    const HELLO_RETRY_REQUEST: [u8; 32] = [
        0xcf, 0x21, 0xad, 0x74, 0xe5, 0x9a, 0x61, 0x11, 0xbe, 0x1d, 0x8c, 0x02, 0x1e, 0x65, 0xb8,
        0x91, 0xc2, 0xa2, 0x11, 0x16, 0x7a, 0xbb, 0x8c, 0x5e, 0x07, 0x9e, 0x09, 0xe2, 0xc8, 0xa8,
        0x33, 0x9c,
    ];
    if random == HELLO_RETRY_REQUEST {
        return Err(NetError::Unsupported("TLS HelloRetryRequest"));
    }
    if cursor.vector(1).map_err(NetError::Tls)? != session_id {
        return Err(NetError::Tls(
            "ServerHello did not echo the session id".into(),
        ));
    }
    if cursor.u16().map_err(NetError::Tls)? != TLS_AES_128_GCM_SHA256 {
        return Err(NetError::Unsupported(
            "TLS cipher suite other than AES-128-GCM-SHA256",
        ));
    }
    if cursor.u8().map_err(NetError::Tls)? != 0 {
        return Err(NetError::Tls("TLS compression is forbidden".into()));
    }
    let extensions = cursor.vector(2).map_err(NetError::Tls)?;
    cursor.finish().map_err(NetError::Tls)?;
    let mut extensions = Cursor::new(extensions);
    let mut seen = Vec::new();
    let mut version = None;
    let mut public_key = None;
    while !extensions.is_empty() {
        let kind = extensions.u16().map_err(NetError::Tls)?;
        let body = extensions.vector(2).map_err(NetError::Tls)?;
        if seen.contains(&kind) {
            return Err(NetError::Tls("duplicate ServerHello extension".into()));
        }
        seen.push(kind);
        match kind {
            43 if body == [3, 4] => version = Some(0x0304_u16),
            43 => {
                return Err(NetError::Tls(
                    "server negotiated a version other than TLS 1.3".into(),
                ))
            }
            51 => {
                let mut key = Cursor::new(body);
                if key.u16().map_err(NetError::Tls)? != 0x001d {
                    return Err(NetError::Unsupported("TLS group other than X25519"));
                }
                public_key = Some(
                    key.vector(2)
                        .map_err(NetError::Tls)?
                        .try_into()
                        .map_err(|_| NetError::Tls("server X25519 key must be 32 bytes".into()))?,
                );
                key.finish().map_err(NetError::Tls)?;
            }
            41 => return Err(NetError::Unsupported("TLS PSK/resumption")),
            _ => return Err(NetError::Unsupported("unsolicited ServerHello extension")),
        }
    }
    if version != Some(0x0304) {
        return Err(NetError::Tls("server did not select TLS 1.3".into()));
    }
    public_key.ok_or_else(|| NetError::Tls("ServerHello is missing X25519 key_share".into()))
}

fn parse_encrypted_extensions(body: &[u8]) -> Result<(), NetError> {
    let mut cursor = Cursor::new(body);
    let extensions = cursor.vector(2).map_err(NetError::Tls)?;
    cursor.finish().map_err(NetError::Tls)?;
    let mut extensions = Cursor::new(extensions);
    let mut saw_server_name = false;
    let mut saw_supported_groups = false;
    while !extensions.is_empty() {
        let kind = extensions.u16().map_err(NetError::Tls)?;
        let ext_body = extensions.vector(2).map_err(NetError::Tls)?;
        match kind {
            // Empty server_name acknowledges the SNI extension we offered.
            0 if ext_body.is_empty() && !saw_server_name => saw_server_name = true,
            // supported_groups (RFC 8446 §4.2.7): servers echo the client's
            // offered list. We accept a well-formed NamedGroupList (u16 length
            // prefix followed by u16 group ids, at least one, no duplicates).
            10 if !saw_supported_groups => {
                let mut groups = Cursor::new(ext_body);
                let list = groups.vector(2).map_err(NetError::Tls)?;
                groups.finish().map_err(NetError::Tls)?;
                if list.len() < 2 || list.len() % 2 != 0 {
                    return Err(NetError::Tls(
                        "malformed supported_groups extension in EncryptedExtensions".into(),
                    ));
                }
                let mut list = Cursor::new(list);
                let mut seen = Vec::new();
                while !list.is_empty() {
                    let group = list.u16().map_err(NetError::Tls)?;
                    if seen.contains(&group) {
                        return Err(NetError::Tls(
                            "duplicate group in supported_groups extension".into(),
                        ));
                    }
                    seen.push(group);
                }
                saw_supported_groups = true;
            }
            _ => {
                return Err(NetError::Tls(format!(
                    "unsupported EncryptedExtensions extension {kind} ({} bytes)",
                    ext_body.len()
                )));
            }
        }
    }
    Ok(())
}

fn parse_certificate_list(body: &[u8]) -> Result<Vec<Vec<u8>>, NetError> {
    let mut cursor = Cursor::new(body);
    if !cursor.vector(1).map_err(NetError::Tls)?.is_empty() {
        return Err(NetError::Unsupported(
            "nonempty certificate request context",
        ));
    }
    let list = cursor.vector(3).map_err(NetError::Tls)?;
    cursor.finish().map_err(NetError::Tls)?;
    let mut list = Cursor::new(list);
    let mut certificates = Vec::new();
    while !list.is_empty() {
        let certificate = list.vector(3).map_err(NetError::Tls)?;
        if certificate.is_empty() || certificate.len() > 65_536 {
            return Err(NetError::Tls(
                "empty or oversized server certificate".into(),
            ));
        }
        if !list.vector(2).map_err(NetError::Tls)?.is_empty() {
            return Err(NetError::Unsupported(
                "certificate extensions including OCSP/status",
            ));
        }
        certificates.push(certificate.to_vec());
        if certificates.len() > 8 {
            return Err(NetError::Tls(
                "server sent more than eight certificates".into(),
            ));
        }
    }
    if certificates.is_empty() {
        return Err(NetError::Tls(
            "server sent an empty certificate chain".into(),
        ));
    }
    Ok(certificates)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server_hello(random: [u8; 32], suite: u16, version: &[u8]) -> Vec<u8> {
        let mut body = vec![3, 3];
        body.extend_from_slice(&random);
        body.push(32);
        body.extend_from_slice(&[9; 32]);
        body.extend_from_slice(&suite.to_be_bytes());
        body.push(0);
        let mut extensions = Vec::new();
        add_extension(&mut extensions, 43, version).unwrap();
        let mut key_share = vec![0, 0x1d, 0, 32];
        key_share.extend_from_slice(&[7; 32]);
        add_extension(&mut extensions, 51, &key_share).unwrap();
        body.extend_from_slice(&(extensions.len() as u16).to_be_bytes());
        body.extend_from_slice(&extensions);
        body
    }

    #[test]
    fn negotiation_rejects_hrr_old_versions_and_wrong_suite() {
        let session = [9; 32];
        assert!(parse_server_hello(&server_hello([1; 32], 0x1301, &[3, 4]), &session).is_ok());
        assert!(parse_server_hello(&server_hello([1; 32], 0x1301, &[3, 3]), &session).is_err());
        assert!(parse_server_hello(&server_hello([1; 32], 0x1302, &[3, 4]), &session).is_err());
        let hrr = [
            0xcf, 0x21, 0xad, 0x74, 0xe5, 0x9a, 0x61, 0x11, 0xbe, 0x1d, 0x8c, 0x02, 0x1e, 0x65,
            0xb8, 0x91, 0xc2, 0xa2, 0x11, 0x16, 0x7a, 0xbb, 0x8c, 0x5e, 0x07, 0x9e, 0x09, 0xe2,
            0xc8, 0xa8, 0x33, 0x9c,
        ];
        assert!(matches!(
            parse_server_hello(&server_hello(hrr, 0x1301, &[3, 4]), &session),
            Err(NetError::Unsupported("TLS HelloRetryRequest"))
        ));
    }

    #[test]
    fn unsolicited_extensions_and_certificate_features_fail_closed() {
        assert!(parse_encrypted_extensions(&[0, 0]).is_ok());
        assert!(parse_encrypted_extensions(&[0, 4, 0, 0, 0, 0]).is_ok());
        assert!(parse_encrypted_extensions(&[0, 4, 0, 42, 0, 0]).is_err());
        let mut certificate = vec![0, 0, 0, 7, 0, 0, 1, 1, 0, 2, 0, 0];
        assert!(parse_certificate_list(&certificate).is_err());
        certificate[10] = 0;
        assert!(parse_certificate_list(&certificate).is_err());
    }

    #[test]
    fn supported_groups_in_encrypted_extensions_are_validated_strictly() {
        // EncryptedExtensions { supported_groups(10) = [x25519(0x001d)] }:
        // outer extension vector length 8, ext 0x000a, body len 4, vector len 2,
        // group 0x001d.
        let valid = [0, 8, 0, 10, 0, 4, 0, 2, 0, 0x1d];
        assert!(parse_encrypted_extensions(&valid).is_ok());
        // Two groups, in order, are accepted (OpenSSL echoes x25519 + others).
        let two_groups = [0, 12, 0, 10, 0, 8, 0, 6, 0, 0x1d, 0, 0x17, 0, 0x18];
        assert!(parse_encrypted_extensions(&two_groups).is_ok());
        // Duplicate supported_groups extension is rejected.
        let duplicate_ext = [
            0, 16, 0, 10, 0, 4, 0, 2, 0, 0x1d, 0, 10, 0, 4, 0, 2, 0, 0x1d,
        ];
        assert!(parse_encrypted_extensions(&duplicate_ext).is_err());
        // Empty group list, odd-length group list and duplicated group ids are rejected.
        let empty_list = [0, 8, 0, 10, 0, 4, 0, 0];
        assert!(parse_encrypted_extensions(&empty_list).is_err());
        let odd_list = [0, 8, 0, 10, 0, 4, 0, 1, 0, 0x1d];
        assert!(parse_encrypted_extensions(&odd_list).is_err());
        let dup_group = [0, 12, 0, 10, 0, 8, 0, 4, 0, 0x1d, 0, 0x1d];
        assert!(parse_encrypted_extensions(&dup_group).is_err());
        // Body length mismatching the inner vector or trailing bytes are rejected.
        let bad_inner_len = [0, 8, 0, 10, 0, 4, 0, 2, 0, 0x1d, 0, 0];
        assert!(parse_encrypted_extensions(&bad_inner_len).is_err());
        let truncated = [0, 10, 0, 10, 0, 4, 0, 2, 0, 0x1d];
        assert!(parse_encrypted_extensions(&truncated).is_err());
    }

    fn post_handshake_transport(incoming: Vec<u8>) -> TlsTransport {
        TlsTransport {
            transport: Box::new(crate::MemoryTransport::new(incoming)),
            read_traffic: TrafficState::new([7; 32]).unwrap(),
            write_traffic: TrafficState::new([8; 32]).unwrap(),
            application_data: VecDeque::new(),
            pending: Vec::new(),
            post_handshake: HandshakeBuffer::default(),
            peer_closed: false,
            sent_close_notify: false,
        }
    }

    #[test]
    fn requested_key_update_rotates_read_and_write_keys() {
        let mut sender = TrafficState::new([7; 32]).unwrap();
        let update = handshake_bytes(HANDSHAKE_KEY_UPDATE, &[1]).unwrap();
        let mut incoming = sender.seal(22, &update).unwrap().payload;
        sender.update().unwrap();
        incoming.extend_from_slice(&sender.seal(23, b"after").unwrap().payload);
        let mut transport = post_handshake_transport(incoming);
        let mut output = [0_u8; 16];
        assert_eq!(transport.read(&mut output).unwrap(), 5);
        assert_eq!(&output[..5], b"after");
        transport.write_all(b"response").unwrap();
    }

    #[test]
    fn invalid_key_update_and_fatal_alerts_fail_closed() {
        let mut sender = TrafficState::new([7; 32]).unwrap();
        let update = handshake_bytes(HANDSHAKE_KEY_UPDATE, &[2]).unwrap();
        let incoming = sender.seal(22, &update).unwrap().payload;
        let mut transport = post_handshake_transport(incoming);
        assert!(transport.read(&mut [0_u8; 1]).is_err());

        let mut sender = TrafficState::new([7; 32]).unwrap();
        let incoming = sender.seal(21, &[2, 40]).unwrap().payload;
        let mut transport = post_handshake_transport(incoming);
        assert!(matches!(
            transport.read(&mut [0_u8; 1]),
            Err(NetError::Tls(_))
        ));
    }

    #[test]
    fn close_notify_is_a_clean_eof() {
        let mut sender = TrafficState::new([7; 32]).unwrap();
        let incoming = sender.seal(21, &[1, 0]).unwrap().payload;
        let mut transport = post_handshake_transport(incoming);
        assert_eq!(transport.read(&mut [0_u8; 1]).unwrap(), 0);
        assert!(transport.peer_closed);
        assert_eq!(transport.read(&mut [0_u8; 1]).unwrap(), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires network access; run explicitly for a production smoke test"]
    fn real_twitch_handshake_without_credentials() {
        let mut transport = SystemTls::new()
            .connect("id.twitch.tv", 443, Duration::from_secs(15))
            .unwrap();
        transport.close_notify().unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires network access; run explicitly for a production smoke test"]
    fn real_google_handshake_without_credentials() {
        let mut transport = SystemTls::new()
            .connect("oauth2.googleapis.com", 443, Duration::from_secs(15))
            .unwrap();
        transport.close_notify().unwrap();
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    #[test]
    fn unsupported_platform_never_falls_back_to_plaintext() {
        assert!(matches!(
            SystemTls::new().connect("example.com", 443, Duration::from_millis(1)),
            Err(NetError::Unsupported(_))
        ));
    }
}
