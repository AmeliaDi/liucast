//! aarch64 NEON kernels, bit-identical to the portable reference.
//!
//! # Blend
//!
//! Eight RGBA pixels are processed per iteration with `vld4_u8`/`vst4_u8`,
//! which de-interleave the four channels so alpha arrives as its own
//! `uint8x8_t`. Every product is at most `255 * 255 = 65025 < 65536` and the
//! two colour products sum to at most `255 * (sa + inv) = 65025`, so unsigned
//! 16-bit lanes never overflow; `vmovn_u16` narrows exactly because every
//! result is already in `0..=255`.
//!
//! # NV12
//!
//! Luma is computed in `uint32x4_t` with the unsigned Q16 coefficients (all
//! three luma coefficients are positive), then added to the base and the
//! per-pixel Q16 effect offsets as signed 32-bit lanes so the arithmetic right
//! shift is the same as the portable `>> 16`. Chroma sums the 2x2 block with
//! `vpaddlq_u8` (top + bottom rows) before the signed coefficient multiply, so
//! `chroma_block` rounding is reproduced exactly. The portable helpers evaluate
//! the optional Bayer/noise offsets and are skipped when both effects are off.

use std::arch::aarch64::*;

#[cfg(test)]
use liucast_codec::PixelFormat;
use liucast_codec::RawVideoFrame;

use crate::color::YuvCoefficients;
use crate::dither::PixelEffects;
use crate::nv12::{chroma_block, effect_offset, luma_pixel, pixel_rgb};

/// Exact `div255` for unsigned 16-bit lanes holding `0..=65025`.
#[inline]
#[target_feature(enable = "neon")]
fn div255_u16(value: uint16x8_t) -> uint16x8_t {
    let shifted = vaddq_u16(value, vdupq_n_u16(128));
    let correction = vshrq_n_u16::<8>(shifted);
    vshrq_n_u16::<8>(vaddq_u16(shifted, correction))
}

/// Blends one 8-pixel channel: `div255(src * sa + dst * inv)`.
#[inline]
#[target_feature(enable = "neon")]
fn blend_channel(
    source: uint8x8_t,
    destination: uint8x8_t,
    sa: uint16x8_t,
    inv: uint16x8_t,
) -> uint8x8_t {
    let blended = div255_u16(vaddq_u16(
        vmulq_u16(vmovl_u8(source), sa),
        vmulq_u16(vmovl_u8(destination), inv),
    ));
    vmovn_u16(blended)
}

/// NEON row blend. Returns the index of the first pixel not processed.
///
/// # Safety
/// Both slices must hold `pixels = source_row.len() / 4` whole pixels and the
/// CPU must support NEON (mandatory on aarch64).
#[target_feature(enable = "neon")]
pub unsafe fn blend_row_neon(
    source_row: &[u8],
    destination_row: &mut [u8],
    opacity: u8,
    start_pixel: usize,
) -> usize {
    let pixels = source_row.len() / 4;
    let opacity_vector = vdupq_n_u16(u16::from(opacity));
    let limited = vdupq_n_u16(255);
    let mut index = start_pixel;
    unsafe {
        while index + 8 <= pixels {
            let offset = index * 4;
            let source = vld4_u8(source_row.as_ptr().add(offset));
            let destination = vld4_u8(destination_row.as_ptr().add(offset));
            let sa = div255_u16(vmulq_u16(vmovl_u8(source.3), opacity_vector));
            let inv = vsubq_u16(limited, sa);
            let red = blend_channel(source.0, destination.0, sa, inv);
            let green = blend_channel(source.1, destination.1, sa, inv);
            let blue = blend_channel(source.2, destination.2, sa, inv);
            let alpha = vmovn_u16(vaddq_u16(
                sa,
                div255_u16(vmulq_u16(vmovl_u8(destination.3), inv)),
            ));
            vst4_u8(
                destination_row.as_mut_ptr().add(offset),
                uint8x8x4_t(red, green, blue, alpha),
            );
            index += 8;
        }
    }
    index
}

/// Computes four luma bytes from four source channels, using the unsigned Q16
/// coefficients.
#[inline]
#[target_feature(enable = "neon")]
fn luma4(
    red: uint16x4_t,
    green: uint16x4_t,
    blue: uint16x4_t,
    coefficients: &YuvCoefficients,
    effects: PixelEffects,
    x: usize,
    y: usize,
) -> int16x4_t {
    let acc = vmlal_u16(
        vmlal_u16(
            vmull_n_u16(red, coefficients.yr as u16),
            green,
            vdup_n_u16(coefficients.yg as u16),
        ),
        blue,
        vdup_n_u16(coefficients.yb as u16),
    );
    let base = (coefficients.y_offset << 16) + 32_768;
    let low_x = x as u32;
    let row = y as u32;
    let mut value = vaddq_s32(vreinterpretq_s32_u32(acc), vdupq_n_s32(base));
    if effects.dither.is_some() || effects.noise.enabled {
        let offsets = [
            effect_offset(effects, low_x, row),
            effect_offset(effects, low_x + 1, row),
            effect_offset(effects, low_x + 2, row),
            effect_offset(effects, low_x + 3, row),
        ];
        // SAFETY: `offsets` is a live 4-lane array for the duration of the load.
        value = vaddq_s32(value, unsafe { vld1q_s32(offsets.as_ptr()) });
    }
    value = vshrq_n_s32::<16>(value);
    value = vmaxq_s32(value, vdupq_n_s32(coefficients.y_min));
    value = vminq_s32(value, vdupq_n_s32(coefficients.y_max));
    // Values are in `0..=255` after clamping, so the truncating narrow is exact.
    vmovn_s32(value)
}

/// Shared state for the 2x2 chroma kernels.
struct ChromaContext<'a> {
    coefficients: &'a YuvCoefficients,
    effects: PixelEffects,
}

/// Computes one chroma component (Cb or Cr) for four 2x2 blocks.
#[inline]
#[target_feature(enable = "neon")]
fn chroma4(
    red: int32x4_t,
    green: int32x4_t,
    blue: int32x4_t,
    context: &ChromaContext,
    components: [i32; 3],
    x: usize,
    y: usize,
) -> int16x4_t {
    let mut value = vmulq_n_s32(red, components[0]);
    value = vmlaq_n_s32(value, green, components[1]);
    value = vmlaq_n_s32(value, blue, components[2]);
    value = vaddq_s32(value, vdupq_n_s32((128 << 18) + 131_072));
    if context.effects.dither.is_some() || context.effects.noise.enabled {
        let row = y as u32;
        let offsets = [
            effect_offset(context.effects, x as u32, row) * 4,
            effect_offset(context.effects, (x + 2) as u32, row) * 4,
            effect_offset(context.effects, (x + 4) as u32, row) * 4,
            effect_offset(context.effects, (x + 6) as u32, row) * 4,
        ];
        // SAFETY: `offsets` is a live 4-lane array for the duration of the load.
        value = vaddq_s32(value, unsafe { vld1q_s32(offsets.as_ptr()) });
    }
    value = vshrq_n_s32::<18>(value);
    value = vmaxq_s32(value, vdupq_n_s32(context.coefficients.c_min));
    value = vminq_s32(value, vdupq_n_s32(context.coefficients.c_max));
    vmovn_s32(value)
}

/// NEON RGBA/BGRA -> NV12.
///
/// # Safety
/// The frame and output must have been validated by
/// [`crate::nv12::nv12_layout`], and the CPU must support NEON (mandatory on
/// aarch64).
#[target_feature(enable = "neon")]
pub unsafe fn rgba_to_nv12_neon(
    frame: &RawVideoFrame,
    coefficients: &YuvCoefficients,
    effects: PixelEffects,
    output: &mut [u8],
) {
    let width = frame.width as usize;
    let height = frame.height as usize;
    let bgra = frame.format.is_blue_first();
    let pointer = frame.data.as_ptr();
    let out = output.as_mut_ptr();
    let chroma_context = ChromaContext {
        coefficients,
        effects,
    };
    unsafe {
        for y in 0..height {
            let mut x = 0;
            while x + 8 <= width {
                let pixel = vld4_u8(pointer.add(y * frame.stride + x * 4));
                let (red, green, blue) = if bgra {
                    (pixel.2, pixel.1, pixel.0)
                } else {
                    (pixel.0, pixel.1, pixel.2)
                };
                let red = vmovl_u8(red);
                let green = vmovl_u8(green);
                let blue = vmovl_u8(blue);
                let low_words = luma4(
                    vget_low_u16(red),
                    vget_low_u16(green),
                    vget_low_u16(blue),
                    coefficients,
                    effects,
                    x,
                    y,
                );
                let high_words = luma4(
                    vget_high_u16(red),
                    vget_high_u16(green),
                    vget_high_u16(blue),
                    coefficients,
                    effects,
                    x + 4,
                    y,
                );
                let bytes = vqmovun_s16(vcombine_s16(low_words, high_words));
                vst1_u8(out.add(y * width + x), bytes);
                x += 8;
            }
            while x < width {
                let rgb = pixel_rgb(frame, x, y);
                let effect = effect_offset(effects, x as u32, y as u32);
                *out.add(y * width + x) = luma_pixel(coefficients, rgb, effect);
                x += 1;
            }
        }
        for y in 0..height / 2 {
            let mut x = 0;
            while x + 16 <= width {
                let top = vld4q_u8(pointer.add((y * 2) * frame.stride + x * 4));
                let bottom = vld4q_u8(pointer.add((y * 2 + 1) * frame.stride + x * 4));
                let (top_r, top_g, top_b) = if bgra {
                    (top.2, top.1, top.0)
                } else {
                    (top.0, top.1, top.2)
                };
                let (bottom_r, bottom_g, bottom_b) = if bgra {
                    (bottom.2, bottom.1, bottom.0)
                } else {
                    (bottom.0, bottom.1, bottom.2)
                };
                let red_sums = vaddq_u16(vpaddlq_u8(top_r), vpaddlq_u8(bottom_r));
                let green_sums = vaddq_u16(vpaddlq_u8(top_g), vpaddlq_u8(bottom_g));
                let blue_sums = vaddq_u16(vpaddlq_u8(top_b), vpaddlq_u8(bottom_b));
                let red_low = vreinterpretq_s32_u32(vmovl_u16(vget_low_u16(red_sums)));
                let green_low = vreinterpretq_s32_u32(vmovl_u16(vget_low_u16(green_sums)));
                let blue_low = vreinterpretq_s32_u32(vmovl_u16(vget_low_u16(blue_sums)));
                let red_high = vreinterpretq_s32_u32(vmovl_u16(vget_high_u16(red_sums)));
                let green_high = vreinterpretq_s32_u32(vmovl_u16(vget_high_u16(green_sums)));
                let blue_high = vreinterpretq_s32_u32(vmovl_u16(vget_high_u16(blue_sums)));
                let row = y * 2;
                let cb_low = chroma4(
                    red_low,
                    green_low,
                    blue_low,
                    &chroma_context,
                    [coefficients.ur, coefficients.ug, coefficients.ub],
                    x,
                    row,
                );
                let cb_high = chroma4(
                    red_high,
                    green_high,
                    blue_high,
                    &chroma_context,
                    [coefficients.ur, coefficients.ug, coefficients.ub],
                    x + 8,
                    row,
                );
                let cr_low = chroma4(
                    red_low,
                    green_low,
                    blue_low,
                    &chroma_context,
                    [coefficients.vr, coefficients.vg, coefficients.vb],
                    x,
                    row,
                );
                let cr_high = chroma4(
                    red_high,
                    green_high,
                    blue_high,
                    &chroma_context,
                    [coefficients.vr, coefficients.vg, coefficients.vb],
                    x + 8,
                    row,
                );
                let cb = vqmovun_s16(vcombine_s16(cb_low, cb_high));
                let cr = vqmovun_s16(vcombine_s16(cr_low, cr_high));
                let pair_low = vzip1_u8(cb, cr);
                let pair_high = vzip2_u8(cb, cr);
                vst1q_u8(
                    out.add(width * height + y * width + x),
                    vcombine_u8(pair_low, pair_high),
                );
                x += 16;
            }
            while x < width {
                let mut red = 0_i32;
                let mut green = 0_i32;
                let mut blue = 0_i32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let (r, g, b) = pixel_rgb(frame, x + dx, y * 2 + dy);
                        red += i32::from(r);
                        green += i32::from(g);
                        blue += i32::from(b);
                    }
                }
                let effect = effect_offset(effects, x as u32, (y * 2) as u32);
                let (cb, cr) = chroma_block(coefficients, red, green, blue, effect);
                let offset = width * height + y * width + x;
                *out.add(offset) = cb;
                *out.add(offset + 1) = cr;
                x += 2;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::ColorSpace;
    use crate::dither::{BayerSize, NoiseConfig};
    use crate::nv12::rgba_to_nv12_portable;

    fn frame(width: u32, height: u32, format: PixelFormat, extra: usize) -> RawVideoFrame {
        let stride = width as usize * 4 + extra;
        let mut data = vec![0xaa_u8; stride * height as usize];
        for y in 0..height {
            for x in 0..width {
                let offset = y as usize * stride + x as usize * 4;
                let r = (x * 73 + y * 29).wrapping_add(11) as u8;
                let g = (x * 17 + y * 97).wrapping_add(3) as u8;
                let b = (x * 131 + y * 7).wrapping_add(200) as u8;
                if format == PixelFormat::Bgra8 {
                    data[offset..offset + 4].copy_from_slice(&[b, g, r, 255]);
                } else {
                    data[offset..offset + 4].copy_from_slice(&[r, g, b, 255]);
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
    fn blend_neon_matches_portable_for_all_lengths_and_opacities() {
        for pixels in [0_usize, 1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 33] {
            for opacity in [0_u8, 1, 64, 128, 200, 254, 255] {
                let source: Vec<u8> = (0..pixels * 4)
                    .map(|index| (index as u32).wrapping_mul(97).wrapping_add(23) as u8)
                    .collect();
                let destination: Vec<u8> = (0..pixels * 4)
                    .map(|index| (index as u32).wrapping_mul(53).wrapping_add(7) as u8)
                    .collect();
                let mut expected = destination.clone();
                crate::blend::blend_row_portable(&source, &mut expected, opacity);
                let mut actual = destination.clone();
                // SAFETY: NEON is mandatory on aarch64 and slices hold `pixels`
                // whole pixels.
                let index = unsafe { blend_row_neon(&source, &mut actual, opacity, 0) };
                crate::blend::blend_row_portable(
                    &source[index * 4..],
                    &mut actual[index * 4..],
                    opacity,
                );
                assert_eq!(actual, expected, "pixels={pixels} opacity={opacity}");
            }
        }
    }

    #[test]
    fn nv12_neon_matches_portable_bit_for_bit() {
        let spaces = [
            ColorSpace::BT709_LIMITED,
            ColorSpace::BT709_FULL,
            ColorSpace::BT2020_LIMITED,
            ColorSpace::BT2020_FULL,
        ];
        let effect_sets = [
            PixelEffects::NONE,
            PixelEffects::default().with_dither(BayerSize::S4),
            PixelEffects::default()
                .with_dither(BayerSize::S8)
                .with_noise(NoiseConfig {
                    enabled: true,
                    scale: 1,
                    seed: 0x1234_5678,
                }),
        ];
        for (width, height) in [
            (2_u32, 2_u32),
            (4, 2),
            (6, 4),
            (8, 2),
            (10, 4),
            (16, 6),
            (18, 4),
            (34, 6),
        ] {
            for format in [PixelFormat::Rgba8, PixelFormat::Bgra8] {
                let source = frame(width, height, format, 12);
                for space in spaces {
                    let coefficients = space.coefficients();
                    for effects in effect_sets {
                        let mut expected = vec![0_u8; (width * height * 3 / 2) as usize];
                        rgba_to_nv12_portable(&source, &coefficients, effects, &mut expected)
                            .unwrap();
                        let mut actual = vec![0_u8; expected.len()];
                        // SAFETY: NEON is mandatory on aarch64 and geometry was
                        // validated by the portable pass above.
                        unsafe {
                            rgba_to_nv12_neon(&source, &coefficients, effects, &mut actual);
                        }
                        assert_eq!(
                            actual, expected,
                            "{width}x{height} {format:?} {space:?} {effects:?}"
                        );
                    }
                }
            }
        }
    }
}
