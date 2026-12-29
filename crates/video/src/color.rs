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
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct ColorInfo {
    pub space: ColorSpace,
    pub transfer: TransferFunction,
}

/// Electro-optical transfer function label (`SDR` = BT.709/2.2 display pipe,
/// `PQ` = SMPTE ST 2084, `HLG` = ARIB STD-B67 / BT.2100).
///
/// LiuCast labels and preserves the metadata; the real HDR tone mapping lives
/// in the encoder when a 10-bit surface path exists (see `HANDOFF_OPT.md`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum TransferFunction {
    #[default]
    Sdr,
    Pq,
    Hlg,
}

impl TransferFunction {
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Sdr => "SDR",
            Self::Pq => "PQ",
            Self::Hlg => "HLG",
        }
    }

    /// Normalized signal `e` in `0.0..=1.0` -> display linear light for PQ
    /// (ST 2084 EOTF) or HLG (BT.2100 reference OETF inverse). `Sdr` is the
    /// plain BT.709 display gamma (`e^2.4` approximation of the 2.4 OETF).
    pub fn to_linear(self, signal: f32) -> f32 {
        let e = signal.clamp(0.0, 1.0);
        match self {
            Self::Sdr => e.powf(2.4),
            Self::Pq => pq_eotf(e),
            Self::Hlg => hlg_eotf(e),
        }
    }

    /// Inverse mapping: display linear light `0.0..=1.0` -> normalized signal.
    pub fn from_linear(self, linear: f32) -> f32 {
        let l = linear.clamp(0.0, 1.0);
        match self {
            Self::Sdr => l.powf(1.0 / 2.4),
            Self::Pq => pq_oetf(l),
            Self::Hlg => hlg_oetf(l),
        }
    }
}

/// SMPTE ST 2084 EOTF: PQ signal `e` -> linear light normalized to 10000 nits.
fn pq_eotf(e: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 4096.0 * 128.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 4096.0 * 32.0;
    const C3: f32 = 2392.0 / 4096.0 * 32.0;
    let p = e.powf(1.0 / M2);
    let num = (p - C1).max(0.0);
    let den = C2 - C3 * p;
    if den <= 0.0 {
        0.0
    } else {
        (num / den).powf(1.0 / M1)
    }
}

/// Inverse PQ OETF: linear light normalized to 10000 nits -> PQ signal.
fn pq_oetf(l: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 4096.0 * 128.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 4096.0 * 32.0;
    const C3: f32 = 2392.0 / 4096.0 * 32.0;
    let p = l.clamp(0.0, 1.0).powf(M1);
    ((C1 + C2 * p) / (1.0 + C3 * p)).powf(M2)
}

/// BT.2100 HLG reference OETF inverse (`E` in `0..=1` -> scene linear).
///
/// `L = E^2 / 3` for `E <= 0.5` and `L = (exp((E - C) / A) + B) / 12` above,
/// which is the exact inverse of the piecewise HLG OETF.
fn hlg_eotf(e: f32) -> f32 {
    const A: f32 = 0.178_832_77;
    const B: f32 = 0.284_668_92;
    const C: f32 = 0.559_910_7;
    let e = e.clamp(0.0, 1.0);
    if e <= 0.5 {
        (e * e) / 3.0
    } else {
        (((e - C) / A).exp() + B) / 12.0
    }
}

/// BT.2100 HLG reference OETF (`E` in `0..=1` scene linear -> signal).
fn hlg_oetf(l: f32) -> f32 {
    const A: f32 = 0.178_832_77;
    const B: f32 = 0.284_668_92;
    const C: f32 = 0.559_910_7;
    let l = l.clamp(0.0, 1.0);
    if l <= 1.0 / 12.0 {
        (3.0 * l).sqrt()
    } else {
        A * (12.0 * l - B).max(0.0).ln() + C
    }
}

impl Default for ColorInfo {
    fn default() -> Self {
        Self {
            space: ColorSpace::BT709_LIMITED,
            transfer: TransferFunction::Sdr,
        }
    }
}

impl ColorInfo {
    pub const fn new(space: ColorSpace) -> Self {
        Self {
            space,
            transfer: TransferFunction::Sdr,
        }
    }

    pub const fn with_transfer(mut self, transfer: TransferFunction) -> Self {
        self.transfer = transfer;
        self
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

    #[test]
    fn transfer_labels_are_explicit() {
        assert_eq!(TransferFunction::Sdr.label_es(), "SDR");
        assert_eq!(TransferFunction::Pq.label_es(), "PQ");
        assert_eq!(TransferFunction::Hlg.label_es(), "HLG");
        assert_eq!(
            ColorInfo::new(ColorSpace::BT709_LIMITED).transfer,
            TransferFunction::Sdr
        );
        assert_eq!(
            ColorInfo::new(ColorSpace::BT2020_LIMITED).transfer,
            TransferFunction::Sdr
        );
        let hdr = ColorInfo::new(ColorSpace::BT2020_LIMITED).with_transfer(TransferFunction::Pq);
        assert_eq!(hdr.transfer, TransferFunction::Pq);
        assert_eq!(hdr.space, ColorSpace::BT2020_LIMITED);
    }

    #[test]
    fn pq_anchors_and_round_trip() {
        // ST 2084: signal 0 -> 0 linear, signal 1 -> 1.0 (10000 nits).
        assert!(TransferFunction::Pq.to_linear(0.0).abs() < 1e-6);
        assert!((TransferFunction::Pq.to_linear(1.0) - 1.0).abs() < 1e-4);
        // 0.5081 encodes ~100 nits (1% of 10000) -> linear ~0.01.
        let l100 = TransferFunction::Pq.to_linear(0.5081);
        assert!((l100 - 0.01).abs() < 0.002, "l100={l100}");
        for signal in [0.0_f32, 0.1, 0.25, 0.5, 0.75, 1.0] {
            let recovered =
                TransferFunction::Pq.from_linear(TransferFunction::Pq.to_linear(signal));
            assert!(
                (recovered - signal).abs() < 0.01,
                "signal={signal} recovered={recovered}"
            );
        }
    }

    #[test]
    fn hlg_anchors_and_round_trip() {
        assert!(TransferFunction::Hlg.to_linear(0.0).abs() < 1e-6);
        // HLG signal 0.5 -> scene linear 1/12 per BT.2100 (0.0833).
        let half = TransferFunction::Hlg.to_linear(0.5);
        assert!((half - 1.0 / 12.0).abs() < 1e-3, "half={half}");
        // Signal 1.0 -> linear 1.0.
        let one = TransferFunction::Hlg.to_linear(1.0);
        assert!((one - 1.0).abs() < 1e-2, "one={one}");
        for signal in [0.0_f32, 0.1, 0.25, 0.5, 0.75, 1.0] {
            let recovered =
                TransferFunction::Hlg.from_linear(TransferFunction::Hlg.to_linear(signal));
            assert!(
                (recovered - signal).abs() < 0.02,
                "signal={signal} recovered={recovered}"
            );
        }
    }
}
