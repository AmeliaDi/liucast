use super::*;
use crate::tls::p256::{p256_public_key_for_test, sign_p256_sha256_for_test};

pub(crate) struct CertSpec<'a> {
    pub(crate) public_key: &'a [u8; 65],
    pub(crate) signing_key: &'a [u8; 32],
    pub(crate) nonce: &'a [u8; 32],
    pub(crate) ca: bool,
    pub(crate) path_length: Option<u8>,
    pub(crate) dns_name: Option<&'a str>,
    pub(crate) eku_oid: Option<&'a [u8]>,
    pub(crate) not_before: &'a str,
    pub(crate) not_after: &'a str,
}

impl<'a> CertSpec<'a> {
    pub(crate) fn new(
        public_key: &'a [u8; 65],
        signing_key: &'a [u8; 32],
        nonce: &'a [u8; 32],
    ) -> Self {
        Self {
            public_key,
            signing_key,
            nonce,
            ca: false,
            path_length: None,
            dns_name: Some("example.com"),
            eku_oid: Some(OID_SERVER_AUTH),
            not_before: "20000101000000Z",
            not_after: "99991231235959Z",
        }
    }
}

fn element(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut output = vec![tag];
    if content.len() < 128 {
        output.push(content.len() as u8);
    } else if content.len() <= 255 {
        output.extend_from_slice(&[0x81, content.len() as u8]);
    } else {
        output.push(0x82);
        output.extend_from_slice(&(content.len() as u16).to_be_bytes());
    }
    output.extend_from_slice(content);
    output
}

fn sequence(elements: &[Vec<u8>]) -> Vec<u8> {
    element(0x30, &elements.concat())
}

fn positive_der_integer(bytes: &[u8]) -> Vec<u8> {
    let mut bytes = bytes;
    while bytes.len() > 1 && bytes[0] == 0 && bytes[1] & 0x80 == 0 {
        bytes = &bytes[1..];
    }
    let padded;
    let bytes = if bytes[0] & 0x80 != 0 {
        padded = [vec![0], bytes.to_vec()].concat();
        &padded
    } else {
        bytes
    };
    element(2, bytes)
}

fn signature_algorithm() -> Vec<u8> {
    sequence(&[element(6, OID_ECDSA_SHA256)])
}
fn extension(oid: &[u8], value: Vec<u8>) -> Vec<u8> {
    sequence(&[element(6, oid), element(1, &[0xff]), element(4, &value)])
}

pub(crate) fn certificate(spec: CertSpec<'_>) -> Vec<u8> {
    let algorithm = sequence(&[element(6, OID_EC_PUBLIC_KEY), element(6, OID_P256)]);
    let mut bits = vec![0];
    bits.extend_from_slice(spec.public_key);
    let public_key = sequence(&[algorithm, element(3, &bits)]);
    let validity = sequence(&[
        element(0x18, spec.not_before.as_bytes()),
        element(0x18, spec.not_after.as_bytes()),
    ]);
    let mut constraints = Vec::new();
    if spec.ca {
        constraints.push(element(1, &[0xff]));
    }
    if let Some(limit) = spec.path_length {
        constraints.push(element(2, &[limit]));
    }
    let mut extensions = vec![extension(OID_BASIC_CONSTRAINTS, sequence(&constraints))];
    let usage = if spec.ca { 0x04 } else { 0x80 };
    extensions.push(extension(OID_KEY_USAGE, element(3, &[0, usage])));
    if let Some(oid) = spec.eku_oid {
        extensions.push(extension(
            OID_EXTENDED_KEY_USAGE,
            sequence(&[element(6, oid)]),
        ));
    }
    if let Some(host) = spec.dns_name {
        extensions.push(extension(
            OID_SUBJECT_ALT_NAME,
            sequence(&[element(0x82, host.as_bytes())]),
        ));
    }
    let tbs = sequence(&[
        element(0xa0, &element(2, &[2])),
        element(2, &[1]),
        signature_algorithm(),
        sequence(&[]),
        validity,
        sequence(&[]),
        public_key,
        element(0xa3, &sequence(&extensions)),
    ]);
    let signature = sign_der_for_test(&tbs, spec.signing_key, spec.nonce);
    let mut bits = vec![0];
    bits.extend_from_slice(&signature);
    sequence(&[tbs, signature_algorithm(), element(3, &bits)])
}

pub(crate) fn sign_der_for_test(message: &[u8], key: &[u8; 32], nonce: &[u8; 32]) -> Vec<u8> {
    let raw = sign_p256_sha256_for_test(message, key, nonce);
    sequence(&[
        positive_der_integer(&raw[..32]),
        positive_der_integer(&raw[32..]),
    ])
}

pub struct LoopbackIdentity {
    pub(crate) chain: Vec<Vec<u8>>,
    pub root: Vec<u8>,
    pub(crate) signing_key: [u8; 32],
}

pub fn loopback_identity(root_byte: u8) -> LoopbackIdentity {
    assert!(
        (1..=127).contains(&root_byte),
        "fixture root byte out of range"
    );
    let root_key = [root_byte; 32];
    let signing_key = [33; 32];
    let root_public = p256_public_key_for_test(&root_key);
    let leaf_public = p256_public_key_for_test(&signing_key);
    let mut root_spec = CertSpec::new(&root_public, &root_key, &[101; 32]);
    root_spec.ca = true;
    root_spec.path_length = Some(0);
    root_spec.dns_name = None;
    root_spec.eku_oid = None;
    let root = certificate(root_spec);
    let mut leaf_spec = CertSpec::new(&leaf_public, &root_key, &[103; 32]);
    leaf_spec.dns_name = Some("localhost");
    let leaf = certificate(leaf_spec);
    LoopbackIdentity {
        chain: vec![leaf, root.clone()],
        root,
        signing_key,
    }
}
