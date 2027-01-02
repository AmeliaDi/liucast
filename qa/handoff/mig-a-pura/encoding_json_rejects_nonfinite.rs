//! Copy into crates/encoding (owner: mig-a-pura).
//! Reproduction:
//!   cargo test --manifest-path qa/Cargo.toml --test encoding_edges parse_json_rejects_non_finite_overflow -- --nocapture
//! Expected: parse_json("1e999") returns Err.
//! Actual: Ok(Number(inf)).

use liucast_encoding::parse_json;

#[test]
fn parse_json_rejects_non_finite_overflow() {
    let parsed = parse_json("1e999");
    assert!(
        parsed.is_err(),
        "JSON numbers that overflow f64 must be rejected, got {parsed:?}"
    );
}
