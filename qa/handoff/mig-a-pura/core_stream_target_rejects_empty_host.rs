//! Copy into crates/core (owner: mig-a-pura).
//! Reproduction:
//!   cargo test --manifest-path qa/Cargo.toml --test core_edges stream_target_rejects_rtmp_url_without_host -- --nocapture
//! Expected: StreamTarget { server_url: "rtmp://", ... }.validate() is Err.
//! Actual: Ok(Rtmp).

use liucast_core::{StreamService, StreamTarget};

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
