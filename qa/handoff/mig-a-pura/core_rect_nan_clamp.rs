//! Copy into crates/core (owner: mig-a-pura).
//! Reproduction:
//!   cargo test --manifest-path qa/Cargo.toml --test core_edges rect_clamp_to_keeps_nan_inputs_from_producing_nan -- --nocapture
//! Expected: clamp_to yields finite coordinates or a documented rejection.
//! Actual: x remains NaN.

use liucast_core::Rect;

#[test]
fn rect_clamp_to_keeps_nan_inputs_from_producing_nan() {
    let clamped = Rect::new(f64::NAN, 0.0, 10.0, 10.0).clamp_to(Rect::new(0.0, 0.0, 100.0, 100.0));
    assert!(
        clamped.x.is_finite() && clamped.y.is_finite(),
        "clamp_to must not leak NaN coordinates, got {clamped:?}"
    );
}
