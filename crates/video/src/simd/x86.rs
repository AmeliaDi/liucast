//! x86_64 SIMD kernels (AVX2 with SSE4.1 fallback), bit-identical to the
//! portable reference implementations.
//!
//! # Blend
//!
//! Pixels are processed in 16-bit lanes. `_mm256_cvtepu8_epi16` widens 16
//! bytes = four RGBA pixels into 16 lanes (`4i..4i+4` belong to pixel `i`), so
//! alpha is lane `4i + 3`. `_mm256_shufflelo_epi16`/`_mm256_shufflehi_epi16`
//! broadcast that lane across the four lanes of its pixel. For each pixel with
//! alpha `a` and layer `opacity`:
//!
//! ```text
//! sa    = div255(a * opacity) = (x + 128 + ((x + 128) >> 8)) >> 8, x = a*opacity
//! inv   = 255 - sa
//! out.c = div255(dst.c * inv + src.c * sa)       (sum <= 255*255, fits u16)
//! out.a = sa + div255(dst.a * inv)
//! ```
//!
//! The alpha lane (16-bit lanes 3 and 7 of each 128-bit half) is then taken
//! from `out.a` with `_mm{256_,}blend_epi16::<0x88>`. All products are at most
//! `255 * 255 = 65025 < 65536` and the two products of the colour blend sum to
//! at most `255 * (sa + inv) = 65025`, so unsigned 16-bit lanes never overflow.
//!
//! # NV12
//!
//! Luma uses signed 32-bit lanes with the Q16 coefficients from
//! [`crate::color::YuvCoefficients`], the same rounding term and the same
//! per-pixel Q16 effect offset as [`crate::nv12::rgba_to_nv12_portable`].
//! Chroma sums the four RGB values of each 2x2 block before applying the
//! coefficients (no intermediate rounding), matching
//! [`crate::nv12::chroma_block`] bit-for-bit. Dither/noise offsets are evaluated
//! by the shared portable helper, which is skipped entirely when both effects
//! are off.

use std::arch::x86_64::*;

use liucast_codec::RawVideoFrame;

use crate::color::YuvCoefficients;
use crate::dither::PixelEffects;
use crate::nv12::{chroma_block, effect_offset, luma_pixel, pixel_rgb};

/// Exact `div255` for unsigned 16-bit lanes holding `0..=65025`.
#[inline]
#[target_feature(enable = "sse2")]
unsafe fn div255_u16(value: __m128i) -> __m128i {
    let shifted = _mm_add_epi16(value, _mm_set1_epi16(128));
    let correction = _mm_srli_epi16::<8>(shifted);
    _mm_srli_epi16::<8>(_mm_add_epi16(shifted, correction))
}

/// Exact `div255` for unsigned 16-bit lanes holding `0..=65025`, 256-bit.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn div255_u16_256(value: __m256i) -> __m256i {
    let shifted = _mm256_add_epi16(value, _mm256_set1_epi16(128));
    let correction = _mm256_srli_epi16::<8>(shifted);
    _mm256_srli_epi16::<8>(_mm256_add_epi16(shifted, correction))
}

/// Broadcasts the alpha lane of each RGBA pixel across its four 16-bit lanes.
///
/// Input lanes `[r0,g0,b0,a0, r1,g1,b1,a1]`; output lanes hold `a0` in
/// `0..4` and `a1` in `4..8`.
#[inline]
#[target_feature(enable = "sse2")]
unsafe fn broadcast_alpha_u16(pixels: __m128i) -> __m128i {
    _mm_shufflehi_epi16::<0xff>(_mm_shufflelo_epi16::<0xff>(pixels))
}

/// 256-bit `broadcast_alpha_u16`: two pixels per 128-bit half.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn broadcast_alpha_u16_256(pixels: __m256i) -> __m256i {
    _mm256_shufflehi_epi16::<0xff>(_mm256_shufflelo_epi16::<0xff>(pixels))
}

/// Blends four pixels using AVX2 16-bit lanes.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn blend4_avx2(source: __m128i, destination: __m128i, opacity_16: __m256i) -> __m128i {
    let src = _mm256_cvtepu8_epi16(source);
    let dst = _mm256_cvtepu8_epi16(destination);
    let alpha = broadcast_alpha_u16_256(src);
    let sa = div255_u16_256(_mm256_mullo_epi16(alpha, opacity_16));
    let inv = _mm256_sub_epi16(_mm256_set1_epi16(255), sa);
    // Colour lanes: blended; alpha lanes are replaced below.
    let blended = div255_u16_256(_mm256_add_epi16(
        _mm256_mullo_epi16(src, sa),
        _mm256_mullo_epi16(dst, inv),
    ));
    let dst_alpha = broadcast_alpha_u16_256(dst);
    let alpha_out = _mm256_add_epi16(sa, div255_u16_256(_mm256_mullo_epi16(dst_alpha, inv)));
    // Per 128-bit half, lane 3 of each pixel (lanes 3, 7 and 11, 15) comes
    // from `alpha_out`; the 16-bit lane mask 0x88 selects bits 3 and 7 in
    // both halves.
    let result = _mm256_blend_epi16::<0x88>(blended, alpha_out);
    _mm_packus_epi16(
        _mm256_castsi256_si128(result),
        _mm256_extracti128_si256::<1>(result),
    )
}

/// Blends two pixels using SSE4.1 16-bit lanes.
#[inline]
#[target_feature(enable = "sse4.1")]
unsafe fn blend2_sse41(source: __m128i, destination: __m128i, opacity_16: __m128i) -> __m128i {
    let src = _mm_cvtepu8_epi16(source);
    let dst = _mm_cvtepu8_epi16(destination);
    let alpha = broadcast_alpha_u16(src);
    let sa = div255_u16(_mm_mullo_epi16(alpha, opacity_16));
    let inv = _mm_sub_epi16(_mm_set1_epi16(255), sa);
    let blended = div255_u16(_mm_add_epi16(
        _mm_mullo_epi16(src, sa),
        _mm_mullo_epi16(dst, inv),
    ));
    let dst_alpha = broadcast_alpha_u16(dst);
    let alpha_out = _mm_add_epi16(sa, div255_u16(_mm_mullo_epi16(dst_alpha, inv)));
    let result = _mm_blend_epi16::<0x88>(blended, alpha_out);
    _mm_packus_epi16(result, result)
}

/// AVX2 row blend. Returns the index of the first pixel not processed.
///
/// # Safety
/// Both slices must hold `pixels = source_row.len() / 4` whole pixels and the
/// CPU must support AVX2 and SSSE3.
#[target_feature(enable = "avx2,ssse3")]
pub unsafe fn blend_row_avx2(
    source_row: &[u8],
    destination_row: &mut [u8],
    opacity: u8,
    start_pixel: usize,
) -> usize {
    let pixels = source_row.len() / 4;
    let opacity_16 = _mm256_set1_epi16(i16::from(opacity));
    let mut index = start_pixel;
    unsafe {
        while index + 4 <= pixels {
            let offset = index * 4;
            let source = _mm_loadu_si128(source_row.as_ptr().add(offset).cast());
            let destination = _mm_loadu_si128(destination_row.as_ptr().add(offset).cast());
            let result = blend4_avx2(source, destination, opacity_16);
            _mm_storeu_si128(destination_row.as_mut_ptr().add(offset).cast(), result);
            index += 4;
        }
    }
    index
}

/// SSE4.1 row blend. Returns the index of the first pixel not processed.
///
/// # Safety
/// Both slices must hold `pixels = source_row.len() / 4` whole pixels and the
/// CPU must support SSE4.1.
#[target_feature(enable = "sse4.1")]
pub unsafe fn blend_row_sse41(
    source_row: &[u8],
    destination_row: &mut [u8],
    opacity: u8,
    start_pixel: usize,
) -> usize {
    let pixels = source_row.len() / 4;
    let opacity_16 = _mm_set1_epi16(i16::from(opacity));
    let mut index = start_pixel;
    unsafe {
        while index + 2 <= pixels {
            let offset = index * 4;
            // `_mm_loadl_epi64` reads exactly eight bytes (two RGBA pixels).
            let source = _mm_loadl_epi64(source_row.as_ptr().add(offset).cast());
            let destination = _mm_loadl_epi64(destination_row.as_ptr().add(offset).cast());
            let result = blend2_sse41(source, destination, opacity_16);
            _mm_storel_epi64(destination_row.as_mut_ptr().add(offset).cast(), result);
            index += 2;
        }
    }
    index
}

/// Extracts one colour channel of 8 pixels (low 4 from `low`, next 4 from
/// `high`) into the low 8 bytes of the result.
#[inline]
#[target_feature(enable = "ssse3")]
unsafe fn load_channel8(low: __m128i, high: __m128i, offset: i8) -> __m128i {
    let mask = _mm_setr_epi8(
        offset,
        offset + 4,
        offset + 8,
        offset + 12,
        -1,
        -1,
        -1,
        -1,
        -1,
        -1,
        -1,
        -1,
        -1,
        -1,
        -1,
        -1,
    );
    _mm_unpacklo_epi32(_mm_shuffle_epi8(low, mask), _mm_shuffle_epi8(high, mask))
}

/// Loads 8 BGRX/RGBX pixels and returns (red, green, blue) as 8 bytes each.
#[inline]
#[target_feature(enable = "ssse3")]
unsafe fn load_rgb8(pointer: *const u8, bgra: bool) -> (__m128i, __m128i, __m128i) {
    let low = _mm_loadu_si128(pointer.cast());
    let high = _mm_loadu_si128(pointer.add(16).cast());
    let red_offset = if bgra { 2 } else { 0 };
    let blue_offset = if bgra { 0 } else { 2 };
    (
        load_channel8(low, high, red_offset),
        load_channel8(low, high, 1),
        load_channel8(low, high, blue_offset),
    )
}

/// AVX2 luma of 8 pixels with per-pixel Q16 effect offsets.
#[inline]
#[target_feature(enable = "avx2,ssse3")]
unsafe fn luma8_avx2(
    pointer: *const u8,
    bgra: bool,
    coefficients: &YuvCoefficients,
    effects: PixelEffects,
    x: usize,
    y: usize,
    output: *mut u8,
) {
    let (red_bytes, green_bytes, blue_bytes) = load_rgb8(pointer, bgra);
    let red = _mm256_cvtepu8_epi32(red_bytes);
    let green = _mm256_cvtepu8_epi32(green_bytes);
    let blue = _mm256_cvtepu8_epi32(blue_bytes);
    let mut value = _mm256_add_epi32(
        _mm256_mullo_epi32(red, _mm256_set1_epi32(coefficients.yr)),
        _mm256_mullo_epi32(green, _mm256_set1_epi32(coefficients.yg)),
    );
    value = _mm256_add_epi32(
        value,
        _mm256_mullo_epi32(blue, _mm256_set1_epi32(coefficients.yb)),
    );
    value = _mm256_add_epi32(
        value,
        _mm256_set1_epi32((coefficients.y_offset << 16) + 32_768),
    );
    if effects.dither.is_some() || effects.noise.enabled {
        let offset_x = x as u32;
        let offset_y = y as u32;
        let offsets = [
            effect_offset(effects, offset_x, offset_y),
            effect_offset(effects, offset_x + 1, offset_y),
            effect_offset(effects, offset_x + 2, offset_y),
            effect_offset(effects, offset_x + 3, offset_y),
            effect_offset(effects, offset_x + 4, offset_y),
            effect_offset(effects, offset_x + 5, offset_y),
            effect_offset(effects, offset_x + 6, offset_y),
            effect_offset(effects, offset_x + 7, offset_y),
        ];
        value = _mm256_add_epi32(value, _mm256_loadu_si256(offsets.as_ptr().cast()));
    }
    value = _mm256_srai_epi32::<16>(value);
    value = _mm256_max_epi32(value, _mm256_set1_epi32(coefficients.y_min));
    value = _mm256_min_epi32(value, _mm256_set1_epi32(coefficients.y_max));
    let words = _mm_packs_epi32(
        _mm256_castsi256_si128(value),
        _mm256_extracti128_si256::<1>(value),
    );
    _mm_storel_epi64(output.cast(), _mm_packus_epi16(words, words));
}

/// Sums adjacent lanes of an 8-lane 32-bit vector in pairs, producing 4 lanes.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn pair_sums8(values: __m256i) -> __m128i {
    let low = _mm256_castsi256_si128(values);
    let high = _mm256_extracti128_si256::<1>(values);
    let low_swapped = _mm_shuffle_epi32::<0xb1>(low);
    let low_sums = _mm_add_epi32(low, low_swapped);
    let low_pairs = _mm_unpacklo_epi32(low_sums, _mm_srli_si128::<8>(low_sums));
    let high_swapped = _mm_shuffle_epi32::<0xb1>(high);
    let high_sums = _mm_add_epi32(high, high_swapped);
    let high_pairs = _mm_unpacklo_epi32(high_sums, _mm_srli_si128::<8>(high_sums));
    _mm_unpacklo_epi64(low_pairs, high_pairs)
}

/// Shared state for the 2x2 chroma kernels.
struct ChromaContext<'a> {
    coefficients: &'a YuvCoefficients,
    effects: PixelEffects,
    has_effects: bool,
}

/// AVX2 chroma of 4 blocks (8x2 pixels) for one coefficient row.
#[inline]
#[target_feature(enable = "avx2,ssse3")]
unsafe fn chroma4_component(
    red: __m128i,
    green: __m128i,
    blue: __m128i,
    context: &ChromaContext,
    components: [i32; 3],
    x: usize,
    y: usize,
) -> __m128i {
    let mut value = _mm_add_epi32(
        _mm_mullo_epi32(red, _mm_set1_epi32(components[0])),
        _mm_mullo_epi32(green, _mm_set1_epi32(components[1])),
    );
    value = _mm_add_epi32(value, _mm_mullo_epi32(blue, _mm_set1_epi32(components[2])));
    value = _mm_add_epi32(value, _mm_set1_epi32((128 << 18) + 131_072));
    if context.has_effects {
        let offsets = [
            effect_offset(context.effects, x as u32, y as u32) * 4,
            effect_offset(context.effects, (x + 2) as u32, y as u32) * 4,
            effect_offset(context.effects, (x + 4) as u32, y as u32) * 4,
            effect_offset(context.effects, (x + 6) as u32, y as u32) * 4,
        ];
        value = _mm_add_epi32(value, _mm_loadu_si128(offsets.as_ptr().cast()));
    }
    value = _mm_srai_epi32::<18>(value);
    value = _mm_max_epi32(value, _mm_set1_epi32(context.coefficients.c_min));
    value = _mm_min_epi32(value, _mm_set1_epi32(context.coefficients.c_max));
    let words = _mm_packs_epi32(value, value);
    _mm_packus_epi16(words, words)
}

/// AVX2 chroma of 4 blocks (8x2 pixels).
///
/// # Safety
/// Both row pointers must address at least 8 readable pixels and `output`
/// must address 8 writable chroma bytes.
#[inline]
#[target_feature(enable = "avx2,ssse3")]
unsafe fn chroma4_avx2(
    top: *const u8,
    bottom: *const u8,
    bgra: bool,
    context: &ChromaContext,
    x: usize,
    y: usize,
    output: *mut u8,
) {
    let top_rgb = load_rgb8(top, bgra);
    let bottom_rgb = load_rgb8(bottom, bgra);
    let red = _mm_add_epi32(
        pair_sums8(_mm256_cvtepu8_epi32(top_rgb.0)),
        pair_sums8(_mm256_cvtepu8_epi32(bottom_rgb.0)),
    );
    let green = _mm_add_epi32(
        pair_sums8(_mm256_cvtepu8_epi32(top_rgb.1)),
        pair_sums8(_mm256_cvtepu8_epi32(bottom_rgb.1)),
    );
    let blue = _mm_add_epi32(
        pair_sums8(_mm256_cvtepu8_epi32(top_rgb.2)),
        pair_sums8(_mm256_cvtepu8_epi32(bottom_rgb.2)),
    );
    let coefficients = context.coefficients;
    let cb = chroma4_component(
        red,
        green,
        blue,
        context,
        [coefficients.ur, coefficients.ug, coefficients.ub],
        x,
        y,
    );
    let cr = chroma4_component(
        red,
        green,
        blue,
        context,
        [coefficients.vr, coefficients.vg, coefficients.vb],
        x,
        y,
    );
    let cb_mask = _mm_setr_epi8(0, 1, 2, 3, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1);
    let cr_mask = _mm_setr_epi8(-1, -1, -1, -1, 0, 1, 2, 3, -1, -1, -1, -1, -1, -1, -1, -1);
    let pair = _mm_or_si128(_mm_shuffle_epi8(cb, cb_mask), _mm_shuffle_epi8(cr, cr_mask));
    let order = _mm_setr_epi8(0, 4, 1, 5, 2, 6, 3, 7, -1, -1, -1, -1, -1, -1, -1, -1);
    let final_bytes = _mm_shuffle_epi8(pair, order);
    _mm_storel_epi64(output.cast(), final_bytes);
}

/// AVX2 RGBA/BGRA -> NV12.
///
/// # Safety
/// The frame and output must have been validated by
/// [`crate::nv12::nv12_layout`], and the CPU must support AVX2 and SSSE3.
#[target_feature(enable = "avx2,ssse3")]
pub unsafe fn rgba_to_nv12_avx2(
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
    unsafe {
        for y in 0..height {
            let mut x = 0;
            while x + 8 <= width {
                luma8_avx2(
                    pointer.add(y * frame.stride + x * 4),
                    bgra,
                    coefficients,
                    effects,
                    x,
                    y,
                    out.add(y * width + x),
                );
                x += 8;
            }
            while x < width {
                let rgb = pixel_rgb(frame, x, y);
                let effect = effect_offset(effects, x as u32, y as u32);
                *out.add(y * width + x) = luma_pixel(coefficients, rgb, effect);
                x += 1;
            }
        }
        let has_effects = effects.dither.is_some() || effects.noise.enabled;
        let context = ChromaContext {
            coefficients,
            effects,
            has_effects,
        };
        for y in 0..height / 2 {
            let mut x = 0;
            while x + 8 <= width {
                chroma4_avx2(
                    pointer.add((y * 2) * frame.stride + x * 4),
                    pointer.add((y * 2 + 1) * frame.stride + x * 4),
                    bgra,
                    &context,
                    x,
                    y * 2,
                    out.add(width * height + y * width + x),
                );
                x += 8;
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

/// SSE4.1 RGBA/BGRA -> NV12: exact Q16 conversion with 4-pixel luma vectors and
/// portable chroma (the vector chroma kernel requires AVX2).
///
/// # Safety
/// The frame and output must have been validated by
/// [`crate::nv12::nv12_layout`], and the CPU must support SSE4.1 and SSSE3.
#[target_feature(enable = "sse4.1,ssse3")]
pub unsafe fn rgba_to_nv12_sse41(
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
    let red_offset: i8 = if bgra { 2 } else { 0 };
    let blue_offset: i8 = if bgra { 0 } else { 2 };
    let channel_mask = |offset: i8| -> __m128i {
        _mm_setr_epi8(
            offset,
            offset + 4,
            offset + 8,
            offset + 12,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
        )
    };
    let red_mask = channel_mask(red_offset);
    let green_mask = channel_mask(1);
    let blue_mask = channel_mask(blue_offset);
    let has_effects = effects.dither.is_some() || effects.noise.enabled;
    unsafe {
        for y in 0..height {
            let mut x = 0;
            while x + 4 <= width {
                let raw = _mm_loadu_si128(pointer.add(y * frame.stride + x * 4).cast());
                let red = _mm_cvtepu8_epi32(_mm_shuffle_epi8(raw, red_mask));
                let green = _mm_cvtepu8_epi32(_mm_shuffle_epi8(raw, green_mask));
                let blue = _mm_cvtepu8_epi32(_mm_shuffle_epi8(raw, blue_mask));
                let mut value = _mm_add_epi32(
                    _mm_mullo_epi32(red, _mm_set1_epi32(coefficients.yr)),
                    _mm_mullo_epi32(green, _mm_set1_epi32(coefficients.yg)),
                );
                value = _mm_add_epi32(
                    value,
                    _mm_mullo_epi32(blue, _mm_set1_epi32(coefficients.yb)),
                );
                value = _mm_add_epi32(
                    value,
                    _mm_set1_epi32((coefficients.y_offset << 16) + 32_768),
                );
                if has_effects {
                    let offsets = [
                        effect_offset(effects, x as u32, y as u32),
                        effect_offset(effects, x as u32 + 1, y as u32),
                        effect_offset(effects, x as u32 + 2, y as u32),
                        effect_offset(effects, x as u32 + 3, y as u32),
                    ];
                    value = _mm_add_epi32(value, _mm_loadu_si128(offsets.as_ptr().cast()));
                }
                value = _mm_srai_epi32::<16>(value);
                value = _mm_max_epi32(value, _mm_set1_epi32(coefficients.y_min));
                value = _mm_min_epi32(value, _mm_set1_epi32(coefficients.y_max));
                let words = _mm_packs_epi32(value, value);
                let bytes = _mm_packus_epi16(words, words);
                _mm_storeu_si32(out.add(y * width + x).cast(), bytes);
                x += 4;
            }
            while x < width {
                let rgb = pixel_rgb(frame, x, y);
                let effect = effect_offset(effects, x as u32, y as u32);
                *out.add(y * width + x) = luma_pixel(coefficients, rgb, effect);
                x += 1;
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
                let effect = effect_offset(effects, (x * 2) as u32, (y * 2) as u32);
                let (cb, cr) = chroma_block(coefficients, red, green, blue, effect);
                let offset = width * height + y * width + x * 2;
                *out.add(offset) = cb;
                *out.add(offset + 1) = cr;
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
    use liucast_codec::PixelFormat;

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
    fn blend_avx2_matches_portable_for_all_lengths_and_opacities() {
        if !(std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("sse4.1")
            && std::arch::is_x86_feature_detected!("ssse3"))
        {
            eprintln!("skipping blend_avx2 equivalence: CPU lacks avx2/sse4.1/ssse3");
            return;
        }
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
                // SAFETY: AVX2, SSE4.1 and SSSE3 detected above; slices hold
                // `pixels` whole pixels.
                let index = unsafe { blend_row_avx2(&source, &mut actual, opacity, 0) };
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
    fn blend_sse41_matches_portable_for_all_lengths_and_opacities() {
        if !(std::arch::is_x86_feature_detected!("sse4.1")
            && std::arch::is_x86_feature_detected!("ssse3"))
        {
            eprintln!("skipping blend_sse41 equivalence: CPU lacks sse4.1/ssse3");
            return;
        }
        for pixels in [0_usize, 1, 2, 3, 4, 5, 9, 16, 17, 33] {
            for opacity in [0_u8, 1, 64, 128, 200, 254, 255] {
                let source: Vec<u8> = (0..pixels * 4)
                    .map(|index| (index as u32).wrapping_mul(31).wrapping_add(5) as u8)
                    .collect();
                let destination: Vec<u8> = (0..pixels * 4)
                    .map(|index| (index as u32).wrapping_mul(71).wrapping_add(9) as u8)
                    .collect();
                let mut expected = destination.clone();
                crate::blend::blend_row_portable(&source, &mut expected, opacity);
                let mut actual = destination.clone();
                // SAFETY: SSE4.1 and SSSE3 detected above; slices hold `pixels`
                // whole pixels.
                let index = unsafe { blend_row_sse41(&source, &mut actual, opacity, 0) };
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
    fn nv12_avx2_and_sse41_match_portable_bit_for_bit() {
        if !(std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("sse4.1")
            && std::arch::is_x86_feature_detected!("ssse3"))
        {
            eprintln!("skipping nv12 SIMD equivalence: CPU lacks avx2/sse4.1/ssse3");
            return;
        }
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
            PixelEffects::default().with_noise(NoiseConfig {
                enabled: true,
                scale: 3,
                seed: 7,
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
                        let mut avx2 = vec![0_u8; expected.len()];
                        // SAFETY: features detected above and geometry validated
                        // by `rgba_to_nv12_portable` on the same frame.
                        unsafe {
                            rgba_to_nv12_avx2(&source, &coefficients, effects, &mut avx2);
                        }
                        assert_eq!(
                            avx2, expected,
                            "avx2 {width}x{height} {format:?} {space:?} {effects:?}"
                        );
                        let mut sse41 = vec![0_u8; expected.len()];
                        // SAFETY: features detected above and geometry validated
                        // by `rgba_to_nv12_portable` on the same frame.
                        unsafe {
                            rgba_to_nv12_sse41(&source, &coefficients, effects, &mut sse41);
                        }
                        assert_eq!(
                            sse41, expected,
                            "sse41 {width}x{height} {format:?} {space:?} {effects:?}"
                        );
                    }
                }
            }
        }
    }
}
