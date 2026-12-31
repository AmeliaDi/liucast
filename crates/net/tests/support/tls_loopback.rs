use super::TlsTransport;
use crate::tls::test_support::{accept_tls, loopback_identity, Fault, LoopbackIdentity};
use crate::{NetError, TcpTransport, Transport};
use std::net::{Ipv4Addr, TcpListener};
use std::thread;
use std::time::Duration;

fn serve(
    listener: TcpListener,
    identity: LoopbackIdentity,
    fault: Fault,
    expected: Vec<u8>,
) -> Result<(), NetError> {
    let mut socket = accept_tls(listener, identity, fault)?;
    let mut received = Vec::new();
    let mut buffer = [0; 3000];
    while received.len() < expected.len() {
        let count = socket.read(&mut buffer)?;
        assert!(count > 0, "fixture client closed before payload");
        received.extend_from_slice(&buffer[..count]);
    }
    socket.assert_encrypted(&expected[..64]);
    assert!(
        received == expected,
        "decrypted application payload differs"
    );
    for bytes in received.chunks(7000) {
        socket.write_all(bytes)?;
    }
    socket.close_notify()?;
    Ok(())
}

fn start(
    identity: LoopbackIdentity,
    fault: Fault,
    expected: Vec<u8>,
) -> (TcpTransport, thread::JoinHandle<Result<(), NetError>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || serve(listener, identity, fault, expected));
    let transport = TcpTransport::connect("127.0.0.1", port, Duration::from_secs(3)).unwrap();
    (transport, server)
}

#[test]
fn trusted_loopback_authenticates_finished_and_exchanges_encrypted_records() {
    let identity = loopback_identity(11);
    let roots = vec![identity.root.clone()];
    let payload: Vec<u8> = (0..22000).map(|index| (index % 251) as u8).collect();
    let (transport, server) = start(identity, Fault::None, payload.clone());
    let mut client = TlsTransport::handshake(Box::new(transport), "localhost", &roots).unwrap();
    client.write_all(&payload).unwrap();
    client.flush().unwrap();
    let mut received = Vec::new();
    let mut buffer = [0; 3000];
    loop {
        let count = client.read(&mut buffer).unwrap();
        if count == 0 {
            break;
        }
        received.extend_from_slice(&buffer[..count]);
    }
    assert!(received == payload);
    assert!(client.peer_closed);
    server.join().unwrap().unwrap();
}

#[test]
fn local_untrusted_root_and_wrong_hostname_reject_before_application_data() {
    for (trust, host) in [(0, "localhost"), (1, "localhost"), (2, "wrong.example")] {
        let identity = loopback_identity(11);
        let roots = match trust {
            0 => Vec::new(),
            1 => vec![loopback_identity(12).root],
            _ => vec![identity.root.clone()],
        };
        let (transport, server) = start(identity, Fault::None, vec![7; 128]);
        let result = TlsTransport::handshake(Box::new(transport), host, &roots);
        assert!(
            matches!(result, Err(NetError::Tls(ref message)) if message.contains("certificate validation failed"))
        );
        assert!(server.join().unwrap().is_err());
    }
}

#[test]
fn local_bad_certificate_verify_and_finished_are_rejected() {
    for (fault, reason) in [
        (Fault::Signature, "CertificateVerify signature"),
        (Fault::Finished, "Finished transcript"),
    ] {
        let identity = loopback_identity(11);
        let roots = vec![identity.root.clone()];
        let (transport, server) = start(identity, fault, vec![7; 128]);
        let result = TlsTransport::handshake(Box::new(transport), "localhost", &roots);
        assert!(matches!(result, Err(NetError::Tls(ref message)) if message.contains(reason)));
        assert!(server.join().unwrap().is_err());
    }
}

#[test]
fn local_corrupted_application_tag_never_returns_plaintext() {
    let identity = loopback_identity(11);
    let roots = vec![identity.root.clone()];
    let (transport, server) = start(identity, Fault::RecordTag, vec![7; 128]);
    let mut client = TlsTransport::handshake(Box::new(transport), "localhost", &roots).unwrap();
    client.write_all(&[7; 128]).unwrap();
    let mut output = [0xa5; 256];
    assert!(
        matches!(client.read(&mut output), Err(NetError::Tls(ref message)) if message.contains("AEAD authentication failed"))
    );
    assert_eq!(output, [0xa5; 256]);
    server.join().unwrap().unwrap();
}
