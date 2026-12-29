//! Ordered Bayer dithering and switchable subtle noise.
//!
//! The matrices are the canonical Bayer recursions:
//!
//! ```text
//! 4x4:   0  8  2 10     8x8: 4 * bayer4 + bayer2
//!       12  4 14  6
//!        3 11  1  9
//!       15  7 13  5
//! ```
//!
//! The ordered offset is expressed in Q16 (1 LSB == 65536) so it can be added
//! directly to the fixed-point accumulator of the color conversion before the
//! final rounding shift. Because `32768 / 16 = 2048` and `32768 / 64 = 512` are
//! exact integers, the offset is bit-identical on every architecture and
//! matches the SIMD kernels exactly.

/// Bayer matrix size selector.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum BayerSize {
    S4,
    S8,
}

impl BayerSize {
    pub const fn side(self) -> usize {
        match self {
            Self::S4 => 4,
            Self::S8 => 8,
        }
    }

    /// Number of threshold levels (16 for 4x4, 64 for 8x8).
    pub const fn levels(self) -> i32 {
        (self.side() * self.side()) as i32
    }
}

const BAYER_4X4: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

const BAYER_8X8: [u8; 64] = [
    0, 32, 8, 40, 2, 34, 10, 42, 48, 16, 56, 24, 50, 18, 58, 26, 12, 44, 4, 36, 14, 46, 6, 38, 60,
    28, 52, 20, 62, 30, 54, 22, 3, 35, 11, 43, 1, 33, 9, 41, 51, 19, 59, 27, 49, 17, 57, 25, 15,
    47, 7, 39, 13, 45, 5, 37, 63, 31, 55, 23, 61, 29, 53, 21,
];

/// Returns the Bayer threshold (`0..levels`) for a pixel position.
#[inline]
pub const fn bayer_threshold(size: BayerSize, x: u32, y: u32) -> u8 {
    match size {
        BayerSize::S4 => BAYER_4X4[((y & 3) * 4 + (x & 3)) as usize],
        BayerSize::S8 => BAYER_8X8[((y & 7) * 8 + (x & 7)) as usize],
    }
}

/// Ordered-dither offset in Q16 for pixel `(x, y)`.
///
/// The value is `((2 * threshold + 1 - levels) / (2 * levels)) * 65536`, i.e.
/// the classic centered Bayer offset in `[-0.5, +0.5)` LSB. The division is
/// exact for both matrix sizes (`32768 / 16 = 2048`, `32768 / 64 = 512`).
#[inline]
pub const fn bayer_offset_q16(size: BayerSize, x: u32, y: u32) -> i32 {
    let threshold = bayer_threshold(size, x, y) as i32;
    let levels = size.levels();
    let centered = threshold * 2 + 1 - levels;
    centered * (32768 / levels)
}

/// Dithers an 8-bit value for pixel `(x, y)` and clamps to `0..=255`.
#[inline]
pub fn dither_u8(value: u8, size: BayerSize, x: u32, y: u32) -> u8 {
    let scaled = ((i32::from(value) << 16) + bayer_offset_q16(size, x, y) + 32_768) >> 16;
    scaled.clamp(0, 255) as u8
}

/// Switchable deterministic noise generator for video frames.
///
/// Uses an integer hash of `(x, y, seed)` and toggles via `enabled`. The
/// magnitude is at most ±1 LSB applied to luma so flat areas break up banding
/// without visibly altering edges or text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoiseConfig {
    pub enabled: bool,
    /// Per-pixel spatial scale; 1 means per-pixel noise.
    pub scale: u32,
    /// Seed mixed into the hash (e.g. frame counter or a fixed constant).
    pub seed: u32,
}

impl Default for NoiseConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            scale: 1,
            seed: 0x4c49_5543,
        }
    }
}

/// Returns a deterministic signed noise delta in `-1..=1` for a pixel.
/// When `config.enabled` is false it is always zero.
///
/// The delta is `bit0(hash) - bit1(hash)`, so -1 and +1 each occur with
/// probability 1/4 and 0 with probability 1/2. The SIMD kernels reproduce the
/// exact same 32-bit hash and bit extraction.
#[inline]
pub fn noise_delta(x: u32, y: u32, config: NoiseConfig) -> i8 {
    if !config.enabled {
        return 0;
    }
    let scale = config.scale.max(1);
    let mut value =
        (x / scale).wrapping_mul(0x9e37_79b1) ^ (y / scale).rotate_left(13) ^ config.seed;
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    ((value & 1) as i8) - (((value >> 1) & 1) as i8)
}

/// Applies noise to an 8-bit sample (clamped to 0..=255).
#[inline]
pub fn apply_noise_u8(value: u8, x: u32, y: u32, config: NoiseConfig) -> u8 {
    (i32::from(value) + i32::from(noise_delta(x, y, config))).clamp(0, 255) as u8
}

/// Pixel effects shared by color conversion and plane helpers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PixelEffects {
    pub dither: Option<BayerSize>,
    pub noise: NoiseConfig,
}

impl Default for PixelEffects {
    fn default() -> Self {
        Self::NONE
    }
}

impl PixelEffects {
    pub const NONE: Self = Self {
        dither: None,
        noise: NoiseConfig {
            enabled: false,
            scale: 1,
            seed: 0x4c49_5543,
        },
    };

    pub const fn with_dither(mut self, size: BayerSize) -> Self {
        self.dither = Some(size);
        self
    }

    pub const fn with_noise(mut self, noise: NoiseConfig) -> Self {
        self.noise = noise;
        self
    }
}

/// Applies ordered dithering (optional) and noise (optional) to a contiguous
/// 8-bit plane in place using the portable reference implementation.
pub fn apply_effects_plane(plane: &mut [u8], width: usize, height: usize, effects: PixelEffects) {
    let mut offset = 0;
    for y in 0..height {
        let row = &mut plane[offset..offset + width];
        for (x, sample) in row.iter_mut().enumerate() {
            let mut acc = (i32::from(*sample) << 16) + 32_768;
            if let Some(size) = effects.dither {
                acc += bayer_offset_q16(size, x as u32, y as u32);
            }
            if effects.noise.enabled {
                acc += i32::from(noise_delta(x as u32, y as u32, effects.noise)) << 16;
            }
            *sample = (acc >> 16).clamp(0, 255) as u8;
        }
        offset += width;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bayer_matrices_are_permutations() {
        for size in [BayerSize::S4, BayerSize::S8] {
            let side = size.side();
            let mut seen = vec![false; side * side];
            for y in 0..side as u32 {
                for x in 0..side as u32 {
                    let value = bayer_threshold(size, x, y) as usize;
                    assert!(value < side * side);
                    assert!(!seen[value], "duplicate threshold {value}");
                    seen[value] = true;
                }
            }
            assert!(seen.into_iter().all(|flag| flag));
        }
    }

    #[test]
    fn bayer_tiles_across_period() {
        for size in [BayerSize::S4, BayerSize::S8] {
            let side = size.side() as u32;
            for y in 0..side {
                for x in 0..side {
                    assert_eq!(
                        bayer_threshold(size, x, y),
                        bayer_threshold(size, x + side * 3, y + side * 5)
                    );
                }
            }
        }
    }

    #[test]
    fn bayer_4_anchors() {
        assert_eq!(bayer_threshold(BayerSize::S4, 0, 0), 0);
        assert_eq!(bayer_threshold(BayerSize::S4, 1, 0), 8);
        assert_eq!(bayer_threshold(BayerSize::S4, 0, 1), 12);
        assert_eq!(bayer_threshold(BayerSize::S4, 3, 3), 5);
    }

    #[test]
    fn bayer_offsets_are_centered_and_exact() {
        for size in [BayerSize::S4, BayerSize::S8] {
            let side = size.side() as u32;
            let step = 32_768 / size.levels();
            let mut sum = 0_i32;
            for y in 0..side {
                for x in 0..side {
                    let offset = bayer_offset_q16(size, x, y);
                    assert_eq!(offset % step, 0);
                    assert!(offset.abs() < 32_768, "offset {offset}");
                    sum += offset;
                }
            }
            assert_eq!(sum, 0, "bayer offsets must be zero-mean");
        }
    }

    #[test]
    fn dither_is_deterministic_and_periodic() {
        for size in [BayerSize::S4, BayerSize::S8] {
            let side = size.side() as u32;
            for value in [0_u8, 1, 64, 127, 128, 254, 255] {
                let a = dither_u8(value, size, 5, 9);
                let b = dither_u8(value, size, 5 + side, 9 + side * 2);
                assert_eq!(a, b);
            }
        }
    }

    #[test]
    fn dither_never_changes_value_by_more_than_one() {
        for size in [BayerSize::S4, BayerSize::S8] {
            for y in 0..16 {
                for x in 0..16 {
                    for value in (0..=255).step_by(7) {
                        let dithered = i32::from(dither_u8(value, size, x, y));
                        assert!((dithered - i32::from(value)).abs() <= 1);
                    }
                }
            }
        }
    }

    #[test]
    fn noise_toggle_and_determinism() {
        let mut config = NoiseConfig::default();
        assert!(!config.enabled);
        assert_eq!(noise_delta(7, 11, config), 0);
        config.enabled = true;
        let first = noise_delta(7, 11, config);
        assert_eq!(first, noise_delta(7, 11, config));
        assert!((-1..=1).contains(&first));
        config.enabled = false;
        assert_eq!(noise_delta(7, 11, config), 0);
    }

    #[test]
    fn noise_delta_uses_all_three_values() {
        let config = NoiseConfig {
            enabled: true,
            scale: 1,
            seed: 1,
        };
        let mut seen = [false; 3];
        for y in 0..64 {
            for x in 0..64 {
                seen[(noise_delta(x, y, config) + 1) as usize] = true;
            }
        }
        assert_eq!(seen, [true, true, true]);
    }

    #[test]
    fn noise_scale_groups_pixels() {
        let config = NoiseConfig {
            enabled: true,
            scale: 4,
            seed: 0x4c49_5543,
        };
        for group_y in 0..4_u32 {
            for group_x in 0..4_u32 {
                let reference = noise_delta(group_x * 4, group_y * 4, config);
                for y in 0..4_u32 {
                    for x in 0..4_u32 {
                        assert_eq!(
                            noise_delta(group_x * 4 + x, group_y * 4 + y, config),
                            reference
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn effects_plane_matches_scalar_helpers() {
        let mut plane: Vec<u8> = (0..10 * 6).map(|index| (index * 13) as u8).collect();
        let expected = plane.clone();
        let effects = PixelEffects::default()
            .with_dither(BayerSize::S4)
            .with_noise(NoiseConfig {
                enabled: true,
                scale: 1,
                seed: 9,
            });
        apply_effects_plane(&mut plane, 10, 6, effects);
        for y in 0..6_usize {
            for x in 0..10_usize {
                let value = expected[y * 10 + x];
                let dithered = dither_u8(value, BayerSize::S4, x as u32, y as u32);
                let noisy = apply_noise_u8(dithered, x as u32, y as u32, effects.noise);
                assert_eq!(plane[y * 10 + x], noisy);
            }
        }
    }

    #[test]
    fn effects_off_is_identity() {
        let original: Vec<u8> = (0..32).map(|index| (index * 7) as u8).collect();
        let mut plane = original.clone();
        apply_effects_plane(&mut plane, 8, 4, PixelEffects::NONE);
        assert_eq!(plane, original);
    }
}
