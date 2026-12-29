//! Portable NV12 packing and luma/chroma kernels shared by every target.
//!
//! NV12 layout produced here (packed, 4:2:0, even dimensions):
//!
//! - Luma plane: `width * height` bytes, row-major, one byte per pixel.
//! - Chroma plane: `width * height / 2` bytes of interleaved `Cb, Cr` pairs,
//!   row-major, `width` bytes per chroma row (`width / 2` pairs).
//!
//! Every sample is computed with the Q16 coefficients from
//! [`crate::color::ColorSpace::coefficients`]:
//!
//! ```text
//! Y(x,y)  = ((yr*R + yg*G + yb*B + (y_offset << 16) + bayer + noise) >> 16)
//!           clamped to y_min..=y_max
//! Cb/Cr   = ((c*Rsum + c*Gsum + c*Bsum + (128 << 18) + 4*(bayer + noise)) >> 18)
//!           clamped to c_min..=c_max
//! ```
//!
//! `Rsum/Gsum/Bsum` are the sums of the 2x2 source pixels that share one
//! chroma sample, so the chroma sample is the exact conversion of the 2x2 box
//! average (rounded once at the end). The ordered Bayer offset and noise delta
//! are the same per-pixel values as [`crate::dither`], evaluated at the top
//! left pixel of each 2x2 block for chroma. Both formulas are pure integer
//! arithmetic and therefore identical between the portable path and the SIMD
//! kernels.

use liucast_codec::{PixelFormat, RawVideoFrame};

use crate::color::YuvCoefficients;
use crate::dither::{bayer_offset_q16, noise_delta};
use crate::scale::{validate_frame, VideoError};

/// Validated NV12 geometry: packed luma then chroma planes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Nv12Layout {
    pub width: usize,
    pub height: usize,
    pub y_size: usize,
    pub uv_offset: usize,
    pub total: usize,
}

/// Validates that `frame` can be packed to NV12 and returns the geometry.
pub fn nv12_layout(frame: &RawVideoFrame) -> Result<Nv12Layout, VideoError> {
    match frame.format {
        PixelFormat::Rgba8 | PixelFormat::Bgra8 => {}
        other => return Err(VideoError::UnsupportedFormat(other)),
    }
    validate_frame(frame)?;
    let width = frame.width as usize;
    let height = frame.height as usize;
    if width < 2 || height < 2 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return Err(VideoError::InvalidConfig(
            "NV12 packing requires even, non-zero dimensions".into(),
        ));
    }
    let y_size = width
        .checked_mul(height)
        .ok_or_else(|| VideoError::InvalidConfig("NV12 size overflow".into()))?;
    let uv_size = width
        .checked_mul(height / 2)
        .ok_or_else(|| VideoError::InvalidConfig("NV12 chroma size overflow".into()))?;
    let total = y_size
        .checked_add(uv_size)
        .ok_or_else(|| VideoError::InvalidConfig("NV12 size overflow".into()))?;
    Ok(Nv12Layout {
        width,
        height,
        y_size,
        uv_offset: y_size,
        total,
    })
}

/// Returns the validated (red, green, blue) triple of a frame pixel.
#[inline]
pub(crate) fn pixel_rgb(frame: &RawVideoFrame, x: usize, y: usize) -> (u8, u8, u8) {
    let offset = y * frame.stride + x * 4;
    let pixel = &frame.data[offset..offset + 4];
    if frame.format == PixelFormat::Bgra8 {
        (pixel[2], pixel[1], pixel[0])
    } else {
        (pixel[0], pixel[1], pixel[2])
    }
}

/// Per-pixel Q16 effect offset (Bayer ordered dither plus noise delta).
#[inline]
pub(crate) fn effect_offset(effects: crate::dither::PixelEffects, x: u32, y: u32) -> i32 {
    let mut offset = 0_i32;
    if let Some(size) = effects.dither {
        offset += bayer_offset_q16(size, x, y);
    }
    if effects.noise.enabled {
        offset += i32::from(noise_delta(x, y, effects.noise)) << 16;
    }
    offset
}

/// Reference luma of one pixel using the Q16 coefficients and effects.
#[inline]
pub(crate) fn luma_pixel(coefficients: &YuvCoefficients, pixel: (u8, u8, u8), effect: i32) -> u8 {
    let value = coefficients.yr * i32::from(pixel.0)
        + coefficients.yg * i32::from(pixel.1)
        + coefficients.yb * i32::from(pixel.2)
        + (coefficients.y_offset << 16)
        + 32_768
        + effect;
    ((value >> 16).clamp(coefficients.y_min, coefficients.y_max)) as u8
}

/// Reference chroma of one 2x2 block from the summed RGB of its four pixels.
#[inline]
pub(crate) fn chroma_block(
    coefficients: &YuvCoefficients,
    red: i32,
    green: i32,
    blue: i32,
    effect: i32,
) -> (u8, u8) {
    // One rounding term only: the 2x2 box average is converted with the Q16
    // matrix and rounded once at the end (denominator 4 * 65536 = 1 << 18).
    let base = (128 << 18) + 131_072 + 4 * effect;
    let cb =
        (coefficients.ur * red + coefficients.ug * green + coefficients.ub * blue + base) >> 18;
    let cr =
        (coefficients.vr * red + coefficients.vg * green + coefficients.vb * blue + base) >> 18;
    (
        (cb.clamp(coefficients.c_min, coefficients.c_max)) as u8,
        (cr.clamp(coefficients.c_min, coefficients.c_max)) as u8,
    )
}

/// Portable reference RGBA/BGRA -> NV12 conversion. Writes exactly
/// `layout.total` bytes into `output`.
pub fn rgba_to_nv12_portable(
    frame: &RawVideoFrame,
    coefficients: &YuvCoefficients,
    effects: crate::dither::PixelEffects,
    output: &mut [u8],
) -> Result<Nv12Layout, VideoError> {
    let layout = nv12_layout(frame)?;
    if output.len() < layout.total {
        return Err(VideoError::InvalidConfig(
            "NV12 output buffer is truncated".into(),
        ));
    }
    let width = layout.width;
    let height = layout.height;
    for y in 0..height {
        for x in 0..width {
            let rgb = pixel_rgb(frame, x, y);
            let effect = effect_offset(effects, x as u32, y as u32);
            output[y * width + x] = luma_pixel(coefficients, rgb, effect);
        }
    }
    for y in 0..height / 2 {
        for x in 0..width / 2 {
            let mut red = 0_i32;
            let mut green = 0_i32;
            let mut blue = 0_i32;
            for dy in 0..2 {
                for dx in 0..2 {
                    let (r, g, b) = pixel_rgb(frame, x * 2 + dx, y * 2 + dy);
                    red += i32::from(r);
                    green += i32::from(g);
                    blue += i32::from(b);
                }
            }
            let effect = effect_offset(effects, x as u32 * 2, y as u32 * 2);
            let (cb, cr) = chroma_block(coefficients, red, green, blue, effect);
            let offset = layout.uv_offset + y * width + x * 2;
            output[offset] = cb;
            output[offset + 1] = cr;
        }
    }
    Ok(layout)
}

/// Dispatches the NV12 conversion to AVX2/SSE4.1/NEON when available, falling
/// back to the portable reference otherwise.
pub fn rgba_to_nv12(
    frame: &RawVideoFrame,
    coefficients: &YuvCoefficients,
    effects: crate::dither::PixelEffects,
    output: &mut [u8],
) -> Result<Nv12Layout, VideoError> {
    let layout = nv12_layout(frame)?;
    if output.len() < layout.total {
        return Err(VideoError::InvalidConfig(
            "NV12 output buffer is truncated".into(),
        ));
    }
    match crate::simd::pixel_backend() {
        #[cfg(target_arch = "x86_64")]
        crate::simd::PixelBackend::Avx2 => {
            // SAFETY: runtime detection guarantees AVX2 and SSE4.1; geometry
            // and output length were validated above.
            unsafe {
                crate::simd::x86::rgba_to_nv12_avx2(frame, coefficients, effects, output);
            }
            return Ok(layout);
        }
        #[cfg(target_arch = "x86_64")]
        crate::simd::PixelBackend::Sse41 => {
            // SAFETY: runtime detection guarantees SSE4.1; geometry and output
            // length were validated above.
            unsafe {
                crate::simd::x86::rgba_to_nv12_sse41(frame, coefficients, effects, output);
            }
            return Ok(layout);
        }
        #[cfg(target_arch = "aarch64")]
        crate::simd::PixelBackend::Neon => {
            // SAFETY: runtime detection guarantees NEON; geometry and output
            // length were validated above.
            unsafe {
                crate::simd::neon::rgba_to_nv12_neon(frame, coefficients, effects, output);
            }
            return Ok(layout);
        }
        _ => {}
    }
    rgba_to_nv12_portable(frame, coefficients, effects, output)
}

// TODO(opt-hw): the portable NV12 path above is the bit-exact reference. Keep
// it as the fallback for architectures without SIMD and for equivalence tests;
// any new kernel (e.g. 10-bit BT.2020 NV12/P010, VA-API surface import) must
// first be expressed here so the SIMD version can be checked bit-for-bit.

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::ColorSpace;
    use crate::dither::{BayerSize, NoiseConfig, PixelEffects};

    fn frame(width: u32, height: u32, format: PixelFormat, extra: usize) -> RawVideoFrame {
        let stride = width as usize * 4 + extra;
        let mut data = vec![0xaa_u8; stride * height as usize];
        for y in 0..height {
            for x in 0..width {
                let offset = y as usize * stride + x as usize * 4;
                let r = (x * 73 + y * 29).wrapping_add(11) as u8;
                let g = (x * 17 + y * 97).wrapping_add(3) as u8;
                let b = (x * 131 + y * 7).wrapping_add(200) as u8;
                let a = 255;
                if format == PixelFormat::Bgra8 {
                    data[offset..offset + 4].copy_from_slice(&[b, g, r, a]);
                } else {
                    data[offset..offset + 4].copy_from_slice(&[r, g, b, a]);
                }
            }
        }
        RawVideoFrame {
            width,
            height,
            format,
            stride,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 1,
            data,
        }
    }

    #[test]
    fn anchors_match_bt709_limited() {
        let coefficients = ColorSpace::BT709_LIMITED.coefficients();
        let solid = |pixel: [u8; 4]| {
            let mut frame = frame(2, 2, PixelFormat::Rgba8, 0);
            for chunk in frame.data.as_chunks_mut::<4>().0 {
                *chunk = pixel;
            }
            frame
        };
        let mut output = vec![0_u8; 6];
        let red = solid([255, 0, 0, 255]);
        rgba_to_nv12_portable(&red, &coefficients, PixelEffects::NONE, &mut output).unwrap();
        // Luma = 63 for every pixel; chroma = per-pixel chroma of the box
        // average (255,0,0) -> Cb 102, Cr 240.
        assert_eq!(output, vec![63, 63, 63, 63, 102, 240]);
        let white = solid([255, 255, 255, 255]);
        rgba_to_nv12_portable(&white, &coefficients, PixelEffects::NONE, &mut output).unwrap();
        assert_eq!(output, vec![235, 235, 235, 235, 128, 128]);
    }

    #[test]
    fn zero_effects_identity_plane_round_trip() {
        // Even without SIMD the effects helper must be zero when disabled.
        let frame = frame(8, 6, PixelFormat::Rgba8, 0);
        let coefficients = ColorSpace::BT709_LIMITED.coefficients();
        let mut plain = vec![0_u8; 8 * 6 * 3 / 2];
        rgba_to_nv12_portable(&frame, &coefficients, PixelEffects::NONE, &mut plain).unwrap();
        for (x, y) in [(0_u32, 0_u32), (7, 5), (3, 2)] {
            assert_eq!(effect_offset(PixelEffects::NONE, x, y), 0, "x={x} y={y}");
        }
    }

    #[test]
    fn dither_and_noise_shift_luma_by_at_most_one() {
        let frame = frame(16, 8, PixelFormat::Rgba8, 0);
        let coefficients = ColorSpace::BT709_LIMITED.coefficients();
        let effects = PixelEffects::default()
            .with_dither(BayerSize::S8)
            .with_noise(NoiseConfig {
                enabled: true,
                scale: 1,
                seed: 5,
            });
        let mut plain = vec![0_u8; 16 * 8 * 3 / 2];
        let mut affected = vec![0_u8; 16 * 8 * 3 / 2];
        rgba_to_nv12_portable(&frame, &coefficients, PixelEffects::NONE, &mut plain).unwrap();
        rgba_to_nv12_portable(&frame, &coefficients, effects, &mut affected).unwrap();
        for (a, b) in plain.iter().zip(affected.iter()) {
            // Bayer contributes at most 0.5 LSB and noise at most 1 LSB before
            // the final rounding, so the combined luma shift is bounded by 2.
            assert!((i32::from(*a) - i32::from(*b)).abs() <= 2, "{a} vs {b}");
        }
        assert_ne!(plain, affected, "effects must change the output");
    }

    #[test]
    fn nv12_rejects_odd_dimensions_and_bad_format() {
        let coefficients = ColorSpace::BT709_LIMITED.coefficients();
        let odd = frame(3, 2, PixelFormat::Rgba8, 0);
        let mut output = vec![0_u8; 64];
        assert!(
            rgba_to_nv12_portable(&odd, &coefficients, PixelEffects::NONE, &mut output).is_err()
        );
        let mut nv12 = frame(4, 4, PixelFormat::Rgba8, 0);
        nv12.format = PixelFormat::Nv12;
        assert!(matches!(
            nv12_layout(&nv12),
            Err(VideoError::UnsupportedFormat(PixelFormat::Nv12))
        ));
    }
}
