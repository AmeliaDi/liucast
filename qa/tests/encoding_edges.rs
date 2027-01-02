//! Encoding edge cases. These assertions describe the intended contract.
//! Failures are handed to mig-a-pura.

use liucast_encoding::{base64_decode, parse_json, to_json, JsonValue};

#[test]
fn parse_json_rejects_non_finite_overflow() {
    let parsed = parse_json("1e999");
    assert!(
        parsed.is_err(),
        "JSON numbers that overflow f64 must be rejected, got {parsed:?}"
    );
}

#[test]
fn parse_json_roundtrip_rejects_non_finite_numbers() {
    if let Ok(value) = parse_json("1e999") {
        assert!(
            to_json(&value).is_err() || matches!(value, JsonValue::Number(n) if n.is_finite()),
            "accepted non-finite JSON must not survive a serialize round-trip: {value:?}"
        );
        panic!("parse_json accepted overflowed number {value:?}");
    }
}

#[test]
fn base64_decode_rejects_nonzero_padding_bits() {
    // RFC 4648: leftover pad bits should be zero. `Zg==` is canonical for `f`.
    // `Zh==` carries non-zero pad bits and currently decodes as `f`.
    assert!(
        base64_decode("Zh==").is_err(),
        "non-canonical base64 pad bits must be rejected"
    );
}
