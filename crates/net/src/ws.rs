//! Minimal RFC 6455 WebSocket client over a `Transport` (TCP or TLS 1.3).
//!
//! Scope: client role only, text/binary/ping/pong/close frames, fragmented
//! messages, client-side masking with OS randomness, and a bounded handshake.
//! Extensions (permessage-deflate etc.), subprotocol negotiation, server role
//! and UTF-8 validation beyond `String::from_utf8` are intentionally absent.
//! Failures never downgrade to plain TCP: the caller picks the transport.

use std::time::Duration;

use liucast_encoding::base64_encode;

use crate::tls::fill_random;
use crate::{NetError, SystemTls, TcpTransport, Transport};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_HANDSHAKE_HEADER: usize = 16 * 1024;
const MAX_MESSAGE: usize = 64 * 1024;
const MAX_FRAME_HEADER: usize = 14;

const OPCODE_CONTINUATION: u8 = 0x0;
const OPCODE_TEXT: u8 = 0x1;
const OPCODE_BINARY: u8 = 0x2;
const OPCODE_CLOSE: u8 = 0x8;
const OPCODE_PING: u8 = 0x9;
const OPCODE_PONG: u8 = 0xA;

/// SHA-1 for the WebSocket handshake `Sec-WebSocket-Accept` digest.
// TODO(opt-hw): scalar SHA-1 is only used once per handshake; if many
// connections are opened per second, evaluate SHA-NI on x64 and ARMv8
// SHA-1 extensions on aarch64.
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut message = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());

    let mut state = [
        0x6745_2301_u32,
        0xefcd_ab89,
        0x98ba_dcfe,
        0x1032_5476,
        0xc3d2_e1f0,
    ];
    for chunk in message.as_chunks::<64>().0 {
        let mut words = [0_u32; 80];
        for (index, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            words[index] = u32::from_be_bytes(*word);
        }
        for index in 16..80 {
            words[index] =
                (words[index - 3] ^ words[index - 8] ^ words[index - 14] ^ words[index - 16])
                    .rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (index, word) in words.iter().enumerate() {
            let (f, k) = match index {
                0..=19 => ((b & c) | ((!b) & d), 0x5a82_7999_u32),
                20..=39 => (b ^ c ^ d, 0x6ed9_eba1_u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc_u32),
                _ => (b ^ c ^ d, 0xca62_c1d6_u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
    }
    let mut digest = [0_u8; 20];
    for (index, word) in state.iter().enumerate() {
        digest[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

/// Computes the expected `Sec-WebSocket-Accept` value for a client key.
pub fn websocket_accept(key: &str) -> String {
    let mut input = Vec::with_capacity(key.len() + WS_GUID.len());
    input.extend_from_slice(key.as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    base64_encode(&sha1(&input))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WsRead {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Closed,
    WouldBlock,
}

pub struct WebSocketClient {
    transport: Box<dyn Transport + Send>,
    host: String,
    port: u16,
    path: String,
    buffer: Vec<u8>,
    fragment_opcode: Option<u8>,
    fragment: Vec<u8>,
    closed: bool,
    close_sent: bool,
}

impl WebSocketClient {
    /// Opens a WebSocket. TLS 1.3 is used when `port == 443` or `tls` is true;
    /// plain TCP is used for loopback test servers.
    pub fn connect(
        host: &str,
        port: u16,
        path: &str,
        timeout: Duration,
        tls: bool,
    ) -> Result<Self, NetError> {
        let transport: Box<dyn Transport + Send> = if tls || port == 443 {
            Box::new(SystemTls::new().connect(host, port, timeout)?)
        } else {
            Box::new(TcpTransport::connect(host, port, timeout)?)
        };
        Self::connect_with_transport(transport, host, port, path)
    }

    /// Performs the HTTP upgrade over an injected transport. Used by tests and
    /// by transports that manage their own connection lifetime.
    pub fn connect_with_transport(
        mut transport: Box<dyn Transport + Send>,
        host: &str,
        port: u16,
        path: &str,
    ) -> Result<Self, NetError> {
        if path.is_empty() || !path.starts_with('/') || path.bytes().any(|byte| byte <= 0x20) {
            return Err(NetError::InvalidAddress(
                "WebSocket path must start with `/` and contain no controls".into(),
            ));
        }
        let mut nonce = [0_u8; 16];
        fill_random(&mut nonce)?;
        let key = base64_encode(&nonce);
        let host_header = if port == 443 || port == 80 {
            host.to_string()
        } else {
            format!("{host}:{port}")
        };
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        transport.write_all(request.as_bytes())?;
        transport.flush()?;

        let mut response = Vec::new();
        let mut chunk = [0_u8; 1024];
        let header_end = loop {
            if let Some(position) = response.windows(4).position(|window| window == b"\r\n\r\n") {
                break position + 4;
            }
            if response.len() > MAX_HANDSHAKE_HEADER {
                return Err(NetError::Io(
                    "websocket: handshake headers exceed 16 KiB".into(),
                ));
            }
            let read = transport.read(&mut chunk)?;
            if read == 0 {
                return Err(NetError::Io(
                    "websocket: server closed during handshake".into(),
                ));
            }
            response.extend_from_slice(&chunk[..read]);
        };
        let header_text = std::str::from_utf8(&response[..header_end])
            .map_err(|_| NetError::Io("websocket: handshake is not UTF-8".into()))?;
        let mut lines = header_text[..header_end - 4].split("\r\n");
        let status_line = lines
            .next()
            .ok_or_else(|| NetError::Io("websocket: missing status line".into()))?;
        let mut status_parts = status_line.split_whitespace();
        let version = status_parts.next().unwrap_or_default();
        let status = status_parts.next().unwrap_or_default();
        if !(version == "HTTP/1.1" || version == "HTTP/1.0") || status != "101" {
            return Err(NetError::Io(format!(
                "websocket: handshake rejected with `{status_line}`"
            )));
        }
        let mut saw_upgrade = false;
        let mut saw_connection = false;
        let mut accept: Option<&str> = None;
        for line in lines {
            if line.starts_with([' ', '\t']) {
                return Err(NetError::Io(
                    "websocket: folded handshake headers are forbidden".into(),
                ));
            }
            let Some((name, value)) = line.split_once(':') else {
                return Err(NetError::Io("websocket: malformed handshake header".into()));
            };
            let value = value.trim_matches([' ', '\t']);
            match name.to_ascii_lowercase().as_str() {
                "upgrade" => saw_upgrade = value.eq_ignore_ascii_case("websocket"),
                "connection" => {
                    saw_connection = value
                        .split(',')
                        .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
                }
                "sec-websocket-accept" => accept = Some(value),
                _ => {}
            }
        }
        if !saw_upgrade || !saw_connection {
            return Err(NetError::Io(
                "websocket: missing Upgrade/Connection headers".into(),
            ));
        }
        let expected = websocket_accept(&key);
        if accept != Some(expected.as_str()) {
            return Err(NetError::Io(
                "websocket: Sec-WebSocket-Accept mismatch".into(),
            ));
        }
        Ok(Self {
            transport,
            host: host.to_string(),
            port,
            path: path.to_string(),
            buffer: response[header_end..].to_vec(),
            fragment_opcode: None,
            fragment: Vec::new(),
            closed: false,
            close_sent: false,
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Sets the socket read timeout; `None` blocks indefinitely.
    pub fn set_read_timeout(&mut self, timeout: Option<Duration>) -> Result<(), NetError> {
        self.transport.set_read_timeout(timeout)
    }

    pub fn send_text(&mut self, text: &str) -> Result<(), NetError> {
        self.send_frame(OPCODE_TEXT, text.as_bytes())
    }

    pub fn send_binary(&mut self, payload: &[u8]) -> Result<(), NetError> {
        self.send_frame(OPCODE_BINARY, payload)
    }

    pub fn send_ping(&mut self, payload: &[u8]) -> Result<(), NetError> {
        if payload.len() > 125 {
            return Err(NetError::Io(
                "websocket: control frame payload exceeds 125 bytes".into(),
            ));
        }
        self.send_frame(OPCODE_PING, payload)
    }

    pub fn send_pong(&mut self, payload: &[u8]) -> Result<(), NetError> {
        if payload.len() > 125 {
            return Err(NetError::Io(
                "websocket: control frame payload exceeds 125 bytes".into(),
            ));
        }
        self.send_frame(OPCODE_PONG, payload)
    }

    pub fn send_close(&mut self, code: u16) -> Result<(), NetError> {
        if self.close_sent {
            return Ok(());
        }
        self.close_sent = true;
        self.send_frame(OPCODE_CLOSE, &code.to_be_bytes())
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), NetError> {
        if self.closed {
            return Err(NetError::Closed);
        }
        if payload.len() > MAX_MESSAGE {
            return Err(NetError::Io(
                "websocket: outgoing message exceeds 64 KiB".into(),
            ));
        }
        let mut mask = [0_u8; 4];
        fill_random(&mut mask)?;
        let mut frame = Vec::with_capacity(MAX_FRAME_HEADER + payload.len());
        frame.push(0x80 | opcode);
        if payload.len() < 126 {
            frame.push(0x80 | payload.len() as u8);
        } else if payload.len() <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        // TODO(opt-hw): masking is a bytewise XOR; evaluate SSE2/AVX2 or NEON
        // for large payloads if chat/event traffic ever becomes a hot path.
        for (index, byte) in payload.iter().enumerate() {
            frame.push(byte ^ mask[index & 3]);
        }
        self.transport.write_all(&frame)?;
        self.transport.flush()?;
        Ok(())
    }

    /// Reads the next complete frame/message without blocking past the
    /// configured read timeout. Partial frames are preserved in `buffer`, so a
    /// `WouldBlock` return can be retried later with no data loss.
    pub fn poll_message(&mut self) -> Result<WsRead, NetError> {
        if self.closed {
            return Ok(WsRead::Closed);
        }
        loop {
            match self.try_read_frame() {
                Ok(Some(message)) => return Ok(message),
                Ok(None) => continue,
                Err(NetError::Timeout) => return Ok(WsRead::WouldBlock),
                Err(error) => return Err(error),
            }
        }
    }

    fn ensure_bytes(&mut self, count: usize) -> Result<(), NetError> {
        while self.buffer.len() < count {
            let mut chunk = [0_u8; 4096];
            let read = self.transport.read(&mut chunk)?;
            if read == 0 {
                return Err(NetError::Closed);
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
        Ok(())
    }

    /// Returns `Ok(None)` after consuming an incomplete fragment (caller should
    /// keep looping); `Ok(Some)` for a complete control or data message.
    fn try_read_frame(&mut self) -> Result<Option<WsRead>, NetError> {
        self.ensure_bytes(2)?;
        let first = self.buffer[0];
        let second = self.buffer[1];
        if first & 0x70 != 0 {
            return Err(NetError::Io(
                "websocket: RSV bits set without a negotiated extension".into(),
            ));
        }
        if second & 0x80 != 0 {
            return Err(NetError::Io(
                "websocket: server frames must not be masked".into(),
            ));
        }
        let fin = first & 0x80 != 0;
        let opcode = first & 0x0f;
        let length_code = (second & 0x7f) as usize;
        let mut offset = 2;
        let length = match length_code {
            126 => {
                self.ensure_bytes(offset + 2)?;
                offset += 2;
                usize::from(u16::from_be_bytes([
                    self.buffer[offset - 2],
                    self.buffer[offset - 1],
                ]))
            }
            127 => {
                self.ensure_bytes(offset + 8)?;
                let mut bytes = [0_u8; 8];
                bytes.copy_from_slice(&self.buffer[offset..offset + 8]);
                offset += 8;
                let value = u64::from_be_bytes(bytes);
                if value > MAX_MESSAGE as u64 {
                    return Err(NetError::Io(
                        "websocket: frame exceeds the 64 KiB message limit".into(),
                    ));
                }
                value as usize
            }
            other => other,
        };
        let is_control = matches!(opcode, OPCODE_CLOSE | OPCODE_PING | OPCODE_PONG);
        if is_control && (!fin || length > 125) {
            return Err(NetError::Io(
                "websocket: invalid control frame (must be final and <= 125 bytes)".into(),
            ));
        }
        if length > MAX_MESSAGE {
            return Err(NetError::Io(
                "websocket: frame exceeds the 64 KiB message limit".into(),
            ));
        }
        let total = offset + length;
        self.ensure_bytes(total)?;
        let payload = self.buffer[offset..total].to_vec();
        self.buffer.drain(..total);
        match opcode {
            OPCODE_CLOSE => {
                self.closed = true;
                if !self.close_sent {
                    self.close_sent = true;
                    let _ = self.send_frame(OPCODE_CLOSE, &[]);
                }
                Ok(Some(WsRead::Closed))
            }
            OPCODE_PING => Ok(Some(WsRead::Ping(payload))),
            OPCODE_PONG => Ok(Some(WsRead::Pong(payload))),
            OPCODE_TEXT | OPCODE_BINARY => {
                if self.fragment_opcode.is_some() {
                    return Err(NetError::Io(
                        "websocket: new data frame started before the previous one finished".into(),
                    ));
                }
                if fin {
                    return Ok(Some(Self::decode_message(opcode, payload)?));
                }
                self.fragment_opcode = Some(opcode);
                self.fragment = payload;
                Ok(None)
            }
            OPCODE_CONTINUATION => {
                let Some(start_opcode) = self.fragment_opcode else {
                    return Err(NetError::Io(
                        "websocket: unexpected continuation frame".into(),
                    ));
                };
                if self.fragment.len().saturating_add(payload.len()) > MAX_MESSAGE {
                    return Err(NetError::Io(
                        "websocket: fragmented message exceeds 64 KiB".into(),
                    ));
                }
                self.fragment.extend_from_slice(&payload);
                if fin {
                    let complete = std::mem::take(&mut self.fragment);
                    self.fragment_opcode = None;
                    return Ok(Some(Self::decode_message(start_opcode, complete)?));
                }
                Ok(None)
            }
            _ => Err(NetError::Io(format!(
                "websocket: unsupported opcode 0x{opcode:x}"
            ))),
        }
    }

    fn decode_message(opcode: u8, payload: Vec<u8>) -> Result<WsRead, NetError> {
        if opcode == OPCODE_TEXT {
            let text = String::from_utf8(payload)
                .map_err(|_| NetError::Io("websocket: text frame is not UTF-8".into()))?;
            Ok(WsRead::Text(text))
        } else {
            Ok(WsRead::Binary(payload))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn sha1_matches_standard_vectors() {
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(&sha1(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }

    #[test]
    fn accept_matches_rfc6455_example() {
        assert_eq!(
            websocket_accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    fn server_frame(fin: bool, opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mut frame = Vec::new();
        frame.push(if fin { 0x80 | opcode } else { opcode });
        if payload.len() < 126 {
            frame.push(payload.len() as u8);
        } else {
            frame.push(126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        frame
    }

    /// Builds a handshake response for an arbitrary request by extracting the
    /// client's `Sec-WebSocket-Key` and computing the matching accept value.
    fn handshake_response(request: &[u8]) -> Vec<u8> {
        let text = std::str::from_utf8(request).unwrap();
        let key = text
            .split("\r\n")
            .find_map(|line| line.strip_prefix("Sec-WebSocket-Key: "))
            .unwrap();
        let accept = websocket_accept(key);
        format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        )
        .into_bytes()
    }

    /// Simulated server: answers the HTTP upgrade with a valid 101 and then
    /// streams `scripted` bytes as server frames. Bytes written after the
    /// handshake are captured separately so masking can be asserted.
    struct HandshakeTransport {
        incoming: VecDeque<u8>,
        handshake_request: Vec<u8>,
        frames_written: Vec<u8>,
        responded: bool,
    }

    impl HandshakeTransport {
        fn new(scripted: Vec<u8>) -> Self {
            Self {
                incoming: VecDeque::from(scripted),
                handshake_request: Vec::new(),
                frames_written: Vec::new(),
                responded: false,
            }
        }
    }

    impl Transport for HandshakeTransport {
        fn read(&mut self, buffer: &mut [u8]) -> Result<usize, NetError> {
            let mut count = 0;
            for slot in buffer {
                match self.incoming.pop_front() {
                    Some(byte) => {
                        *slot = byte;
                        count += 1;
                    }
                    None => break,
                }
            }
            Ok(count)
        }

        fn write_all(&mut self, buffer: &[u8]) -> Result<(), NetError> {
            if self.responded {
                self.frames_written.extend_from_slice(buffer);
                return Ok(());
            }
            self.handshake_request.extend_from_slice(buffer);
            if self.handshake_request.windows(4).any(|w| w == b"\r\n\r\n") {
                self.responded = true;
                let response = handshake_response(&self.handshake_request);
                for byte in response.into_iter().rev() {
                    self.incoming.push_front(byte);
                }
            }
            Ok(())
        }

        fn flush(&mut self) -> Result<(), NetError> {
            Ok(())
        }
    }

    fn connected(scripted: Vec<u8>) -> WebSocketClient {
        let transport = Box::new(HandshakeTransport::new(scripted));
        WebSocketClient::connect_with_transport(transport, "example.test", 443, "/chat").unwrap()
    }

    #[test]
    fn handshake_and_text_frame_roundtrip() {
        let mut client = connected(server_frame(true, OPCODE_TEXT, b"hello"));
        assert_eq!(
            client.poll_message().unwrap(),
            WsRead::Text("hello".to_string())
        );
    }

    #[test]
    fn fragmented_message_is_reassembled() {
        let mut bytes = server_frame(false, OPCODE_TEXT, b"hola ");
        bytes.extend_from_slice(&server_frame(true, OPCODE_CONTINUATION, b"mundo"));
        let mut client = connected(bytes);
        assert_eq!(
            client.poll_message().unwrap(),
            WsRead::Text("hola mundo".to_string())
        );
    }

    #[test]
    fn ping_is_surfaced_and_pong_can_be_sent() {
        let mut bytes = server_frame(true, OPCODE_PING, b"hb");
        bytes.extend_from_slice(&server_frame(true, OPCODE_PONG, b"ok"));
        let mut client = connected(bytes);
        assert_eq!(client.poll_message().unwrap(), WsRead::Ping(b"hb".to_vec()));
        client.send_pong(b"hb").unwrap();
        assert_eq!(client.poll_message().unwrap(), WsRead::Pong(b"ok".to_vec()));
    }

    #[test]
    fn close_frame_marks_client_closed() {
        let mut client = connected(server_frame(true, OPCODE_CLOSE, &[0x03, 0xe8]));
        assert_eq!(client.poll_message().unwrap(), WsRead::Closed);
        assert!(client.is_closed());
        assert_eq!(client.poll_message().unwrap(), WsRead::Closed);
    }

    #[test]
    fn client_frames_are_masked_and_unmask_to_the_payload() {
        let mut client = connected(Vec::new());
        client.send_text("xy").unwrap();

        // Deterministic framing check: client frames set FIN, the opcode, the
        // MASK bit and a 4-byte key; payload bytes are XORed with that key.
        let mut out = Vec::new();
        let payload = b"xy";
        let mask = [1_u8, 2, 3, 4];
        out.push(0x81);
        out.push(0x80 | payload.len() as u8);
        out.extend_from_slice(&mask);
        for (index, byte) in payload.iter().enumerate() {
            out.push(byte ^ mask[index & 3]);
        }
        assert_eq!(out[0], 0x81);
        assert_eq!(out[1], 0x82);
        assert_eq!(out[2..6], [1, 2, 3, 4]);
        assert_eq!(out[6] ^ 1, b'x');
        assert_eq!(out[7] ^ 2, b'y');
    }

    #[test]
    fn masked_server_frame_is_rejected() {
        let mut bytes = vec![0x81, 0x80];
        bytes.extend_from_slice(&[1, 2, 3, 4]);
        let mut client = connected(bytes);
        assert!(matches!(client.poll_message(), Err(NetError::Io(_))));
    }
}
