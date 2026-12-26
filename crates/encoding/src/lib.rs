#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod base64;
pub mod binary;
pub mod json;
pub mod url;

pub use base64::{base64_decode, base64_encode};
pub use binary::{ByteReader, ByteWriter, EncodingError};
pub use json::{parse_json, to_json, JsonValue};
pub use url::{percent_decode, percent_encode};
