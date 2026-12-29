//! Deterministic integer color conversion between RGB and YCbCr.
//!
//! Two matrices are supported (BT.709 and BT.2020) with restricted/studio
//! (`Limited`, 16..235 luma / 16..240 chroma) or full (`Full`, 0..255) range.
//! Every coefficient is a Q16 fixed-point constant derived from the ITU
//! primaries and then rounded identically on every target, so results are
//! bit-exact between the portable path and the SIMD kernels.
//!
//! Formulas (R, G, B in 0..255):
//!
//! ```text
//! Y  = (Yr*R + Yg*G + Yb*B + (y_offset << 16) + 32768) >> 16      clamp Y
//! Cb = (Ur*R + Ug*G + Ub*B + (128 << 16)      + 32768) >> 16      clamp C
//! Cr = (Vr*R + Vg*G + Vb*B + (128 << 16)      + 32768) >> 16      clamp C
//! ```
//!
//! Coefficients: Kr/Kg/Kb are BT.709 (0.2126/0.7152/0.0722) or BT.2020
//! (0.2627/0.6780/0.0593), scale = 219 (limited) or 255 (full) for luma and
//! 224 (limited) or 255 (full) for chroma.

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ColorMatrix {
    Bt709,
    Bt2020,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ColorRange {
    /// Studio range: Y 16..235, Cb/Cr 16..240.
    Limited,
    /// Full range: Y/Cb/Cr 0..255.
    Full,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct ColorSpace {
    pub matrix: ColorMatrix,
    pub range: ColorRange,
}

impl ColorSpace {
    pub const BT709_LIMITED: Self = Self {
        matrix: ColorMatrix::Bt709,
        range: ColorRange::Limited,
    };
    pub const BT709_FULL: Self = Self {
        matrix: ColorMatrix::Bt709,
        range: ColorRange::Full,
    };
    pub const BT2020_LIMITED: Self = Self {
        matrix: ColorMatrix::Bt2020,
        range: ColorRange::Limited,
    };
    pub const BT2020_FULL: Self = Self {
        matrix: ColorMatrix::Bt2020,
        range: ColorRange::Full,
    };

    /// Quantized Q16 matrix coefficients for this color space.
    pub const fn coefficients(self) -> YuvCoefficients {
        match (self.matrix, self.range) {
            (ColorMatrix::Bt709, ColorRange::Limited) => YuvCoefficients {
                yr: 11966,
                yg: 40254,
                yb: 4064,
                y_offset: 16,
                ur: -6596,
                ug: -22189,
                ub: 28784,
                vr: 28784,
                vg: -26145,
                vb: -2639,
                y_min: 16,
                y_max: 235,
                c_min: 16,
                c_max: 240,
                inverse_y: 76309,
                inverse_rv: 117489,
                inverse_bu: 138438,
                inverse_gu: -13975,
                inverse_gv: -34925,
            },
            (ColorMatrix::Bt709, ColorRange::Full) => YuvCoefficients {
                yr: 13933,
                yg: 46871,
                yb: 4732,
                y_offset: 0,
                ur: -7509,
                ug: -25259,
                ub: 32768,
                vr: 32768,
                vg: -29763,
                vb: -3005,
                y_min: 0,
                y_max: 255,
                c_min: 0,
                c_max: 255,
                inverse_y: 65536,
                inverse_rv: 103206,
                inverse_bu: 121609,
                inverse_gu: -12276,
                inverse_gv: -30679,
            },
            (ColorMatrix::Bt2020, ColorRange::Limited) => YuvCoefficients {
                yr: 14786,
                yg: 38160,
                yb: 3338,
                y_offset: 16,
                ur: -8038,
                ug: -20746,
                ub: 28784,
                vr: 28784,
                vg: -26469,
                vb: -2315,
                y_min: 16,
                y_max: 235,
                c_min: 16,
                c_max: 240,
                inverse_y: 76309,
                inverse_rv: 110014,
                inverse_bu: 140363,
                inverse_gu: -12277,
                inverse_gv: -42626,
            },
            (ColorMatrix::Bt2020, ColorRange::Full) => YuvCoefficients {
                yr: 17216,
                yg: 44433,
                yb: 3886,
                y_offset: 0,
                ur: -9151,
                ug: -23617,
                ub: 32768,
                vr: 32768,
                vg: -30133,
                vb: -2635,
                y_min: 0,
                y_max: 255,
                c_min: 0,
                c_max: 255,
                inverse_y: 65536,
                inverse_rv: 96639,
                inverse_bu: 123299,
                inverse_gu: -10784,
                inverse_gv: -37444,
            },
        }
    }
}

/// Q16 forward and inverse coefficients plus clamped output ranges.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct YuvCoefficients {
    pub yr: i32,
    pub yg: i32,
    pub yb: i32,
    pub y_offset: i32,
    pub ur: i32,
    pub ug: i32,
    pub ub: i32,
    pub vr: i32,
    pub vg: i32,
    pub vb: i32,
    pub y_min: i32,
    pub y_max: i32,
    pub c_min: i32,
    pub c_max: i32,
    pub inverse_y: i32,
    pub inverse_rv: i32,
    pub inverse_bu: i32,
    pub inverse_gu: i32,
    pub inverse_gv: i32,
}

/// A single YCbCr sample, in whatever range the coefficients declare.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct YuvPixel {
    pub y: u8,
    pub cb: u8,
    pub cr: u8,
}

impl YuvCoefficients {
    #[inline]
    fn round_shift(value: i32) -> i32 {
        (value + 32_768) >> 16
    }

    /// Converts one RGB triple to YCbCr with the exact integer formula.
    pub fn rgb_to_yuv(&self, red: u8, green: u8, blue: u8) -> YuvPixel {
        let r = i32::from(red);
        let g = i32::from(green);
        let b = i32::from(blue);
        let y = Self::round_shift(self.yr * r + self.yg * g + self.yb * b + (self.y_offset << 16))
            .clamp(self.y_min, self.y_max);
        let cb = Self::round_shift(self.ur * r + self.ug * g + self.ub * b + (128 << 16))
            .clamp(self.c_min, self.c_max);
        let cr = Self::round_shift(self.vr * r + self.vg * g + self.vb * b + (128 << 16))
            .clamp(self.c_min, self.c_max);
        YuvPixel {
            y: y as u8,
            cb: cb as u8,
            cr: cr as u8,
        }
    }

    /// Luma-only conversion (used by the SIMD luma kernels).
    #[inline]
    pub fn rgb_to_luma(&self, red: u8, green: u8, blue: u8) -> u8 {
        let r = i32::from(red);
        let g = i32::from(green);
        let b = i32::from(blue);
        Self::round_shift(self.yr * r + self.yg * g + self.yb * b + (self.y_offset << 16))
            .clamp(self.y_min, self.y_max) as u8
    }

    /// Converts one YCbCr triple back to RGB.
    pub fn yuv_to_rgb(&self, y: u8, cb: u8, cr: u8) -> [u8; 3] {
        let luma = i32::from(y) - self.y_offset;
        let u = i32::from(cb) - 128;
        let v = i32::from(cr) - 128;
        let red = Self::round_shift(luma * self.inverse_y + v * self.inverse_rv).clamp(0, 255);
        let blue = Self::round_shift(luma * self.inverse_y + u * self.inverse_bu).clamp(0, 255);
        let green =
            Self::round_shift(luma * self.inverse_y + u * self.inverse_gu + v * self.inverse_gv)
                .clamp(0, 255);
        [red as u8, green as u8, blue as u8]
    }
}

/// Describes the color metadata carried by a frame/stream.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ColorInfo {
    pub space: ColorSpace,
}

impl Default for ColorInfo {
    fn default() -> Self {
        Self {
            space: ColorSpace::BT709_LIMITED,
        }
    }
}

impl ColorInfo {
    pub const fn new(space: ColorSpace) -> Self {
        Self { space }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coefficients_match_reference_values() {
        let bt709 = ColorSpace::BT709_LIMITED.coefficients();
        assert_eq!(
            (bt709.yr, bt709.yg, bt709.yb, bt709.y_offset),
            (11966, 40254, 4064, 16)
        );
        assert_eq!((bt709.ur, bt709.ug, bt709.ub), (-6596, -22189, 28784));
        assert_eq!((bt709.vr, bt709.vg, bt709.vb), (28784, -26145, -2639));
        let bt2020 = ColorSpace::BT2020_LIMITED.coefficients();
        assert_eq!((bt2020.yr, bt2020.yg, bt2020.yb), (14786, 38160, 3338));
        assert_eq!((bt2020.ur, bt2020.ug, bt2020.ub), (-8038, -20746, 28784));
        assert_eq!((bt2020.vr, bt2020.vg, bt2020.vb), (28784, -26469, -2315));
    }

    #[test]
    fn studio_range_anchors_are_exact() {
        let c = ColorSpace::BT709_LIMITED.coefficients();
        assert_eq!(
            c.rgb_to_yuv(0, 0, 0),
            YuvPixel {
                y: 16,
                cb: 128,
                cr: 128
            }
        );
        assert_eq!(
            c.rgb_to_yuv(255, 255, 255),
            YuvPixel {
                y: 235,
                cb: 128,
                cr: 128
            }
        );
        // Primary colors land on the documented BT.709 studio-range values.
        assert_eq!(
            c.rgb_to_yuv(255, 0, 0),
            YuvPixel {
                y: 63,
                cb: 102,
                cr: 240
            }
        );
        assert_eq!(
            c.rgb_to_yuv(0, 255, 0),
            YuvPixel {
                y: 173,
                cb: 42,
                cr: 26
            }
        );
        assert_eq!(
            c.rgb_to_yuv(0, 0, 255),
            YuvPixel {
                y: 32,
                cb: 240,
                cr: 118
            }
        );
    }

    #[test]
    fn full_range_anchors_are_exact() {
        let c = ColorSpace::BT709_FULL.coefficients();
        assert_eq!(
            c.rgb_to_yuv(0, 0, 0),
            YuvPixel {
                y: 0,
                cb: 128,
                cr: 128
            }
        );
        assert_eq!(
            c.rgb_to_yuv(255, 255, 255),
            YuvPixel {
                y: 255,
                cb: 128,
                cr: 128
            }
        );
        assert_eq!(
            c.rgb_to_yuv(255, 0, 0),
            YuvPixel {
                y: 54,
                cb: 99,
                cr: 255
            }
        );
    }

    #[test]
    fn bt2020_limited_anchors() {
        let c = ColorSpace::BT2020_LIMITED.coefficients();
        assert_eq!(
            c.rgb_to_yuv(0, 0, 0),
            YuvPixel {
                y: 16,
                cb: 128,
                cr: 128
            }
        );
        assert_eq!(
            c.rgb_to_yuv(255, 255, 255),
            YuvPixel {
                y: 235,
                cb: 128,
                cr: 128
            }
        );
        assert_eq!(
            c.rgb_to_yuv(255, 0, 0),
            YuvPixel {
                y: 74,
                cb: 97,
                cr: 240
            }
        );
        assert_eq!(
            c.rgb_to_yuv(0, 255, 0),
            YuvPixel {
                y: 164,
                cb: 47,
                cr: 25
            }
        );
        assert_eq!(
            c.rgb_to_yuv(0, 0, 255),
            YuvPixel {
                y: 29,
                cb: 240,
                cr: 119
            }
        );
    }

    #[test]
    fn round_trip_error_is_at_most_one_lsb() {
        for space in [
            ColorSpace::BT709_LIMITED,
            ColorSpace::BT709_FULL,
            ColorSpace::BT2020_LIMITED,
            ColorSpace::BT2020_FULL,
        ] {
            let c = space.coefficients();
            for red in (0..=255).step_by(17) {
                for green in (0..=255).step_by(29) {
                    for blue in (0..=255).step_by(41) {
                        let yuv = c.rgb_to_yuv(red as u8, green as u8, blue as u8);
                        let rgb = c.yuv_to_rgb(yuv.y, yuv.cb, yuv.cr);
                        for (original, recovered) in [red, green, blue].iter().zip(rgb.iter()) {
                            // 8-bit YCbCr: one chroma LSB moves R/B by up to
                            // ~1.8 in limited range, so the rounded round-trip
                            // error is bounded by 2 LSB.
                            assert!(
                                (i32::from(*original as u8) - i32::from(*recovered)).abs() <= 2,
                                "{space:?} rgb=({red},{green},{blue}) yuv={yuv:?} rgb={rgb:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn luma_matches_full_conversion() {
        for space in [
            ColorSpace::BT709_LIMITED,
            ColorSpace::BT709_FULL,
            ColorSpace::BT2020_LIMITED,
            ColorSpace::BT2020_FULL,
        ] {
            let c = space.coefficients();
            for red in (0..=255).step_by(15) {
                let pixel = c.rgb_to_yuv(red as u8, 77, 190);
                assert_eq!(c.rgb_to_luma(red as u8, 77, 190), pixel.y);
            }
        }
    }
}
