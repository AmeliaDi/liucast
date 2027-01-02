//! Core geometry and stream-target validation. Failures go to mig-a-pura.

use liucast_core::{Rect, StreamService, StreamTarget};

#[test]
fn stream_target_rejects_rtmp_url_without_host() {
    let target = StreamTarget {
        service: StreamService::Custom,
        server_url: "rtmp://".into(),
        credential_id: "local".into(),
    };
    assert!(
        target.validate().is_err(),
        "rtmp:// with an empty host must be rejected"
    );
}

#[test]
fn rect_clamp_to_keeps_nan_inputs_from_producing_nan() {
    let clamped = Rect::new(f64::NAN, 0.0, 10.0, 10.0).clamp_to(Rect::new(0.0, 0.0, 100.0, 100.0));
    assert!(
        clamped.x.is_finite() && clamped.y.is_finite(),
        "clamp_to must not leak NaN coordinates, got {clamped:?}"
    );
}
