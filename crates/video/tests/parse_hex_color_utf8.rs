use liucast_video::ChromaKeyConfig;
use std::panic::{catch_unwind, AssertUnwindSafe};

#[test]
fn parse_hex_color_rejects_utf8_without_panicking() {
    for sample in ["€€", "a©aaa", "#€€aa"] {
        let result = catch_unwind(AssertUnwindSafe(|| {
            ChromaKeyConfig::parse_hex_color(sample)
        }));
        match result {
            Ok(value) => assert_eq!(
                value, None,
                "malformed UTF-8 hex {sample:?} must return None"
            ),
            Err(_) => panic!("parse_hex_color panicked on {sample:?}"),
        }
    }
}
