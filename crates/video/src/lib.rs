//! Deterministic video composition, color conversion and pixel filters.
//!
//! This crate is the video processing node layer of LiuCast: crop/scale,
//! premultiplied alpha blending, BT.709/BT.2020 limited/full range conversion,
//! ordered Bayer dithering and switchable subtle noise. Everything is pure
//! integer fixed point so the portable Rust reference and the SIMD kernels
//! (AVX2/SSE4.1 on x86_64, NEON on aarch64) are bit-identical on every target.
//!
//! Hot paths are accelerated behind runtime feature detection with a portable
//! fallback that is always compiled.

pub mod blend;
pub mod color;
pub mod composite;
mod cubic_table;
pub mod dither;
pub mod key;
pub mod lut;
pub mod nv12;
pub mod pixel;
pub mod scale;
pub mod simd;

pub use blend::{blend_layer_into, blend_pixel, blend_row, premultiply_into, premultiply_pixel};
pub use color::{
    ColorInfo, ColorMatrix, ColorRange, ColorSpace, TransferFunction, YuvCoefficients, YuvPixel,
};
pub use composite::{
    compose_dual, compose_nv12, compose_rgba, CompositeConfig, Compositor, DualComposite, Overlay,
};
pub use dither::{apply_effects_plane, BayerSize, NoiseConfig, PixelEffects};
pub use key::{
    apply_chroma_key, apply_luma_key, flatten_keyed_frame, premultiply_keyed_frame, solid_frame,
    ChromaKeyConfig, LumaKeyConfig,
};
pub use lut::{
    apply_lut_frame, apply_lut_frame_with_effects, parse_cube, Lut, Lut1d, Lut3d, LutCache,
    LutError, LutSpace,
};
pub use nv12::{nv12_layout, rgba_to_nv12, rgba_to_nv12_portable, Nv12Layout};
pub use pixel::{
    expand_padding_byte, p010_frame, p010_luma_samples, p010_to_nv12, p010_total_bytes,
    rgba_to_nv12_bt709, rgba_to_p010,
};
pub use scale::{
    plan_scale, scale_bicubic_into, scale_bilinear_into, scale_frame, scale_nearest_into,
    AxisTable, CropRect, FitMode, ScaleFilter, ScalePlan, VideoError,
};
pub use simd::{pixel_backend, PixelBackend};

/// Returns the crate version for capability reporting.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
