//! Copy into crates/video (owner: mig-b-media).
//! Reproduction:
//!   cargo run -q -p liucast-app -- record-live --video-source synthetic --audio-capture synthetic --duration-ms 200 --chroma-key '€€'
//!   cargo test --manifest-path qa/Cargo.toml --test video_edges parse_hex_color_rejects_utf8_without_panicking -- --nocapture
//! Expected: parse_hex_color returns None; CLI exits with a usage error.
//! Actual: panic at crates/video/src/key.rs:92, process exit 101.

use liucast_video::ChromaKeyConfig;
use std::panic::{catch_unwind, AssertUnwindSafe};

#[test]
fn parse_hex_color_rejects_utf8_without_panicking() {
    for sample in ["€€", "a©aaa", "#€€aa"] {
        let result = catch_unwind(AssertUnwindSafe(|| ChromaKeyConfig::parse_hex_color(sample)));
        match result {
            Ok(value) => assert_eq!(
                value, None,
                "malformed UTF-8 hex {sample:?} must return None"
            ),
            Err(_) => panic!("parse_hex_color panicked on {sample:?}"),
        }
    }
}
