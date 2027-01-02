//! Opt-in, insecure public test identities and a loopback-only TLS 1.3 server.
//! Never enable `test-support` in production builds.
use super::TlsTransport;
use crate::tls::crypto::{
    constant_time_eq, derive_secret, hkdf_expand_label, hkdf_extract, hmac, sha256,
};
use crate::tls::protocol::{handshake_bytes, Cursor, HandshakeBuffer};
use crate::tls::random::fill_random;
use crate::tls::record::{read_wire_record, write_wire_record, TrafficState};
use crate::tls::x25519::x25519;
use crate::tls::x509::fixtures::sign_der_for_test;
pub use crate::tls::x509::fixtures::{loopback_identity, LoopbackIdentity};
use crate::{NetError, TcpTransport, TlsConnector, Transport};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub enum Fault {
    None,
    Signature,
    Finished,
    RecordTag,
}

struct Socket(TcpStream);

impl Transport for Socket {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, NetError> {
        self.0
            .read(buffer)
            .map_err(|error| NetError::Io(error.to_string()))
    }

    fn write_all(&mut self, buffer: &[u8]) -> Result<(), NetError> {
        self.0
            .write_all(buffer)
            .map_err(|error| NetError::Io(error.to_string()))
    }

    fn flush(&mut self) -> Result<(), NetError> {
        self.0
            .flush()
            .map_err(|error| NetError::Io(error.to_string()))
    }
}

fn accept(listener: &TcpListener) -> Socket {
    listener.set_nonblocking(true).unwrap();
    let start = Instant::now();
    loop {
        match listener.accept() {
            Ok((stream, peer)) => {
                assert!(peer.ip().is_loopback());
                stream
                    .set_read_timeout(Some(Duration::from_secs(15)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(15)))
                    .unwrap();
                return Socket(stream);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    start.elapsed() < Duration::from_secs(20),
                    "TLS fixture accept timed out"
                );
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("TLS fixture accept failed: {error}"),
        }
    }
}

fn client_hello(socket: &mut Socket) -> Vec<u8> {
    let mut header = [0; 5];
    socket.0.read_exact(&mut header).unwrap();
    assert_eq!(&header[..3], &[22, 3, 1]);
    let length = usize::from(u16::from_be_bytes([header[3], header[4]]));
    assert!(length <= 16384);
    let mut raw = vec![0; length];
    socket.0.read_exact(&mut raw).unwrap();
    raw
}

fn server_hello(raw: &[u8], private: &[u8; 32]) -> (Vec<u8>, [u8; 32]) {
    let mut messages = HandshakeBuffer::default();
    messages.feed(raw).unwrap();
    let (kind, body, _) = messages.next().unwrap().unwrap();
    assert_eq!(kind, 1);
    assert!(messages.is_empty());
    let mut cursor = Cursor::new(&body);
    assert_eq!(cursor.u16().unwrap(), 0x0303);
    cursor.take(32).unwrap();
    let session = cursor.vector(1).unwrap();
    let suites = cursor.vector(2).unwrap();
    assert!(suites.as_chunks::<2>().0.contains(&[0x13, 1]));
    assert_eq!(cursor.vector(1).unwrap(), &[0]);
    let mut extensions = Cursor::new(cursor.vector(2).unwrap());
    cursor.finish().unwrap();
    let mut peer_key = None;
    let mut version = false;
    while !extensions.is_empty() {
        let kind = extensions.u16().unwrap();
        let bytes = extensions.vector(2).unwrap();
        if kind == 43 {
            let mut versions = Cursor::new(bytes);
            version = versions
                .vector(1)
                .unwrap()
                .as_chunks::<2>()
                .0
                .contains(&[3, 4]);
            versions.finish().unwrap();
        } else if kind == 51 {
            let mut shares = Cursor::new(bytes);
            let mut entries = Cursor::new(shares.vector(2).unwrap());
            shares.finish().unwrap();
            while !entries.is_empty() {
                let group = entries.u16().unwrap();
                let key = entries.vector(2).unwrap();
                if group == 29 {
                    peer_key = Some(<[u8; 32]>::try_from(key).unwrap());
                }
            }
        }
    }
    assert!(version);
    let mut base = [0; 32];
    base[0] = 9;
    let public = x25519(private, &base).unwrap();
    let shared = x25519(private, &peer_key.unwrap()).unwrap();
    let mut random = [0; 32];
    fill_random(&mut random).unwrap();
    let mut body = 0x0303_u16.to_be_bytes().to_vec();
    body.extend_from_slice(&random);
    body.push(session.len() as u8);
    body.extend_from_slice(session);
    body.extend_from_slice(&[0x13, 1, 0]);
    let mut selected = vec![0, 43, 0, 2, 3, 4, 0, 51, 0, 36, 0, 29, 0, 32];
    selected.extend_from_slice(&public);
    body.extend_from_slice(&(selected.len() as u16).to_be_bytes());
    body.extend_from_slice(&selected);
    (handshake_bytes(2, &body).unwrap(), shared)
}

fn encrypted_handshake(
    socket: &mut Socket,
    traffic: &mut TrafficState,
    transcript: &mut Vec<u8>,
    kind: u8,
    body: &[u8],
) -> Result<(), NetError> {
    let raw = handshake_bytes(kind, body).map_err(NetError::Tls)?;
    socket.write_all(&traffic.seal(22, &raw)?.payload)?;
    transcript.extend_from_slice(&raw);
    Ok(())
}

pub fn accept_tls(
    listener: TcpListener,
    identity: LoopbackIdentity,
    fault: Fault,
) -> Result<ServerTlsTransport, NetError> {
    assert!(listener.local_addr().unwrap().ip().is_loopback());
    let mut socket = accept(&listener);
    let hello = client_hello(&mut socket);
    let mut private = [0; 32];
    fill_random(&mut private)?;
    let (reply, shared) = server_hello(&hello, &private);
    write_wire_record(&mut socket, 22, 0x0303, &reply)?;
    let mut transcript = hello;
    transcript.extend_from_slice(&reply);
    let zeros = [0; 32];
    let early = hkdf_extract(&zeros, &zeros);
    let derived = derive_secret(&early, "derived", b"").map_err(NetError::Tls)?;
    let handshake = hkdf_extract(&derived, &shared);
    let client_secret =
        derive_secret(&handshake, "c hs traffic", &transcript).map_err(NetError::Tls)?;
    let server_secret =
        derive_secret(&handshake, "s hs traffic", &transcript).map_err(NetError::Tls)?;
    let mut client_handshake = TrafficState::new(client_secret)?;
    let mut server_handshake = TrafficState::new(server_secret)?;
    encrypted_handshake(
        &mut socket,
        &mut server_handshake,
        &mut transcript,
        8,
        &[0, 0],
    )?;
    let mut entries = Vec::new();
    for cert in &identity.chain {
        entries.extend_from_slice(&(cert.len() as u32).to_be_bytes()[1..]);
        entries.extend_from_slice(cert);
        entries.extend_from_slice(&[0, 0]);
    }
    let mut certificates = vec![0];
    certificates.extend_from_slice(&(entries.len() as u32).to_be_bytes()[1..]);
    certificates.extend_from_slice(&entries);
    encrypted_handshake(
        &mut socket,
        &mut server_handshake,
        &mut transcript,
        11,
        &certificates,
    )?;
    let mut signed = vec![0x20; 64];
    signed.extend_from_slice(b"TLS 1.3, server CertificateVerify");
    signed.push(0);
    signed.extend_from_slice(&sha256(&transcript));
    let mut nonce = [0; 32];
    fill_random(&mut nonce)?;
    nonce[0] = 1;
    // Valid scalar whose low limb exposes lexicographic array comparisons.
    nonce[24..].fill(0xff);
    let mut signature = sign_der_for_test(&signed, &identity.signing_key, &nonce);
    if matches!(fault, Fault::Signature) {
        *signature.last_mut().unwrap() ^= 1;
    }
    let mut verify = 0x0403_u16.to_be_bytes().to_vec();
    verify.extend_from_slice(&(signature.len() as u16).to_be_bytes());
    verify.extend_from_slice(&signature);
    encrypted_handshake(
        &mut socket,
        &mut server_handshake,
        &mut transcript,
        15,
        &verify,
    )?;
    let key = hkdf_expand_label(&server_secret, "finished", b"", 32).map_err(NetError::Tls)?;
    let mut finished = hmac(&key, &sha256(&transcript));
    if matches!(fault, Fault::Finished) {
        finished[0] ^= 1;
    }
    encrypted_handshake(
        &mut socket,
        &mut server_handshake,
        &mut transcript,
        20,
        &finished,
    )?;
    socket.flush()?;
    let record = read_wire_record(&mut socket)?;
    let (kind, raw) = client_handshake.open(&record)?;
    assert_eq!(kind, 22);
    let key = hkdf_expand_label(&client_secret, "finished", b"", 32).map_err(NetError::Tls)?;
    let expected_finished = hmac(&key, &sha256(&transcript));
    assert_eq!(&raw[..4], &[20, 0, 0, 32]);
    assert!(
        constant_time_eq(&raw[4..], &expected_finished),
        "client Finished must authenticate transcript"
    );
    let derived = derive_secret(&handshake, "derived", b"").map_err(NetError::Tls)?;
    let master = hkdf_extract(&derived, &zeros);
    let incoming = TrafficState::new(
        derive_secret(&master, "c ap traffic", &transcript).map_err(NetError::Tls)?,
    )?;
    let outgoing = TrafficState::new(
        derive_secret(&master, "s ap traffic", &transcript).map_err(NetError::Tls)?,
    )?;
    Ok(ServerTlsTransport {
        socket,
        incoming,
        outgoing,
        fault,
        pending: VecDeque::new(),
        ciphertext: Vec::new(),
        closed: false,
    })
}

pub struct ServerTlsTransport {
    socket: Socket,
    incoming: TrafficState,
    outgoing: TrafficState,
    fault: Fault,
    pending: VecDeque<u8>,
    ciphertext: Vec<u8>,
    closed: bool,
}

impl ServerTlsTransport {
    pub fn assert_encrypted(&self, plaintext: &[u8]) {
        assert!(!plaintext.is_empty());
        assert!(
            !self
                .ciphertext
                .windows(plaintext.len())
                .any(|bytes| bytes == plaintext),
            "application payload must not cross TCP as plaintext"
        );
    }

    pub fn close_notify(&mut self) -> Result<(), NetError> {
        self.socket
            .write_all(&self.outgoing.seal(21, &[1, 0])?.payload)?;
        self.socket.flush()
    }
}

impl Transport for ServerTlsTransport {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, NetError> {
        if buffer.is_empty() {
            return Ok(0);
        }
        while self.pending.is_empty() && !self.closed {
            let record = read_wire_record(&mut self.socket)?;
            if self.ciphertext.len() + record.payload.len() > 1024 * 1024 {
                return Err(NetError::Unsupported("TLS fixture ciphertext limit"));
            }
            self.ciphertext.extend_from_slice(&record.payload);
            let (kind, bytes) = self.incoming.open(&record)?;
            match kind {
                23 => self.pending.extend(bytes),
                21 if bytes == [1, 0] => self.closed = true,
                _ => {
                    return Err(NetError::Tls(
                        "unexpected fixture application record".into(),
                    ))
                }
            }
        }
        let count = buffer.len().min(self.pending.len());
        for slot in &mut buffer[..count] {
            *slot = self.pending.pop_front().unwrap();
        }
        Ok(count)
    }

    fn write_all(&mut self, buffer: &[u8]) -> Result<(), NetError> {
        for chunk in buffer.chunks(16384) {
            let mut record = self.outgoing.seal(23, chunk)?;
            if matches!(self.fault, Fault::RecordTag) {
                *record.payload.last_mut().unwrap() ^= 1;
            }
            self.socket.write_all(&record.payload)?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), NetError> {
        self.socket.flush()
    }
}

pub struct LoopbackTlsConnector {
    port: u16,
    roots: Vec<Vec<u8>>,
}

impl LoopbackTlsConnector {
    pub fn new(port: u16, roots: Vec<Vec<u8>>) -> Self {
        Self { port, roots }
    }
}

impl TlsConnector for LoopbackTlsConnector {
    fn connect_tls(
        &self,
        host: &str,
        port: u16,
        timeout: Duration,
    ) -> Result<Box<dyn Transport + Send>, NetError> {
        if !matches!(host.parse::<IpAddr>(), Ok(ip) if ip.is_loopback()) || port != self.port {
            return Err(NetError::Unsupported(
                "TLS fixture requires bound loopback endpoint",
            ));
        }
        let transport = TcpTransport::connect(host, port, timeout.min(Duration::from_secs(3)))?;
        Ok(Box::new(TlsTransport::handshake(
            Box::new(transport),
            "localhost",
            &self.roots,
        )?))
    }
}
