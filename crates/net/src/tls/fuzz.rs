//! Deterministic malformed-input corpus for the TLS 1.3 implementation.
//!
//! Every test feeds hostile or random bytes to a parser/verifier boundary and
//! asserts only that it returns instead of panicking, overflowing the stack or
//! hanging. The generator is a small LCG so failures reproduce on every host.

use super::aes_gcm::Aes128Gcm;
use super::der::{integer_u64, single_element, Reader};
use super::p256::verify_p256_sha256;
use super::protocol::{handshake_bytes, Cursor, HandshakeBuffer, MAX_HANDSHAKE_MESSAGE};
use super::record::{
    parse_wire_record, record_header, TrafficState, WireRecord, MAX_PLAINTEXT_RECORD,
    WIRE_HEADER_LEN,
};
use super::rsa::RsaPublicKey;
use super::x25519::x25519;
use super::x509::validate_server_certificate;

struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 16
    }

    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next() as u8).collect()
    }

    fn range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next() as usize) % upper
        }
    }
}

#[test]
fn wire_record_parser_rejects_hostile_headers() {
    // Short buffers wait for more data instead of panicking.
    for prefix in [vec![], vec![23], vec![23, 3, 3, 0]] {
        assert!(parse_wire_record(&prefix).unwrap().is_none());
    }
    // Wrong legacy version fails closed.
    assert!(parse_wire_record(&[22, 3, 1, 0, 1, 0]).is_err());
    // Length above the ciphertext cap fails closed without allocating.
    assert!(parse_wire_record(&[23, 3, 3, 0xff, 0xff]).is_err());
    // A header claiming more bytes than supplied waits for the rest.
    assert!(parse_wire_record(&[23, 3, 3, 0x00, 0x20, 1, 2, 3])
        .unwrap()
        .is_none());

    let mut rng = Lcg::new(0x5151_1234_abcd_0001);
    for _ in 0..2_000 {
        let len = rng.range(64);
        let data = rng.bytes(len);
        let _ = parse_wire_record(&data);
    }
}

#[test]
fn record_header_limits() {
    assert!(record_header(23, usize::from(u16::MAX)).is_ok());
    assert!(record_header(23, usize::from(u16::MAX) + 1).is_err());
    let header = record_header(23, 5).unwrap();
    assert_eq!(&header[..3], &[23, 3, 3]);
    assert_eq!(WIRE_HEADER_LEN, 5);
}

#[test]
fn traffic_state_rejects_tampering_and_oversized_plaintext() {
    let mut sender = TrafficState::new([0x33; 32]).unwrap();
    let sealed = sender.seal(23, b"payload").unwrap();
    let wire = WireRecord {
        content_type: 23,
        payload: sealed.payload[WIRE_HEADER_LEN..].to_vec(),
    };
    let mut receiver = TrafficState::new([0x33; 32]).unwrap();
    assert_eq!(receiver.open(&wire).unwrap(), (23, b"payload".to_vec()));

    // Wrong outer content type, truncated payload and bit flips fail closed.
    let mut wrong_type = TrafficState::new([0x33; 32]).unwrap();
    assert!(wrong_type
        .open(&WireRecord {
            content_type: 22,
            payload: wire.payload.clone(),
        })
        .is_err());
    let mut short = TrafficState::new([0x33; 32]).unwrap();
    assert!(short
        .open(&WireRecord {
            content_type: 23,
            payload: wire.payload[..16].to_vec(),
        })
        .is_err());
    let mut tampered = wire.payload.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0x80;
    let mut receiver = TrafficState::new([0x33; 32]).unwrap();
    assert!(receiver
        .open(&WireRecord {
            content_type: 23,
            payload: tampered,
        })
        .is_err());

    let mut sender = TrafficState::new([0x33; 32]).unwrap();
    assert!(sender
        .seal(23, &vec![0_u8; MAX_PLAINTEXT_RECORD + 1])
        .is_err());
    assert!(sender.seal(23, &vec![0_u8; MAX_PLAINTEXT_RECORD]).is_ok());

    let mut rng = Lcg::new(0x7777_0000_1111_2222);
    for _ in 0..200 {
        let len = rng.range(48);
        let payload = rng.bytes(len);
        let mut state = TrafficState::new([0x44; 32]).unwrap();
        let _ = state.open(&WireRecord {
            content_type: 23,
            payload,
        });
    }
}

#[test]
fn aes_gcm_edge_lengths_and_tampering() {
    let key = [0x5a; 16];
    let nonce = [0x0f; 12];
    let cipher = Aes128Gcm::new(&key);
    for len in [0_usize, 1, 15, 16, 17, 31, 32, 1000] {
        let plaintext: Vec<u8> = (0..len).map(|i| (i * 7) as u8).collect();
        let sealed = cipher.seal(&nonce, b"aad", &plaintext);
        assert_eq!(sealed.len(), len + 16);
        assert_eq!(
            cipher.open(&nonce, b"aad", &sealed).unwrap(),
            plaintext,
            "len {len}"
        );
        // Any truncation below the tag size fails.
        assert!(cipher
            .open(&nonce, b"aad", &sealed[..len.min(15)])
            .is_none());
        // Tampered ciphertext fails authentication.
        let mut broken = sealed;
        broken[0] ^= 1;
        assert!(cipher.open(&nonce, b"aad", &broken).is_none());
        // Wrong nonce fails.
        let mut other_nonce = nonce;
        other_nonce[0] ^= 1;
        let plaintext: Vec<u8> = (0..len).map(|i| (i * 7) as u8).collect();
        let sealed = cipher.seal(&nonce, b"aad", &plaintext);
        assert!(cipher.open(&other_nonce, b"aad", &sealed).is_none());
    }

    let mut rng = Lcg::new(0x2222_3333_4444_5555);
    for _ in 0..100 {
        let len = rng.range(128);
        let plaintext = rng.bytes(len);
        let sealed = cipher.seal(&nonce, &[], &plaintext);
        assert_eq!(cipher.open(&nonce, &[], &sealed).unwrap(), plaintext);
    }
}

#[test]
fn handshake_buffer_and_cursor_are_bounded() {
    let mut buffer = HandshakeBuffer::default();
    assert!(buffer.feed(&vec![0_u8; MAX_HANDSHAKE_MESSAGE + 5]).is_err());
    assert!(handshake_bytes(1, &vec![0_u8; MAX_HANDSHAKE_MESSAGE + 1]).is_err());

    // A hostile length prefix never allocates beyond the 256 KiB message cap.
    let mut oversized = HandshakeBuffer::default();
    oversized.feed(&[1, 0xff, 0xff, 0xff]).unwrap();
    assert!(oversized.next().is_err());

    let mut rng = Lcg::new(0x9999_aaaa_bbbb_cccc);
    for _ in 0..500 {
        let len = rng.range(64);
        let mut buffer = HandshakeBuffer::default();
        let data = rng.bytes(len);
        if buffer.feed(&data).is_ok() {
            loop {
                match buffer.next() {
                    Ok(Some(_)) => continue,
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
        }
    }

    // Cursor vectors with huge 24-bit lengths fail instead of allocating.
    let mut cursor = Cursor::new(&[0xff, 0xff, 0xff, 1, 2, 3]);
    assert!(cursor.vector(3).is_err());
    let mut cursor = Cursor::new(&[0xff, 0xff, 0xff]);
    assert_eq!(cursor.u24().unwrap(), 0x00ff_ffff);
    assert!(cursor.is_empty());
    let mut cursor = Cursor::new(&[]);
    assert!(cursor.u8().is_err());
    assert!(cursor.u16().is_err());
    assert!(cursor.u24().is_err());
    assert!(cursor.take(usize::MAX).is_err());
    assert!(cursor.vector(9).is_err());
}

#[test]
fn der_reader_survives_random_input() {
    let mut rng = Lcg::new(0xdead_0000_beef_1111);
    for _ in 0..2_000 {
        let len = rng.range(64);
        let data = rng.bytes(len);
        let mut reader = Reader::new(&data);
        while let Ok(element) = reader.read_any() {
            let _ = integer_u64(element);
        }
        let _ = single_element(&data, 0x30);
        let _ = single_element(&data, 0x02);
        let _ = single_element(&data, 0xa0);
    }
}

#[test]
fn elliptic_curve_verifiers_reject_garbage() {
    let mut rng = Lcg::new(0x0f0f_1e1e_2d2d_3c3c);
    for _ in 0..100 {
        let private = rng.bytes(32);
        let public = rng.bytes(32);
        let _ = x25519(
            private.as_slice().try_into().unwrap(),
            public.as_slice().try_into().unwrap(),
        );
    }

    let message = b"message";
    let garbage_key = vec![0xff; 65];
    let garbage_signature = rng.bytes(64);
    assert!(!verify_p256_sha256(
        message,
        &garbage_key,
        &garbage_signature
    ));
    for len in [0_usize, 1, 32, 64] {
        let key = vec![4_u8; len];
        assert!(!verify_p256_sha256(message, &key, &garbage_signature));
    }
    let mut wrong_prefix = vec![4_u8; 65];
    wrong_prefix[0] = 0;
    assert!(!verify_p256_sha256(
        message,
        &wrong_prefix,
        &garbage_signature
    ));
    for _ in 0..100 {
        let signature_len = rng.range(80);
        let key_len = rng.range(80);
        let signature = rng.bytes(signature_len);
        let key = rng.bytes(key_len);
        assert!(!verify_p256_sha256(message, &key, &signature));
    }
}

#[test]
fn rsa_verifier_rejects_malformed_keys_and_signatures() {
    // A syntactically valid 2048-bit key whose signature is random must fail
    // quickly and never panic inside the modular exponentiation.
    let mut modulus = vec![0_u8; 256];
    modulus[0] = 0x80;
    modulus[255] = 0x01;
    let key_small = RsaPublicKey {
        modulus: modulus.clone(),
        exponent: 3,
    };
    let key_fermat = RsaPublicKey {
        modulus: modulus.clone(),
        exponent: 65_537,
    };
    let mut rng = Lcg::new(0x1357_9bdf_2468_ace0);
    let mut signature = vec![0x11_u8; 256];
    signature[0] = 0x01;
    assert!(!key_small.verify_pkcs1_sha256(b"m", &signature));
    assert!(!key_small.verify_pss_sha256(b"m", &signature));
    assert!(!key_fermat.verify_pkcs1_sha256(b"m", &signature));
    assert!(!key_fermat.verify_pss_sha256(b"m", &signature));

    for _ in 0..20 {
        let mut random_signature = rng.bytes(256);
        random_signature[0] &= 0x7f;
        assert!(!key_fermat.verify_pkcs1_sha256(b"m", &random_signature));
        assert!(!key_small.verify_pkcs1_sha256(b"m", &random_signature));
    }

    // One full-width exponent exercises the worst-case loop once; it must
    // terminate cleanly.
    let key_max = RsaPublicKey {
        modulus,
        exponent: u32::MAX,
    };
    assert!(!key_max.verify_pkcs1_sha256(b"m", &signature));

    // Invalid key shapes: short modulus, even modulus, exponent < 3 or even.
    for (modulus, exponent) in [
        (vec![0x80, 0x01], 65_537_u32),
        (
            {
                let mut m = vec![0x80_u8; 256];
                m[255] = 0x02;
                m
            },
            65_537,
        ),
        (
            {
                let mut m = vec![0x80_u8; 256];
                m[255] = 0x01;
                m
            },
            1,
        ),
        (
            {
                let mut m = vec![0x80_u8; 256];
                m[255] = 0x01;
                m
            },
            4,
        ),
    ] {
        let key = RsaPublicKey { modulus, exponent };
        assert!(!key.verify_pkcs1_sha256(b"m", &signature));
        assert!(!key.verify_pss_sha256(b"m", &signature));
    }
}

#[test]
fn certificate_validation_rejects_random_chains() {
    let mut rng = Lcg::new(0x4242_4242_1234_5678);
    assert!(validate_server_certificate(&[], &[vec![0x30, 0]], "example.com").is_err());
    assert!(validate_server_certificate(&[&[0x30, 0]], &[], "example.com").is_err());
    let many: Vec<&[u8]> = vec![&[0x30, 0]; 9];
    let roots = vec![vec![0x30, 0]];
    assert!(validate_server_certificate(&many, &roots, "example.com").is_err());

    for _ in 0..200 {
        let leaf_len = rng.range(64);
        let root_len = rng.range(64);
        let leaf = rng.bytes(leaf_len);
        let root = rng.bytes(root_len);
        let chain_refs = [leaf.as_slice()];
        let roots = vec![root];
        let _ = validate_server_certificate(&chain_refs, &roots, "example.com");
        let _ = validate_server_certificate(&chain_refs, &roots, "");
        let _ = validate_server_certificate(&chain_refs, &roots, "www.example.com\x00evil.example");
        let _ = validate_server_certificate(&chain_refs, &roots, "a.b.c.d.example.com.");
    }
}
