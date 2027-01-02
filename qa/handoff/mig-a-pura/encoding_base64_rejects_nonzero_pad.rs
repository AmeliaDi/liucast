//! Copy into crates/encoding (owner: mig-a-pura).
//! Reproduction:
//!   cargo test --manifest-path qa/Cargo.toml --test encoding_edges base64_decode_rejects_nonzero_padding_bits -- --nocapture
//! Expected: base64_decode("Zh==") returns Err (non-canonical pad bits).
//! Actual: Ok([102]).

use liucast_encoding::base64_decode;

#[test]
fn base64_decode_rejects_nonzero_padding_bits() {
    assert!(
        base64_decode("Zh==").is_err(),
        "non-canonical base64 pad bits must be rejected"
    );
}
