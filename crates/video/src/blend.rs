//! Straight-alpha compositing with premultiplied math and exact `/255`.
//!
//! For every source pixel with alpha `a` (straight alpha RGBA/BGRA) scaled by
//! layer `opacity`:
//!
//! ```text
//! sa     = round(a * opacity / 255)            (effective premultiplied alpha)
//! inv    = 255 - sa
//! out.c  = round((src.c * sa + dst.c * inv) / 255)
//! out.a  = sa + round(dst.a * inv / 255)
//! ```
//!
//! `round(x / 255)` is implemented as `(x + 128 + ((x + 128) >> 8)) >> 8`,
//! which is exact for every product `0..=65025` (`255 * 255`). Both the
//! portable reference and the SIMD kernels use this exact integer formula, so
//! results are bit-identical on x86_64 (AVX2/SSE4.1) and aarch64 (NEON).

use liucast_codec::{PixelFormat, RawVideoFrame};

use crate::scale::{validate_frame, VideoError};

/// Exact rounded division by 255 for `value` in `0..=65025`.
#[inline]
pub(crate) const fn div255(value: u32) -> u32 {
    let shifted = value + 128;
    (shifted + (shifted >> 8)) >> 8
}

/// Rounds `value * alpha / 255` exactly.
#[inline]
pub(crate) const fn mul255(value: u8, alpha: u8) -> u8 {
    div255(value as u32 * alpha as u32) as u8
}

/// Returns the premultiplied RGBA pixel for straight-alpha input.
#[inline]
pub fn premultiply_pixel(pixel: [u8; 4], opacity: u8) -> [u8; 4] {
    let sa = mul255(pixel[3], opacity);
    [
        mul255(pixel[0], sa),
        mul255(pixel[1], sa),
        mul255(pixel[2], sa),
        sa,
    ]
}

/// Blends one straight-alpha source pixel over an opaque destination pixel.
#[inline]
pub fn blend_pixel(source: [u8; 4], destination: [u8; 4], opacity: u8) -> [u8; 4] {
    let sa = u32::from(mul255(source[3], opacity));
    let inv = 255 - sa;
    let channel =
        |src: u8, dst: u8| -> u8 { div255(u32::from(src) * sa + u32::from(dst) * inv) as u8 };
    let alpha = sa + div255(u32::from(destination[3]) * inv);
    [
        channel(source[0], destination[0]),
        channel(source[1], destination[1]),
        channel(source[2], destination[2]),
        alpha.min(255) as u8,
    ]
}

fn ensure_match(source: &RawVideoFrame, destination: &RawVideoFrame) -> Result<(), VideoError> {
    if !source.format.is_4byte() {
        return Err(VideoError::UnsupportedFormat(source.format));
    }
    if !destination.format.is_4byte() {
        return Err(VideoError::UnsupportedFormat(destination.format));
    }
    if source.format.is_blue_first() != destination.format.is_blue_first() {
        return Err(VideoError::InvalidConfig(
            "source and destination must share the same channel order".into(),
        ));
    }
    validate_frame(source)?;
    validate_frame(destination)?;
    Ok(())
}

/// Blend for opaque 4-byte layouts (`BGRX8`/`RGBX8`) whose 4th byte is padding.
/// The source and destination alpha are treated as 255 and the output padding
/// byte is written as 255 so the result is deterministic.
// TODO(opt-hw): add an AVX2/NEON opaque variant that skips alpha math entirely;
// today this portable row is only hit for BGRX/RGBX overlays.
fn blend_row_opaque_portable(source_row: &[u8], destination_row: &mut [u8], opacity: u8) {
    for (src, dst) in source_row
        .as_chunks::<4>()
        .0
        .iter()
        .zip(destination_row.as_chunks_mut::<4>().0.iter_mut())
    {
        let mut opaque_src = *src;
        opaque_src[3] = 255;
        let mut opaque_dst = *dst;
        opaque_dst[3] = 255;
        let mut result = blend_pixel(opaque_src, opaque_dst, opacity);
        result[3] = 255;
        *dst = result;
    }
}

/// Writes the premultiplied form of `source` into an RGBA/BGRA output buffer.
///
/// `output_stride` must be at least `source.width * 4`; the alpha channel holds
/// the effective alpha `round(a * opacity / 255)`.
pub fn premultiply_into(
    source: &RawVideoFrame,
    opacity: u8,
    output: &mut [u8],
    output_stride: usize,
) -> Result<(), VideoError> {
    match source.format {
        PixelFormat::Rgba8 | PixelFormat::Bgra8 => {}
        other => return Err(VideoError::UnsupportedFormat(other)),
    }
    validate_frame(source)?;
    let row_bytes = source.width as usize * 4;
    if output_stride < row_bytes {
        return Err(VideoError::InvalidConfig(
            "output stride is too small".into(),
        ));
    }
    let needed = (source.height as usize - 1) * output_stride + row_bytes;
    if output.len() < needed {
        return Err(VideoError::InvalidConfig(
            "output buffer is truncated".into(),
        ));
    }
    for y in 0..source.height as usize {
        let src_row = &source.data[y * source.stride..y * source.stride + row_bytes];
        let dst_row = &mut output[y * output_stride..y * output_stride + row_bytes];
        for (src, dst) in src_row
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
        {
            *dst = premultiply_pixel(*src, opacity);
        }
    }
    Ok(())
}

/// Blends a straight-alpha `source` frame over `destination` at `(x, y)`,
/// clipping to the destination bounds.
///
/// Both frames must use the same packed RGB channel order. Negative offsets are
/// allowed; pixels outside the destination are ignored. The destination's
/// alpha is composed as `sa + round(dst.a * inv / 255)`.
pub fn blend_layer_into(
    source: &RawVideoFrame,
    opacity: u8,
    x: i32,
    y: i32,
    destination: &mut RawVideoFrame,
) -> Result<(), VideoError> {
    ensure_match(source, destination)?;
    if opacity == 0 {
        return Ok(());
    }
    let src_w = source.width as i64;
    let src_h = source.height as i64;
    let dst_w = destination.width as i64;
    let dst_h = destination.height as i64;
    let start_x = i64::from(x).max(0);
    let start_y = i64::from(y).max(0);
    let end_x = (i64::from(x) + src_w).min(dst_w);
    let end_y = (i64::from(y) + src_h).min(dst_h);
    if start_x >= end_x || start_y >= end_y {
        return Ok(());
    }
    let span = (end_x - start_x) as usize;
    let src_x0 = (start_x - i64::from(x)) as usize;
    let dst_x0 = start_x as usize;
    let opaque = source.format.has_padding_byte();
    for dst_y in start_y as usize..end_y as usize {
        let src_y = (dst_y as i64 - i64::from(y)) as usize;
        let src_start = src_y * source.stride + src_x0 * 4;
        let dst_start = dst_y * destination.stride + dst_x0 * 4;
        if opaque && destination.format.has_padding_byte() {
            blend_row_opaque_portable(
                &source.data[src_start..src_start + span * 4],
                &mut destination.data[dst_start..dst_start + span * 4],
                opacity,
            );
        } else if !opaque && !destination.format.has_padding_byte() {
            blend_row_portable(
                &source.data[src_start..src_start + span * 4],
                &mut destination.data[dst_start..dst_start + span * 4],
                opacity,
            );
        } else {
            for (src, dst) in source.data[src_start..src_start + span * 4]
                .as_chunks::<4>()
                .0
                .iter()
                .zip(
                    destination.data[dst_start..dst_start + span * 4]
                        .as_chunks_mut::<4>()
                        .0,
                )
            {
                let mut src = *src;
                if opaque {
                    src[3] = 255;
                }
                if destination.format.has_padding_byte() {
                    dst[3] = 255;
                }
                *dst = blend_pixel(src, *dst, opacity);
            }
        }
    }
    Ok(())
}

/// Portable reference row blend (straight alpha over straight alpha).
pub fn blend_row_portable(source_row: &[u8], destination_row: &mut [u8], opacity: u8) {
    for (src, dst) in source_row
        .as_chunks::<4>()
        .0
        .iter()
        .zip(destination_row.as_chunks_mut::<4>().0.iter_mut())
    {
        let result = blend_pixel(*src, *dst, opacity);
        *dst = result;
    }
}

/// Dispatches the row blend to AVX2/SSE4.1/NEON when available.
pub fn blend_row(source_row: &[u8], destination_row: &mut [u8], opacity: u8) {
    let pixels = source_row.len() / 4;
    let mut index = 0;
    #[cfg(target_arch = "x86_64")]
    {
        match crate::simd::pixel_backend() {
            crate::simd::PixelBackend::Avx2 => {
                // SAFETY: runtime detection above guarantees AVX2 support and
                // both slices are at least `pixels * 4` bytes long.
                unsafe {
                    index = crate::simd::x86::blend_row_avx2(
                        source_row,
                        destination_row,
                        opacity,
                        index,
                    )
                };
            }
            crate::simd::PixelBackend::Sse41 => {
                // SAFETY: runtime detection above guarantees SSE4.1 support.
                unsafe {
                    index = crate::simd::x86::blend_row_sse41(
                        source_row,
                        destination_row,
                        opacity,
                        index,
                    )
                };
            }
            crate::simd::PixelBackend::Portable | crate::simd::PixelBackend::Neon => {}
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if crate::simd::pixel_backend() == crate::simd::PixelBackend::Neon {
            // SAFETY: runtime detection above guarantees NEON support.
            index = unsafe {
                crate::simd::neon::blend_row_neon(source_row, destination_row, opacity, index)
            };
        }
    }
    while index < pixels {
        let offset = index * 4;
        let result = blend_pixel(
            [
                source_row[offset],
                source_row[offset + 1],
                source_row[offset + 2],
                source_row[offset + 3],
            ],
            [
                destination_row[offset],
                destination_row[offset + 1],
                destination_row[offset + 2],
                destination_row[offset + 3],
            ],
            opacity,
        );
        destination_row[offset..offset + 4].copy_from_slice(&result);
        index += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn div255_matches_integer_division_for_all_products() {
        for value in 0..=65_025_u32 {
            assert_eq!(div255(value), (value + 127) / 255, "value={value}");
        }
    }

    #[test]
    fn premultiply_edges() {
        assert_eq!(premultiply_pixel([200, 100, 50, 0], 255), [0, 0, 0, 0]);
        assert_eq!(
            premultiply_pixel([200, 100, 50, 255], 255),
            [200, 100, 50, 255]
        );
        assert_eq!(
            premultiply_pixel([200, 100, 50, 255], 128),
            [100, 50, 25, 128]
        );
        // Identity: a=255 keeps destination untouched.
        assert_eq!(
            blend_pixel([10, 20, 30, 255], [99, 98, 97, 255], 255),
            [10, 20, 30, 255]
        );
        // Fully transparent source keeps destination untouched.
        assert_eq!(
            blend_pixel([10, 20, 30, 0], [99, 98, 97, 255], 255),
            [99, 98, 97, 255]
        );
        // Over opaque destination alpha stays 255.
        assert_eq!(
            blend_pixel([255, 255, 255, 128], [0, 0, 0, 255], 255),
            [128, 128, 128, 255]
        );
    }

    #[test]
    fn half_alpha_blend_is_symmetric_and_rounded() {
        let foreground = blend_pixel([255, 0, 0, 128], [0, 0, 255, 255], 255);
        // round(255 * 128/255)=128, inv=127 -> round(255*127/255)=127
        assert_eq!(foreground, [128, 0, 127, 255]);
    }

    fn frame(
        width: u32,
        height: u32,
        format: PixelFormat,
        stride_extra: usize,
        f: impl Fn(u32, u32) -> [u8; 4],
    ) -> RawVideoFrame {
        let stride = width as usize * 4 + stride_extra;
        let mut data = vec![0xaa_u8; stride * height as usize];
        for y in 0..height {
            for x in 0..width {
                let offset = y as usize * stride + x as usize * 4;
                data[offset..offset + 4].copy_from_slice(&f(x, y));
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
    fn blend_clips_at_every_border() {
        let source = frame(4, 4, PixelFormat::Rgba8, 0, |_, _| [255, 0, 0, 255]);
        let mut destination = frame(6, 6, PixelFormat::Rgba8, 0, |_, _| [0, 0, 255, 255]);
        blend_layer_into(&source, 255, -2, 3, &mut destination).unwrap();
        for y in 0..6 {
            for x in 0..6 {
                let offset = (y * 6 + x) * 4;
                let pixel = &destination.data[offset..offset + 4];
                let inside = (3..6).contains(&y) && x < 2;
                if inside {
                    assert_eq!(pixel, [255, 0, 0, 255], "x={x} y={y}");
                } else {
                    assert_eq!(pixel, [0, 0, 255, 255], "x={x} y={y}");
                }
            }
        }
    }

    #[test]
    fn blend_opacity_zero_is_noop_and_full_replaces() {
        let source = frame(8, 1, PixelFormat::Rgba8, 4, |x, _| {
            [x as u8 * 10, 40, 80, 200]
        });
        let mut destination = frame(8, 1, PixelFormat::Rgba8, 4, |_, _| [5, 6, 7, 255]);
        let original = destination.data.clone();
        blend_layer_into(&source, 0, 0, 0, &mut destination).unwrap();
        assert_eq!(destination.data, original);
        blend_layer_into(&source, 255, 0, 0, &mut destination).unwrap();
        for x in 0..8 {
            let offset = x * 4;
            let pixel = &destination.data[offset..offset + 4];
            let expected = blend_pixel([x as u8 * 10, 40, 80, 200], [5, 6, 7, 255], 255);
            assert_eq!(pixel, expected, "x={x}");
        }
    }

    #[test]
    fn blend_bgra_matches_rgba_channel_swap() {
        let rgba = frame(4, 2, PixelFormat::Rgba8, 0, |x, y| {
            [x as u8 * 50, y as u8 * 60, 90, 120]
        });
        let mut bgra = rgba.clone();
        bgra.format = PixelFormat::Bgra8;
        for pixel in bgra.data.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let mut dst_rgba = frame(4, 2, PixelFormat::Rgba8, 0, |_, _| [10, 20, 30, 255]);
        let mut dst_bgra = dst_rgba.clone();
        dst_bgra.format = PixelFormat::Bgra8;
        for pixel in dst_bgra.data.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        blend_layer_into(&rgba, 180, 0, 0, &mut dst_rgba).unwrap();
        blend_layer_into(&bgra, 180, 0, 0, &mut dst_bgra).unwrap();
        for (r, b) in dst_rgba
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst_bgra.data.as_chunks::<4>().0.iter())
        {
            assert_eq!([r[0], r[1], r[2], r[3]], [b[2], b[1], b[0], b[3]]);
        }
    }

    #[test]
    fn blend_handles_padded_strides_and_determinism() {
        let source = frame(10, 3, PixelFormat::Rgba8, 8, |x, y| {
            [(x * 17) as u8, (y * 50) as u8, 77, 128]
        });
        let mut a = frame(10, 3, PixelFormat::Rgba8, 12, |x, y| {
            [(y * 31) as u8, (x * 13) as u8, 9, 200]
        });
        let mut b = a.clone();
        blend_layer_into(&source, 211, 0, 0, &mut a).unwrap();
        blend_layer_into(&source, 211, 0, 0, &mut b).unwrap();
        assert_eq!(a.data, b.data);
        // Padded bytes are never touched.
        for y in 0..3 {
            let row = &a.data[y * a.stride..(y + 1) * a.stride];
            assert!(row[10 * 4..].iter().all(|byte| *byte == 0xaa));
        }
    }

    #[test]
    fn blend_row_simd_matches_portable_bit_for_bit() {
        for pixels in [1_usize, 3, 4, 5, 7, 8, 9, 15, 16, 17, 33] {
            for opacity in [0_u8, 1, 64, 128, 200, 254, 255] {
                let source: Vec<u8> = (0..pixels * 4)
                    .map(|index| (index as u32).wrapping_mul(97).wrapping_add(23) as u8)
                    .collect();
                let destination: Vec<u8> = (0..pixels * 4)
                    .map(|index| (index as u32).wrapping_mul(53).wrapping_add(7) as u8)
                    .collect();
                let mut expected = destination.clone();
                blend_row_portable(&source, &mut expected, opacity);
                let mut actual = destination.clone();
                blend_row(&source, &mut actual, opacity);
                assert_eq!(actual, expected, "pixels={pixels} opacity={opacity}");
            }
        }
    }
}
