//! Minimal fail-closed TLS 1.3 client implemented with Rust `std` only.
//!
//! Scope:
//! - handshake: X25519 key exchange, AES-128-GCM-SHA256, SHA-256/HMAC/HKDF,
//!   EncryptedExtensions, Certificate, CertificateVerify and Finished transcript
//!   verification, post-handshake KeyUpdate and bounded NewSessionTicket discard;
//! - certificates: DER X.509 v3, Linux PEM trust bundles and the Windows ROOT
//!   certificate store, validity window,
//!   CA BasicConstraints/path length, key usage, server EKU, strict SAN hostname
//!   or IP matching, ECDSA P-256 and RSA PKCS#1/PSS SHA-256 signatures;
//! - records: encrypted TLSInnerPlaintext, sequence-number nonces, bounded
//!   records/messages and explicit close_notify handling;
//! - failures: any unsupported version, group, cipher, signature, extension,
//!   malformed length, bad MAC/signature, expired/untrusted certificate or
//!   missing trust store returns `NetError::Tls` or `NetError::Unsupported`.
//!   Callers never fall back to TCP plaintext. TLS 1.2, HelloRetryRequest,
//!   PSK/resumption, 0-RTT, post-quantum groups, revocation lookup and system
//!   trust roots on platforms other than Linux/Windows are deliberately
//!   unsupported and fail closed.

mod aes_gcm;
mod client;
mod crypto;
mod der;
#[cfg(test)]
mod fuzz;
mod p256;
mod protocol;
mod random;
mod record;
mod rsa;
mod trust;
mod x25519;
mod x509;

#[cfg(any(test, feature = "test-support"))]
#[path = "../../tests/support/tls_server.rs"]
pub mod test_support;

pub use client::{SystemTls, TlsTransport};
pub(crate) use random::fill_random;
