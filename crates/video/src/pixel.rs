//! Explicit pixel-format conversions declared by the graph layer.
//!
//! The compositor works on the packed 4-byte RGBA family (`Rgba8`, `Bgra8`,
//! `Bgrx8`, `Rgbx8`) and packs to 8-bit `NV12`. This module holds every
//! conversion that crosses those families so `liucast-graph` can declare each
//! edge explicitly (no implicit format coercion anywhere):
//!
//! - `BGRX8`/`RGBX8` -> `BGRA8`/`RGBA8`: fills the padding byte with opaque 255.
//! - `RGBA/BGRA/BGRX/RGBX` -> `NV12`: 8-bit 4:2:0 packing (delegates to
//!   [`crate::nv12`] with BT.709 studio range).
//! - `RGBA/BGRA/BGRX/RGBX` -> `P010`: 10-bit 4:2:0 semi-planar (`u16` LE
//!   samples whose top 10 bits carry the studio-range value, `v10 = v8 << 2`).
//! - `P010` -> `NV12`: top-8-bit truncation back to 8-bit semi-planar.
//!
//! The P010 path is a declared container/canvas format: the host VA-API upload
//! path is 8-bit NV12 only, so encoders must convert P010 -> NV12 first and the
//! CLI rejects 10-bit encoding honestly (see `record-live`).
//!
//! TODO(opt-hw): add AVX2/NEON kernels for `rgba_to_p010` and `p010_to_nv12`
//! (they are scalar fixed point today), and a DMA-BUF/zero-copy P010 path once
//! the encoder supports 10-bit surfaces.

use liucast_codec::{PixelFormat, RawVideoFrame};

use crate::color::ColorSpace;
use crate::scale::{ensure_rgba, validate_frame, VideoError};

/// Width of the 10-bit studio-range luma plane for a `width x height` P010
/// frame in little-endian `u16` samples.
pub fn p010_luma_samples(width: u32, height: u32) -> Option<usize> {
    (width as usize).checked_mul(height as usize)
}

/// Total byte length of a packed P010 frame (`1.5 * width * height * 2`).
pub fn p010_total_bytes(width: u32, height: u32) -> Option<usize> {
    let samples = p010_luma_samples(width, height)?;
    samples.checked_mul(3)
}

/// Validates the P010 geometry used by this module: even, non-zero dimensions,
/// `stride >= width * 2`, and luma + chroma planes present in `frame.data`.
fn validate_p010(frame: &RawVideoFrame) -> Result<(usize, usize, usize), VideoError> {
    if frame.format != PixelFormat::P010 {
        return Err(VideoError::UnsupportedFormat(frame.format));
    }
    let width = frame.width as usize;
    let height = frame.height as usize;
    if width < 2 || height < 2 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return Err(VideoError::InvalidFrame(
            "P010 requires even, non-zero dimensions",
        ));
    }
    let row_bytes = width * 2;
    if frame.stride < row_bytes {
        return Err(VideoError::InvalidFrame("P010 stride is too small"));
    }
    let luma = frame
        .stride
        .checked_mul(height)
        .ok_or(VideoError::InvalidFrame("P010 luma size overflow"))?;
    let chroma = frame
        .stride
        .checked_mul(height / 2)
        .ok_or(VideoError::InvalidFrame("P010 chroma size overflow"))?;
    let total = luma
        .checked_add(chroma)
        .ok_or(VideoError::InvalidFrame("P010 buffer size overflow"))?;
    if frame.data.len() < total {
        return Err(VideoError::InvalidFrame("P010 buffer is truncated"));
    }
    Ok((width, height, luma))
}

/// Expands `BGRX8`/`RGBX8` to the matching 4-channel alpha layout
/// (`BGRX8 -> BGRA8`, `RGBX8 -> RGBA8`) writing opaque 255 in the 4th byte.
pub fn expand_padding_byte(frame: &RawVideoFrame) -> Result<RawVideoFrame, VideoError> {
    ensure_rgba(frame)?;
    validate_frame(frame)?;
    let target = if frame.format == PixelFormat::Bgrx8 {
        PixelFormat::Bgra8
    } else if frame.format == PixelFormat::Rgbx8 {
        PixelFormat::Rgba8
    } else {
        return Err(VideoError::UnsupportedFormat(frame.format));
    };
    let row_bytes = frame.width as usize * 4;
    let mut data = Vec::with_capacity(frame.stride * frame.height as usize);
    data.resize(frame.data.len(), 0);
    data.copy_from_slice(&frame.data);
    for y in 0..frame.height as usize {
        let start = y * frame.stride;
        for pixel in data[start..start + row_bytes].as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }
    Ok(RawVideoFrame {
        width: frame.width,
        height: frame.height,
        format: target,
        stride: frame.stride,
        pts: frame.pts,
        dts: frame.dts,
        timebase_num: frame.timebase_num,
        timebase_den: frame.timebase_den,
        data,
    })
}

/// Converts a packed 4-byte frame to 8-bit NV12 (BT.709 studio range, no
/// effects). Equivalent to [`crate::rgba_to_nv12`] with `PixelEffects::NONE`.
pub fn rgba_to_nv12_bt709(frame: &RawVideoFrame) -> Result<Vec<u8>, VideoError> {
    ensure_rgba(frame)?;
    validate_frame(frame)?;
    let coefficients = ColorSpace::BT709_LIMITED.coefficients();
    let layout = crate::nv12::nv12_layout(frame)?;
    let mut output = vec![0_u8; layout.total];
    crate::nv12::rgba_to_nv12(
        frame,
        &coefficients,
        crate::dither::PixelEffects::NONE,
        &mut output,
    )?;
    Ok(output)
}

/// Converts a packed 4-byte frame to 10-bit P010 (BT.709 studio range).
///
/// Every 8-bit sample `v8` maps to `v10 = v8 << 2` (exact 8-to-10 bit
/// replication, preserving the full 8-bit code value in the top 10 bits) and
/// is stored as a little-endian `u16` in the top 10 bits of the sample:
/// `sample = v10 << 6`. Luma plane: `width * 2` bytes per row; chroma plane:
/// interleaved `Cb, Cr` `u16` pairs, `width * 2` bytes per row, `height / 2`
/// rows.
///
/// The chroma sample is the exact BT.709 conversion of the 2x2 box average
/// (same `(sum + rounding) >> 18` formula as the 8-bit NV12 path).
pub fn rgba_to_p010(
    frame: &RawVideoFrame,
    space: ColorSpace,
) -> Result<(u32, u32, Vec<u8>), VideoError> {
    ensure_rgba(frame)?;
    validate_frame(frame)?;
    let width = frame.width as usize;
    let height = frame.height as usize;
    if width < 2 || height < 2 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return Err(VideoError::InvalidConfig(
            "P010 packing requires even, non-zero dimensions".into(),
        ));
    }
    let coefficients = space.coefficients();
    let stride = width * 2;
    let luma_bytes = stride * height;
    let total = luma_bytes + stride * (height / 2);
    let mut data = vec![0_u8; total];
    let blue_first = frame.format.is_blue_first();
    let rgb_at = |x: usize, y: usize| -> (u8, u8, u8) {
        let offset = y * frame.stride + x * 4;
        let pixel = &frame.data[offset..offset + 4];
        if blue_first {
            (pixel[2], pixel[1], pixel[0])
        } else {
            (pixel[0], pixel[1], pixel[2])
        }
    };
    for y in 0..height {
        for x in 0..width {
            let (red, green, blue) = rgb_at(x, y);
            let luma = coefficients.rgb_to_luma(red, green, blue) as u16;
            let value = (luma << 2) << 6;
            let offset = y * stride + x * 2;
            data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        }
    }
    for y in 0..height / 2 {
        for x in 0..width / 2 {
            let mut red = 0_i32;
            let mut green = 0_i32;
            let mut blue = 0_i32;
            for dy in 0..2 {
                for dx in 0..2 {
                    let (r, g, b) = rgb_at(x * 2 + dx, y * 2 + dy);
                    red += i32::from(r);
                    green += i32::from(g);
                    blue += i32::from(b);
                }
            }
            let base = (128 << 18) + 131_072;
            let cb =
                ((coefficients.ur * red + coefficients.ug * green + coefficients.ub * blue + base)
                    >> 18)
                    .clamp(coefficients.c_min, coefficients.c_max) as u16;
            let cr =
                ((coefficients.vr * red + coefficients.vg * green + coefficients.vb * blue + base)
                    >> 18)
                    .clamp(coefficients.c_min, coefficients.c_max) as u16;
            let offset = luma_bytes + y * stride + x * 4;
            let cb_value = (cb << 2) << 6;
            let cr_value = (cr << 2) << 6;
            data[offset..offset + 2].copy_from_slice(&cb_value.to_le_bytes());
            data[offset + 2..offset + 4].copy_from_slice(&cr_value.to_le_bytes());
        }
    }
    Ok((frame.width, frame.height, data))
}

/// Truncates a 10-bit P010 frame back to 8-bit NV12 (top 8 bits of every
/// sample). This is the honest fallback for the 8-bit VA-API encoder path.
pub fn p010_to_nv12(frame: &RawVideoFrame) -> Result<Vec<u8>, VideoError> {
    let (width, height, luma_bytes) = validate_p010(frame)?;
    let y_size = width * height;
    let mut output = vec![0_u8; y_size + y_size / 2];
    for y in 0..height {
        let source_row = y * frame.stride;
        for x in 0..width {
            let offset = source_row + x * 2;
            output[y * width + x] = frame.data[offset + 1];
        }
    }
    let chroma_height = height / 2;
    for y in 0..chroma_height {
        let source_row = luma_bytes + y * frame.stride;
        let destination = y_size + y * width;
        for x in 0..width / 2 {
            let offset = source_row + x * 4;
            output[destination + x * 2] = frame.data[offset + 1];
            output[destination + x * 2 + 1] = frame.data[offset + 3];
        }
    }
    Ok(output)
}

/// Builds a P010 frame from an already packed P010 buffer.
pub fn p010_frame(width: u32, height: u32, stride: usize, data: Vec<u8>) -> RawVideoFrame {
    RawVideoFrame {
        width,
        height,
        format: PixelFormat::P010,
        stride,
        pts: 0,
        dts: 0,
        timebase_num: 1,
        timebase_den: 1,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed_frame(
        width: u32,
        height: u32,
        format: PixelFormat,
        f: impl Fn(u32, u32) -> [u8; 4],
    ) -> RawVideoFrame {
        let stride = width as usize * 4;
        let mut data = Vec::with_capacity(stride * height as usize);
        for y in 0..height {
            for x in 0..width {
                data.extend_from_slice(&f(x, y));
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
    fn bgrx_and_rgbx_expand_with_opaque_alpha() {
        let bgrx = packed_frame(2, 2, PixelFormat::Bgrx8, |_, _| [10, 20, 30, 0]);
        let expanded = expand_padding_byte(&bgrx).unwrap();
        assert_eq!(expanded.format, PixelFormat::Bgra8);
        for pixel in expanded.data.as_chunks::<4>().0 {
            assert_eq!(pixel, &[10, 20, 30, 255]);
        }
        let rgbx = packed_frame(2, 2, PixelFormat::Rgbx8, |_, _| [10, 20, 30, 7]);
        let expanded = expand_padding_byte(&rgbx).unwrap();
        assert_eq!(expanded.format, PixelFormat::Rgba8);
        for pixel in expanded.data.as_chunks::<4>().0 {
            assert_eq!(pixel, &[10, 20, 30, 255]);
        }
        let rgba = packed_frame(2, 2, PixelFormat::Rgba8, |_, _| [10, 20, 30, 128]);
        assert!(matches!(
            expand_padding_byte(&rgba),
            Err(VideoError::UnsupportedFormat(PixelFormat::Rgba8))
        ));
    }

    #[test]
    fn p010_studio_anchors_match_8_bit_lsb_shift() {
        let black = packed_frame(4, 4, PixelFormat::Rgba8, |_, _| [0, 0, 0, 255]);
        let (width, height, data) = rgba_to_p010(&black, ColorSpace::BT709_LIMITED).unwrap();
        assert_eq!((width, height), (4, 4));
        assert_eq!(data.len(), 4 * 4 * 3);
        // Y = 16 (studio black) -> v10 = 64 -> sample = 64 << 6 = 4096 = 0x1000 LE.
        for row in data[..4 * 4 * 2].as_chunks::<2>().0 {
            assert_eq!(u16::from_le_bytes([row[0], row[1]]), 64 << 6);
        }
        let white = packed_frame(4, 4, PixelFormat::Rgba8, |_, _| [255, 255, 255, 255]);
        let (_, _, data) = rgba_to_p010(&white, ColorSpace::BT709_LIMITED).unwrap();
        for row in data[..4 * 4 * 2].as_chunks::<2>().0 {
            assert_eq!(u16::from_le_bytes([row[0], row[1]]), 235 << 2 << 6);
        }
    }

    #[test]
    fn p010_round_trips_through_nv12_within_one_lsb() {
        let frame = packed_frame(16, 8, PixelFormat::Rgba8, |x, y| {
            [(x * 17) as u8, (y * 31) as u8, ((x + y) * 13) as u8, 255]
        });
        let (_, _, p010) = rgba_to_p010(&frame, ColorSpace::BT709_LIMITED).unwrap();
        let p010_frame = p010_frame(16, 8, 16 * 2, p010);
        let nv12 = p010_to_nv12(&p010_frame).unwrap();
        let direct = rgba_to_nv12_bt709(&frame).unwrap();
        // 8-bit -> 10-bit left-shifts by 2 and back by truncation, so every
        // sample is recovered exactly (the 10-bit representation has no extra
        // precision for an 8-bit source).
        assert_eq!(nv12, direct);
    }

    #[test]
    fn p010_rejects_bad_frames_and_odd_dimensions() {
        let odd = packed_frame(3, 3, PixelFormat::Rgba8, |_, _| [0, 0, 0, 255]);
        assert!(matches!(
            rgba_to_p010(&odd, ColorSpace::BT709_LIMITED),
            Err(VideoError::InvalidConfig(_))
        ));
        let truncated = p010_frame(4, 4, 8, vec![0; 10]);
        assert!(matches!(
            p010_to_nv12(&truncated),
            Err(VideoError::InvalidFrame(_))
        ));
        let wrong = packed_frame(4, 4, PixelFormat::Rgba8, |_, _| [0, 0, 0, 255]);
        assert!(matches!(
            p010_to_nv12(&wrong),
            Err(VideoError::UnsupportedFormat(PixelFormat::Rgba8))
        ));
    }

    #[test]
    fn bgrx_nv12_matches_rgba_nv12_bit_for_bit() {
        let rgba = packed_frame(8, 4, PixelFormat::Rgba8, |x, y| {
            [(x * 30) as u8, (y * 60) as u8, 90, 255]
        });
        let bgrx = packed_frame(8, 4, PixelFormat::Bgrx8, |x, y| {
            let r = (x * 30) as u8;
            let g = (y * 60) as u8;
            [90, g, r, 0]
        });
        assert_eq!(
            rgba_to_nv12_bt709(&rgba).unwrap(),
            rgba_to_nv12_bt709(&bgrx).unwrap()
        );
    }

    #[test]
    fn p010_total_bytes_matches_layout() {
        assert_eq!(p010_total_bytes(1920, 1080), Some(1920 * 1080 * 3));
        assert_eq!(p010_luma_samples(1920, 1080), Some(1920 * 1080));
        assert_eq!(p010_total_bytes(0, 1080), Some(0));
    }
}
