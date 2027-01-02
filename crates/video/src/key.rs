//! Chroma key, luma key and garbage matte for the widget/camera pipeline.
//!
//! The keyer works on packed 4-byte RGBA-family frames (`Rgba8`, `Bgra8`,
//! `Bgrx8`, `Rgbx8`) and writes a straight-alpha result: the colour is
//! decontaminated (spill suppression) and the alpha channel carries the matte.
//! Feed the result to [`crate::blend::blend_layer_into`] (straight alpha) or
//! call [`premultiply_keyed_frame`] and use [`crate::composite::Overlay`] with
//! `premultiplied = true` to composite without dark/coloured halos in the
//! 16:9 and 9:16 canvases.
//!
//! Chroma distance is computed in the BT.709 `Cb/Cr` plane with the exact Q16
//! coefficients from [`crate::color::ColorSpace::BT709_LIMITED`]. The matte is
//! deterministic integer math:
//!
//! ```text
//! dist2      = dCb^2 + dCr^2                     (0..~130050)
//! similarity = similarity * 2                    (0..200)
//! feather    = smoothness * 2                    (0..200)
//! alpha      = 0                                if dist2 <= similarity^2
//!            = 255                              if dist2 >= (similarity+feather)^2
//!            = (dist2 - similarity^2) * 255 / ((similarity+feather)^2 - similarity^2)
//! ```
//!
//! `// TODO(opt-hw):` the per-pixel Cb/Cr conversion and spill math are scalar;
//! vectorize with AVX2/NEON once measured, and consider a GPU key shader for a
//! future zero-copy pipeline.

use liucast_codec::{PixelFormat, RawVideoFrame};

use crate::color::ColorSpace;
use crate::scale::{ensure_rgba, validate_frame, CropRect, VideoError};

/// Luma key parameters (`threshold_lo..=threshold_hi` in 8-bit luma).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LumaKeyConfig {
    pub threshold_lo: u8,
    pub threshold_hi: u8,
    /// When true the key keeps pixels *below* `threshold_lo` instead.
    pub invert: bool,
}

/// Full chroma key configuration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChromaKeyConfig {
    /// Key color in RGB order (green screen default `[0, 177, 64]`).
    pub key_color: [u8; 3],
    /// Chroma tolerance `0..=100` (expands the fully transparent core).
    pub similarity: u8,
    /// Feather width `0..=100` (soft transition outside the core).
    pub smoothness: u8,
    /// Spill suppression strength `0..=100`.
    pub spill_suppression: u8,
    /// How much of the removed spill energy is redistributed to red/blue to
    /// preserve luma (`0..=100`).
    pub despill_luma_preserve: u8,
    /// Matte clip low (`0..=255`): alpha below this becomes 0.
    pub clip_black: u8,
    /// Matte clip high (`0..=255`): alpha above this becomes 255.
    pub clip_white: u8,
    /// Render the matte as opaque black/white instead of the keyed color.
    pub mask_view: bool,
    /// Optional luma key combined with the chroma matte.
    pub luma_key: Option<LumaKeyConfig>,
    /// Optional garbage matte applied before the key (alpha 0 outside).
    pub garbage_matte: Option<CropRect>,
}

impl Default for ChromaKeyConfig {
    fn default() -> Self {
        Self {
            key_color: [0, 177, 64],
            similarity: 40,
            smoothness: 20,
            spill_suppression: 80,
            despill_luma_preserve: 50,
            clip_black: 0,
            clip_white: 255,
            mask_view: false,
            luma_key: None,
            garbage_matte: None,
        }
    }
}

impl ChromaKeyConfig {
    /// Parses `#RRGGBB` or `RRGGBB`. Returns `None` on malformed input.
    pub fn parse_hex_color(text: &str) -> Option<[u8; 3]> {
        let trimmed = text.trim().trim_start_matches('#');
        if trimmed.len() != 6 {
            return None;
        }
        let red = u8::from_str_radix(trimmed.get(0..2)?, 16).ok()?;
        let green = u8::from_str_radix(trimmed.get(2..4)?, 16).ok()?;
        let blue = u8::from_str_radix(trimmed.get(4..6)?, 16).ok()?;
        Some([red, green, blue])
    }

    pub fn color_hex(&self) -> String {
        format!(
            "#{:02X}{:02X}{:02X}",
            self.key_color[0], self.key_color[1], self.key_color[2]
        )
    }

    /// Green-screen preset (`#00B140`).
    pub fn green() -> Self {
        Self {
            key_color: [0, 177, 64],
            ..Self::default()
        }
    }

    /// Blue-screen preset (`#0047BB`).
    pub fn blue() -> Self {
        Self {
            key_color: [0, 71, 187],
            ..Self::default()
        }
    }
}

#[inline]
fn chroma_coordinates(red: u8, green: u8, blue: u8) -> (i32, i32) {
    let c = ColorSpace::BT709_LIMITED.coefficients();
    let r = i32::from(red);
    let g = i32::from(green);
    let b = i32::from(blue);
    let cb = (c.ur * r + c.ug * g + c.ub * b + (128 << 16) + 32_768) >> 16;
    let cr = (c.vr * r + c.vg * g + c.vb * b + (128 << 16) + 32_768) >> 16;
    (cb.clamp(0, 255), cr.clamp(0, 255))
}

#[inline]
fn luma_value(red: u8, green: u8, blue: u8) -> i32 {
    let c = ColorSpace::BT709_LIMITED.coefficients();
    let value = c.yr * i32::from(red)
        + c.yg * i32::from(green)
        + c.yb * i32::from(blue)
        + (c.y_offset << 16)
        + 32_768;
    (value >> 16).clamp(0, 255)
}

/// Applies a luma key in place, writing straight alpha from BT.709 luma.
pub fn apply_luma_key(frame: &mut RawVideoFrame, config: &LumaKeyConfig) -> Result<(), VideoError> {
    ensure_rgba(frame)?;
    validate_frame(frame)?;
    let low = i32::from(config.threshold_lo);
    let high = i32::from(config.threshold_hi).max(low + 1);
    let blue_first = frame.format.is_blue_first();
    for y in 0..frame.height as usize {
        let row = y * frame.stride;
        for x in 0..frame.width as usize {
            let offset = row + x * 4;
            let (red, green, blue) = if blue_first {
                (
                    frame.data[offset + 2],
                    frame.data[offset + 1],
                    frame.data[offset],
                )
            } else {
                (
                    frame.data[offset],
                    frame.data[offset + 1],
                    frame.data[offset + 2],
                )
            };
            let luma = luma_value(red, green, blue);
            let alpha = if config.invert {
                if luma >= high {
                    0
                } else if luma <= low {
                    255
                } else {
                    (high - luma) * 255 / (high - low)
                }
            } else if luma <= low {
                0
            } else if luma >= high {
                255
            } else {
                (luma - low) * 255 / (high - low)
            };
            frame.data[offset + 3] = alpha.clamp(0, 255) as u8;
        }
    }
    frame.format = match frame.format {
        PixelFormat::Bgrx8 => PixelFormat::Bgra8,
        PixelFormat::Rgbx8 => PixelFormat::Rgba8,
        format => format,
    };
    Ok(())
}

/// Applies the chroma key in place. RGBX/BGRX become RGBA/BGRA once the
/// padding bytes have been replaced with straight alpha.
///
/// The colour channels are decontaminated even where alpha is 0 so later
/// scaling/blending does not bleed key colour into the edge.
pub fn apply_chroma_key(
    frame: &mut RawVideoFrame,
    config: &ChromaKeyConfig,
) -> Result<(), VideoError> {
    ensure_rgba(frame)?;
    validate_frame(frame)?;
    let (key_cb, key_cr) = chroma_coordinates(
        config.key_color[0],
        config.key_color[1],
        config.key_color[2],
    );
    let similarity = i32::from(config.similarity.min(100)) * 2;
    let feather = i32::from(config.smoothness.min(100)) * 2;
    let similarity2 = similarity * similarity;
    let upper = similarity + feather;
    let upper2 = upper * upper;
    let span2 = (upper2 - similarity2).max(1);
    let spill = i32::from(config.spill_suppression.min(100));
    let luma_preserve = i32::from(config.despill_luma_preserve.min(100));
    let clip_black = i32::from(config.clip_black);
    let clip_white = i32::from(config.clip_white).max(clip_black + 1);
    let clip_span = (clip_white - clip_black).max(1);
    let blue_first = frame.format.is_blue_first();
    let key_is_green = {
        // Spill target is the dominant channel of the key colour.
        let [r, g, b] = config.key_color;
        g >= r && g >= b
    };
    let key_is_blue = {
        let [r, g, b] = config.key_color;
        b >= r && b >= g && !key_is_green
    };
    let coefficients = ColorSpace::BT709_LIMITED.coefficients();
    let width = frame.width as usize;
    let height = frame.height as usize;
    let stride = frame.stride;
    for y in 0..height {
        let row = y * stride;
        for x in 0..width {
            let offset = row + x * 4;
            let (red, green, blue) = if blue_first {
                (
                    frame.data[offset + 2],
                    frame.data[offset + 1],
                    frame.data[offset],
                )
            } else {
                (
                    frame.data[offset],
                    frame.data[offset + 1],
                    frame.data[offset + 2],
                )
            };
            let (cb, cr) = chroma_coordinates(red, green, blue);
            let dcb = cb - key_cb;
            let dcr = cr - key_cr;
            let dist2 = dcb * dcb + dcr * dcr;
            let mut alpha = if dist2 <= similarity2 {
                0
            } else if dist2 >= upper2 {
                255
            } else {
                ((dist2 - similarity2) * 255 / span2).clamp(0, 255)
            };
            // Spill suppression / decontamination.
            let mut r_out = i32::from(red);
            let mut g_out = i32::from(green);
            let mut b_out = i32::from(blue);
            if spill > 0 {
                let (limit, channel_is_green) = if key_is_green {
                    (((r_out + b_out) / 2).max(r_out).min(b_out.max(r_out)), true)
                } else if key_is_blue {
                    (((r_out + g_out) / 2), false)
                } else {
                    (0, false)
                };
                if channel_is_green && g_out > limit {
                    let delta = g_out - limit;
                    g_out -= delta * spill / 100;
                    if luma_preserve > 0 {
                        // Redistribute the removed luma between red and blue
                        // so the overall luminance stays flat:
                        // x = delta * yg * preserve / ((yr + yb) * 100)
                        let x = delta * coefficients.yg * luma_preserve
                            / ((coefficients.yr + coefficients.yb).max(1) * 100);
                        r_out = (r_out + x).min(255);
                        b_out = (b_out + x).min(255);
                    }
                } else if key_is_blue && !channel_is_green && b_out > limit {
                    let delta = b_out - limit;
                    b_out -= delta * spill / 100;
                    if luma_preserve > 0 {
                        let x = delta * coefficients.yb * luma_preserve
                            / ((coefficients.yr + coefficients.yg).max(1) * 100);
                        r_out = (r_out + x).min(255);
                        g_out = (g_out + x).min(255);
                    }
                }
            }
            // Matte clip.
            if alpha < clip_black {
                alpha = 0;
            } else if alpha > clip_white {
                alpha = 255;
            } else {
                alpha = (alpha - clip_black) * 255 / clip_span;
            }
            // Optional luma key.
            if let Some(luma_key) = config.luma_key {
                let low = i32::from(luma_key.threshold_lo);
                let high = i32::from(luma_key.threshold_hi).max(low + 1);
                let luma = luma_value(red, green, blue);
                let luma_alpha = if luma_key.invert {
                    if luma >= high {
                        0
                    } else if luma <= low {
                        255
                    } else {
                        (high - luma) * 255 / (high - low)
                    }
                } else if luma <= low {
                    0
                } else if luma >= high {
                    255
                } else {
                    (luma - low) * 255 / (high - low)
                };
                alpha = alpha.min(luma_alpha.clamp(0, 255));
            }
            // Garbage matte: hard crop before the key.
            if let Some(matte) = config.garbage_matte {
                let inside = x >= matte.x as usize
                    && y >= matte.y as usize
                    && x - (matte.x as usize) < matte.width as usize
                    && y - (matte.y as usize) < matte.height as usize;
                if !inside {
                    alpha = 0;
                }
            }
            let alpha = alpha.clamp(0, 255) as u8;
            let (final_r, final_g, final_b) = if config.mask_view {
                (alpha, alpha, alpha)
            } else {
                (
                    r_out.clamp(0, 255) as u8,
                    g_out.clamp(0, 255) as u8,
                    b_out.clamp(0, 255) as u8,
                )
            };
            let final_alpha = if config.mask_view { 255 } else { alpha };
            if blue_first {
                frame.data[offset] = final_b;
                frame.data[offset + 1] = final_g;
                frame.data[offset + 2] = final_r;
            } else {
                frame.data[offset] = final_r;
                frame.data[offset + 1] = final_g;
                frame.data[offset + 2] = final_b;
            }
            frame.data[offset + 3] = final_alpha;
        }
    }
    frame.format = match frame.format {
        PixelFormat::Bgrx8 => PixelFormat::Bgra8,
        PixelFormat::Rgbx8 => PixelFormat::Rgba8,
        format => format,
    };
    Ok(())
}

/// Premultiplies the keyed frame (straight alpha -> premultiplied) so it can
/// be composited with [`crate::composite::Overlay::premultiplied`] without
/// halos. The padding byte of `BGRX8`/`RGBX8` is left untouched (those formats
/// are opaque and should not be keyed).
pub fn premultiply_keyed_frame(frame: &mut RawVideoFrame) -> Result<(), VideoError> {
    apply_keyed_alpha(frame, false)
}

/// Composites straight alpha over opaque black without allocating another frame.
pub fn flatten_keyed_frame(frame: &mut RawVideoFrame) -> Result<(), VideoError> {
    apply_keyed_alpha(frame, true)
}

fn apply_keyed_alpha(frame: &mut RawVideoFrame, opaque: bool) -> Result<(), VideoError> {
    ensure_rgba(frame)?;
    validate_frame(frame)?;
    if frame.format.has_padding_byte() {
        return Err(VideoError::UnsupportedFormat(frame.format));
    }
    for y in 0..frame.height as usize {
        let row = y * frame.stride;
        for chunk in frame.data[row..row + frame.width as usize * 4]
            .as_chunks_mut::<4>()
            .0
        {
            let alpha = chunk[3];
            chunk[0] = crate::blend::mul255(chunk[0], alpha);
            chunk[1] = crate::blend::mul255(chunk[1], alpha);
            chunk[2] = crate::blend::mul255(chunk[2], alpha);
            if opaque {
                chunk[3] = 255;
            }
        }
    }
    Ok(())
}

/// Convenience: builds a 1x1 solid frame (useful in tests and mock widgets).
pub fn solid_frame(width: u32, height: u32, format: PixelFormat, pixel: [u8; 4]) -> RawVideoFrame {
    let stride = width as usize * 4;
    let mut data = Vec::with_capacity(stride * height as usize);
    for _ in 0..width * height {
        data.extend_from_slice(&pixel);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(frame: &RawVideoFrame, x: usize, y: usize) -> [u8; 4] {
        let offset = y * frame.stride + x * 4;
        [
            frame.data[offset],
            frame.data[offset + 1],
            frame.data[offset + 2],
            frame.data[offset + 3],
        ]
    }

    fn set_pixel(frame: &mut RawVideoFrame, x: usize, y: usize, pixel: [u8; 4], blue_first: bool) {
        let offset = y * frame.stride + x * 4;
        if blue_first {
            frame.data[offset] = pixel[2];
            frame.data[offset + 1] = pixel[1];
            frame.data[offset + 2] = pixel[0];
        } else {
            frame.data[offset] = pixel[0];
            frame.data[offset + 1] = pixel[1];
            frame.data[offset + 2] = pixel[2];
        }
        frame.data[offset + 3] = pixel[3];
    }

    #[test]
    fn green_screen_becomes_transparent_and_subject_opaque() {
        let mut frame = solid_frame(4, 2, PixelFormat::Rgba8, [0, 177, 64, 255]);
        set_pixel(&mut frame, 1, 0, [200, 30, 30, 255], false);
        set_pixel(&mut frame, 2, 1, [30, 30, 200, 255], false);
        let config = ChromaKeyConfig::green();
        apply_chroma_key(&mut frame, &config).unwrap();
        // Pure key color: fully transparent.
        assert_eq!(pixel(&frame, 0, 0)[3], 0);
        assert_eq!(pixel(&frame, 3, 1)[3], 0);
        // Subject pixels: fully opaque.
        let red = pixel(&frame, 1, 0);
        assert_eq!(red[3], 255);
        assert!(red[0] > 150, "red pixel should survive: {red:?}");
        let blue = pixel(&frame, 2, 1);
        assert_eq!(blue[3], 255);
        assert!(blue[2] > 150, "blue pixel should survive: {blue:?}");
    }

    #[test]
    fn soft_edge_gives_intermediate_alpha() {
        // One row: pure green -> blended edge -> pure red.
        let mut frame = solid_frame(3, 1, PixelFormat::Rgba8, [0, 0, 0, 255]);
        set_pixel(&mut frame, 0, 0, [0, 177, 64, 255], false);
        // Mix green and red roughly 50/50 in chroma.
        set_pixel(&mut frame, 1, 0, [128, 100, 64, 255], false);
        set_pixel(&mut frame, 2, 0, [240, 30, 240, 255], false);
        let config = ChromaKeyConfig {
            similarity: 20,
            smoothness: 60,
            mask_view: false,
            ..ChromaKeyConfig::green()
        };
        apply_chroma_key(&mut frame, &config).unwrap();
        let transparent = pixel(&frame, 0, 0)[3];
        let edge = pixel(&frame, 1, 0)[3];
        let opaque = pixel(&frame, 2, 0)[3];
        assert_eq!(transparent, 0);
        assert!(
            edge > 0 && edge < 255,
            "edge alpha must be feathered: {edge}"
        );
        assert_eq!(opaque, 255);
    }

    #[test]
    fn mask_view_shows_matte_as_opaque_grey() {
        let mut frame = solid_frame(2, 1, PixelFormat::Rgba8, [0, 177, 64, 255]);
        set_pixel(&mut frame, 1, 0, [200, 30, 30, 255], false);
        let config = ChromaKeyConfig {
            mask_view: true,
            ..ChromaKeyConfig::green()
        };
        apply_chroma_key(&mut frame, &config).unwrap();
        let background = pixel(&frame, 0, 0);
        assert_eq!(background, [0, 0, 0, 255]);
        let subject = pixel(&frame, 1, 0);
        assert_eq!(subject, [255, 255, 255, 255]);
    }

    #[test]
    fn spill_suppression_reduces_green_fringe_and_preserves_luma() {
        // Slightly green-contaminated foreground: R=120 G=170 B=90.
        let mut frame = solid_frame(1, 1, PixelFormat::Rgba8, [120, 170, 90, 255]);
        let config = ChromaKeyConfig {
            similarity: 10,
            smoothness: 5,
            spill_suppression: 100,
            despill_luma_preserve: 100,
            ..ChromaKeyConfig::green()
        };
        apply_chroma_key(&mut frame, &config).unwrap();
        let output = pixel(&frame, 0, 0);
        let luma_before = luma_value(120, 170, 90);
        let luma_after = luma_value(output[0], output[1], output[2]);
        assert!(
            output[1] < 170,
            "green channel should be limited: {output:?}"
        );
        // Spill limit for green is max(R, B) = 120.
        assert!(output[1] <= 121, "green should be clamped: {output:?}");
        assert!(
            (luma_after - luma_before).abs() <= 2,
            "luma preserved: before={luma_before} after={luma_after} out={output:?}"
        );
    }

    #[test]
    fn standalone_luma_key_writes_alpha_from_luma() {
        let mut frame = solid_frame(2, 1, PixelFormat::Rgba8, [0, 0, 0, 255]);
        set_pixel(&mut frame, 0, 0, [0, 0, 0, 255], false);
        set_pixel(&mut frame, 1, 0, [255, 255, 255, 255], false);
        apply_luma_key(
            &mut frame,
            &LumaKeyConfig {
                threshold_lo: 32,
                threshold_hi: 96,
                invert: false,
            },
        )
        .unwrap();
        assert_eq!(pixel(&frame, 0, 0)[3], 0);
        assert_eq!(pixel(&frame, 1, 0)[3], 255);
    }

    #[test]
    fn luma_key_and_inverse_thresholds() {
        let mut frame = solid_frame(4, 1, PixelFormat::Rgba8, [0, 0, 0, 255]);
        set_pixel(&mut frame, 0, 0, [0, 0, 0, 255], false);
        set_pixel(&mut frame, 1, 0, [64, 64, 64, 255], false);
        set_pixel(&mut frame, 2, 0, [128, 128, 128, 255], false);
        set_pixel(&mut frame, 3, 0, [230, 230, 230, 255], false);
        let config = ChromaKeyConfig {
            key_color: [255, 0, 255],
            similarity: 0,
            smoothness: 0,
            spill_suppression: 0,
            luma_key: Some(LumaKeyConfig {
                threshold_lo: 30,
                threshold_hi: 100,
                invert: false,
            }),
            ..ChromaKeyConfig::default()
        };
        apply_chroma_key(&mut frame, &config).unwrap();
        assert_eq!(pixel(&frame, 0, 0)[3], 0, "dark below lo is keyed out");
        let mid_low = pixel(&frame, 1, 0)[3];
        assert!(mid_low > 0 && mid_low < 255, "ramp alpha={mid_low}");
        assert_eq!(pixel(&frame, 2, 0)[3], 255);
        assert_eq!(pixel(&frame, 3, 0)[3], 255);
        // Inverted luma key keeps dark pixels and removes bright ones.
        let mut inverted = solid_frame(1, 1, PixelFormat::Rgba8, [230, 230, 230, 255]);
        let invert_config = ChromaKeyConfig {
            luma_key: Some(LumaKeyConfig {
                threshold_lo: 30,
                threshold_hi: 100,
                invert: true,
            }),
            ..config
        };
        apply_chroma_key(&mut inverted, &invert_config).unwrap();
        assert_eq!(pixel(&inverted, 0, 0)[3], 0);
    }

    #[test]
    fn garbage_matte_zeroes_outside_rectangle() {
        let mut frame = solid_frame(4, 4, PixelFormat::Rgba8, [220, 10, 10, 255]);
        let config = ChromaKeyConfig {
            key_color: [0, 255, 0],
            similarity: 0,
            smoothness: 0,
            spill_suppression: 0,
            garbage_matte: Some(CropRect {
                x: 1,
                y: 1,
                width: 2,
                height: 2,
            }),
            ..ChromaKeyConfig::default()
        };
        apply_chroma_key(&mut frame, &config).unwrap();
        assert_eq!(pixel(&frame, 0, 0)[3], 0);
        assert_eq!(pixel(&frame, 3, 3)[3], 0);
        assert_eq!(pixel(&frame, 1, 1)[3], 255);
        assert_eq!(pixel(&frame, 2, 2)[3], 255);
    }

    #[test]
    fn bgra_key_matches_rgba_key() {
        let rgba = solid_frame(3, 2, PixelFormat::Rgba8, [0, 177, 64, 255]);
        let mut bgra = solid_frame(3, 2, PixelFormat::Bgra8, [0, 0, 0, 255]);
        // Put the same colors in BGRA order.
        for y in 0..2 {
            for x in 0..3 {
                let [r, g, b, a] = pixel(&rgba, x, y);
                set_pixel(&mut bgra, x, y, [r, g, b, a], true);
            }
        }
        let config = ChromaKeyConfig::green();
        let mut rgba_keyed = rgba.clone();
        apply_chroma_key(&mut rgba_keyed, &config).unwrap();
        apply_chroma_key(&mut bgra, &config).unwrap();
        for y in 0..2 {
            for x in 0..3 {
                let [r, g, b, a] = pixel(&rgba_keyed, x, y);
                assert_eq!(pixel(&bgra, x, y), [b, g, r, a]);
            }
        }
    }

    #[test]
    fn premultiply_matches_blend_math_and_rejects_padding_formats() {
        let mut frame = solid_frame(2, 1, PixelFormat::Rgba8, [200, 100, 50, 128]);
        premultiply_keyed_frame(&mut frame).unwrap();
        let out = pixel(&frame, 0, 0);
        assert_eq!(out[0], crate::blend::mul255(200, 128));
        assert_eq!(out[1], crate::blend::mul255(100, 128));
        assert_eq!(out[2], crate::blend::mul255(50, 128));
        assert_eq!(out[3], 128);
        let mut bgrx = solid_frame(2, 1, PixelFormat::Bgrx8, [1, 2, 3, 0]);
        assert!(matches!(
            premultiply_keyed_frame(&mut bgrx),
            Err(VideoError::UnsupportedFormat(PixelFormat::Bgrx8))
        ));
    }

    #[test]
    fn hex_color_parsing_round_trips() {
        assert_eq!(
            ChromaKeyConfig::parse_hex_color("#00B140"),
            Some([0, 177, 64])
        );
        assert_eq!(
            ChromaKeyConfig::parse_hex_color("FF0080"),
            Some([255, 0, 128])
        );
        assert_eq!(ChromaKeyConfig::parse_hex_color("#00B14"), None);
        assert_eq!(ChromaKeyConfig::parse_hex_color("zzzzzz"), None);
        assert_eq!(ChromaKeyConfig::blue().color_hex(), "#0047BB");
    }

    #[test]
    fn blue_screen_key_works() {
        let mut frame = solid_frame(2, 1, PixelFormat::Rgba8, [0, 71, 187, 255]);
        set_pixel(&mut frame, 1, 0, [220, 180, 40, 255], false);
        apply_chroma_key(&mut frame, &ChromaKeyConfig::blue()).unwrap();
        assert_eq!(pixel(&frame, 0, 0)[3], 0);
        let subject = pixel(&frame, 1, 0);
        assert_eq!(subject[3], 255);
        assert!(subject[0] > 150 && subject[1] > 120, "{subject:?}");
    }
}
#[test]
fn flatten_preserves_buffer_stride_and_matches_black_composition() {
    let mut frame = solid_frame(1, 2, PixelFormat::Bgra8, [0; 4]);
    frame.stride = 8;
    frame.data = vec![201, 101, 51, 128, 1, 2, 3, 4, 255, 19, 5, 0];
    let mut reference = solid_frame(1, 2, PixelFormat::Bgra8, [0, 0, 0, 255]);
    crate::blend_layer_into(&frame, 255, 0, 0, &mut reference).unwrap();
    let buffer = frame.data.as_ptr();
    flatten_keyed_frame(&mut frame).unwrap();
    assert_eq!(frame.data.as_ptr(), buffer);
    assert_eq!(frame.stride, 8);
    assert_eq!(&frame.data[..4], &reference.data[..4]);
    assert_eq!(&frame.data[4..8], &[1, 2, 3, 4]);
    assert_eq!(&frame.data[8..], &reference.data[4..]);
}
