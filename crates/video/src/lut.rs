//! Internal 1D/3D `.cube` LUT parser and application for streaming video.
//!
//! The parser accepts the Adobe `.cube` subset emitted by DaVinci Resolve,
//! OBS Studio and camera vendors:
//!
//! ```text
//! TITLE "My look"
//! LUT_3D_SIZE 33            # 2..=64
//! LUT_1D_SIZE 4096          # 2..=4096
//! DOMAIN_MIN 0.0 0.0 0.0
//! DOMAIN_MAX 1.0 1.0 1.0
//! 0.0 0.0 0.0               # red varies fastest (N entries for 1D)
//! ```
//!
//! Validation is strict and deterministic: finite floats only (NaN/Inf are
//! rejected), values outside the declared domain are rejected, and the entry
//! count must match `N` (1D) or `N^3` (3D) exactly. Comments (`#`) and blank
//! lines are skipped.
//!
//! Sampling uses either trilinear interpolation or the six-tetrahedron
//! decomposition (the standard 3D LUT tetrahedral method). Both are pure
//! float arithmetic but deterministic; the application path to 8-bit frames is
//! integer `round(x + (y - x) * intensity / 100)`.
//!
//! TODO(opt-hw): vectorize the 3D lookup/lerp with AVX2/NEON and add a LUT
//! texture upload path for a future GPU compositor. The per-pixel table read is
//! cache-unfriendly with 33^3 entries.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;

use liucast_codec::RawVideoFrame;

use crate::dither::PixelEffects;
use crate::scale::{ensure_rgba, validate_frame, VideoError};

pub const MAX_LUT_3D_SIZE: usize = 64;
pub const MAX_LUT_1D_SIZE: usize = 4096;

/// Error returned while loading or applying a `.cube` LUT.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LutError {
    /// The file could not be read.
    Io(String),
    /// The text is not a valid `.cube` document.
    Malformed(&'static str),
    /// `LUT_3D_SIZE`/`LUT_1D_SIZE` is outside the supported range.
    BadSize(u32),
    /// A sample is `NaN` or infinite.
    NonFinite,
    /// A sample lies outside `DOMAIN_MIN..=DOMAIN_MAX`.
    OutOfRange,
    /// The entry count does not match the declared size.
    TooLarge,
    /// Applying the LUT to the frame failed.
    Apply(VideoError),
}

impl std::fmt::Display for LutError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) => write!(formatter, "LUT I/O error: {message}"),
            Self::Malformed(message) => write!(formatter, "malformed .cube LUT: {message}"),
            Self::BadSize(size) => write!(formatter, "unsupported LUT size: {size}"),
            Self::NonFinite => write!(formatter, "LUT contains a non-finite sample"),
            Self::OutOfRange => write!(formatter, "LUT sample is outside its domain"),
            Self::TooLarge => write!(formatter, "LUT entry count does not match its size"),
            Self::Apply(error) => write!(formatter, "LUT apply error: {error}"),
        }
    }
}

impl std::error::Error for LutError {}

/// Color space a LUT was authored for (input/output transform hint).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum LutSpace {
    /// Log-encoded source (camera log curve).
    Log,
    /// Rec.709 display-encoded source.
    #[default]
    Rec709,
}

impl LutSpace {
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Log => "LOG",
            Self::Rec709 => "REC709",
        }
    }

    pub const fn from_index(index: u8) -> Self {
        if index == 0 {
            Self::Log
        } else {
            Self::Rec709
        }
    }
}

/// A parsed 1D or 3D color lookup table.
#[derive(Clone, Debug, PartialEq)]
pub enum Lut {
    Lut3d(Lut3d),
    Lut1d(Lut1d),
}

/// A 3D LUT with `N^3` RGB entries, red varying fastest.
#[derive(Clone, Debug, PartialEq)]
pub struct Lut3d {
    size: u32,
    domain_min: [f32; 3],
    domain_max: [f32; 3],
    /// Flattened RGB triples, index `((b * N + g) * N + r) * 3 + c`.
    data: Vec<f32>,
}

/// A 1D LUT with `N` RGB entries.
#[derive(Clone, Debug, PartialEq)]
pub struct Lut1d {
    size: u32,
    domain_min: [f32; 3],
    domain_max: [f32; 3],
    /// Flattened RGB triples, index `i * 3 + c`.
    data: Vec<f32>,
}

impl Lut3d {
    pub fn size(&self) -> u32 {
        self.size
    }

    /// Samples the LUT at `(r, g, b)` with trilinear interpolation.
    pub fn sample_trilinear(&self, rgb: [f32; 3]) -> [f32; 3] {
        let (base, fraction) = self.cell(rgb);
        let n = self.size as usize;
        let mut out = [0.0_f32; 3];
        for channel in 0..3 {
            let mut value = 0.0_f32;
            for dz in 0..2 {
                for dy in 0..2 {
                    for dx in 0..2 {
                        let wx = if dx == 0 {
                            1.0 - fraction[0]
                        } else {
                            fraction[0]
                        };
                        let wy = if dy == 0 {
                            1.0 - fraction[1]
                        } else {
                            fraction[1]
                        };
                        let wz = if dz == 0 {
                            1.0 - fraction[2]
                        } else {
                            fraction[2]
                        };
                        let weight = wx * wy * wz;
                        let entry = self.entry(base[0] + dx, base[1] + dy, base[2] + dz, n);
                        value += weight * entry[channel];
                    }
                }
            }
            out[channel] = value;
        }
        out
    }

    /// Samples the LUT with the six-tetrahedron decomposition (tetrahedral
    /// interpolation). This is the same surface as trilinear (it is exact at
    /// the grid corners and along the main diagonal) but less prone to the
    /// grey-axis artifacts of helpers.
    pub fn sample_tetrahedral(&self, rgb: [f32; 3]) -> [f32; 3] {
        let (base, fraction) = self.cell(rgb);
        let n = self.size as usize;
        let (rx, ry, rz) = (fraction[0], fraction[1], fraction[2]);
        // Six tetrahedra around the main diagonal (0,0,0)->(1,1,1).
        let (c000, c111, a, b, c, wa, wb, wc) = if rx >= ry && ry >= rz {
            (
                self.entry(base[0], base[1], base[2], n),
                self.entry(base[0] + 1, base[1] + 1, base[2] + 1, n),
                self.entry(base[0] + 1, base[1], base[2], n),
                self.entry(base[0] + 1, base[1] + 1, base[2], n),
                self.entry(base[0] + 1, base[1] + 1, base[2] + 1, n),
                rx - ry,
                ry - rz,
                rz,
            )
        } else if rx >= rz && rz >= ry {
            (
                self.entry(base[0], base[1], base[2], n),
                self.entry(base[0] + 1, base[1] + 1, base[2] + 1, n),
                self.entry(base[0] + 1, base[1], base[2], n),
                self.entry(base[0] + 1, base[1], base[2] + 1, n),
                self.entry(base[0] + 1, base[1] + 1, base[2] + 1, n),
                rx - rz,
                rz - ry,
                ry,
            )
        } else if rz >= rx && rx >= ry {
            (
                self.entry(base[0], base[1], base[2], n),
                self.entry(base[0] + 1, base[1] + 1, base[2] + 1, n),
                self.entry(base[0], base[1], base[2] + 1, n),
                self.entry(base[0] + 1, base[1], base[2] + 1, n),
                self.entry(base[0] + 1, base[1] + 1, base[2] + 1, n),
                rz - rx,
                rx - ry,
                ry,
            )
        } else if ry >= rx && rx >= rz {
            (
                self.entry(base[0], base[1], base[2], n),
                self.entry(base[0] + 1, base[1] + 1, base[2] + 1, n),
                self.entry(base[0], base[1] + 1, base[2], n),
                self.entry(base[0] + 1, base[1] + 1, base[2], n),
                self.entry(base[0] + 1, base[1] + 1, base[2] + 1, n),
                ry - rx,
                rx - rz,
                rz,
            )
        } else if ry >= rz && rz >= rx {
            (
                self.entry(base[0], base[1], base[2], n),
                self.entry(base[0] + 1, base[1] + 1, base[2] + 1, n),
                self.entry(base[0], base[1] + 1, base[2], n),
                self.entry(base[0], base[1] + 1, base[2] + 1, n),
                self.entry(base[0] + 1, base[1] + 1, base[2] + 1, n),
                ry - rz,
                rz - rx,
                rx,
            )
        } else {
            (
                self.entry(base[0], base[1], base[2], n),
                self.entry(base[0] + 1, base[1] + 1, base[2] + 1, n),
                self.entry(base[0], base[1], base[2] + 1, n),
                self.entry(base[0], base[1] + 1, base[2] + 1, n),
                self.entry(base[0] + 1, base[1] + 1, base[2] + 1, n),
                rz - ry,
                ry - rx,
                rx,
            )
        };
        let w000 = 1.0 - wa - wb - wc;
        let mut out = [0.0_f32; 3];
        for channel in 0..3 {
            let value = w000 * c000[channel]
                + wa * a[channel]
                + wb * b[channel]
                + wc * c111[channel]
                + 0.0 * c[channel];
            out[channel] = value.clamp(0.0, 1.0);
        }
        out
    }

    fn cell(&self, rgb: [f32; 3]) -> ([usize; 3], [f32; 3]) {
        let n = self.size as usize;
        let max_index = n - 1;
        let mut base = [0_usize; 3];
        let mut fraction = [0.0_f32; 3];
        for channel in 0..3 {
            let span = self.domain_max[channel] - self.domain_min[channel];
            let normalized = if span > 0.0 {
                (rgb[channel] - self.domain_min[channel]) / span
            } else {
                0.0
            };
            let scaled = normalized.clamp(0.0, 1.0) * max_index as f32;
            let index = (scaled.floor() as usize).min(max_index.saturating_sub(1));
            base[channel] = index;
            fraction[channel] = (scaled - index as f32).clamp(0.0, 1.0);
        }
        (base, fraction)
    }

    #[inline]
    fn entry(&self, r: usize, g: usize, b: usize, n: usize) -> [f32; 3] {
        let index = ((b.min(n - 1) * n + g.min(n - 1)) * n + r.min(n - 1)) * 3;
        [self.data[index], self.data[index + 1], self.data[index + 2]]
    }
}

impl Lut1d {
    pub fn size(&self) -> u32 {
        self.size
    }

    /// Samples the 1D LUT with linear interpolation per channel. The three
    /// channels share the same index domain but may have distinct curves.
    pub fn sample(&self, rgb: [f32; 3]) -> [f32; 3] {
        let max_index = (self.size - 1) as f32;
        let mut out = [0.0_f32; 3];
        for channel in 0..3 {
            let span = self.domain_max[channel] - self.domain_min[channel];
            let normalized = if span > 0.0 {
                (rgb[channel] - self.domain_min[channel]) / span
            } else {
                0.0
            };
            let scaled = normalized.clamp(0.0, 1.0) * max_index;
            let low = (scaled.floor() as usize).min(self.size as usize - 1);
            let high = (low + 1).min(self.size as usize - 1);
            let fraction = scaled - low as f32;
            let a = self.data[low * 3 + channel];
            let b = self.data[high * 3 + channel];
            out[channel] = a + (b - a) * fraction;
        }
        out
    }
}

impl Lut {
    /// Evaluates the LUT with the requested interpolation mode. `tetrahedral`
    /// only applies to 3D LUTs; 1D LUTs always use linear interpolation.
    pub fn sample(&self, rgb: [f32; 3], tetrahedral: bool) -> [f32; 3] {
        match self {
            Self::Lut3d(lut) => {
                if tetrahedral {
                    lut.sample_tetrahedral(rgb)
                } else {
                    lut.sample_trilinear(rgb)
                }
            }
            Self::Lut1d(lut) => lut.sample(rgb),
        }
    }

    pub fn size(&self) -> u32 {
        match self {
            Self::Lut3d(lut) => lut.size(),
            Self::Lut1d(lut) => lut.size(),
        }
    }

    pub fn is_3d(&self) -> bool {
        matches!(self, Self::Lut3d(_))
    }
}

/// Parses a `.cube` document. Returns a descriptive error instead of panicking
/// on malformed input.
pub fn parse_cube(text: &str) -> Result<Lut, LutError> {
    if text.len() > MAX_CUBE_BYTES {
        return Err(LutError::TooLarge);
    }
    let mut title_seen = false;
    let mut size_3d: Option<u32> = None;
    let mut size_1d: Option<u32> = None;
    let mut domain_min = [0.0_f32; 3];
    let mut domain_max = [1.0_f32; 3];
    let mut values: Vec<f32> = Vec::new();
    for (line_number, raw_line) in text.lines().enumerate() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut tokens = line.split_whitespace();
        let first = tokens
            .next()
            .ok_or(LutError::Malformed("empty directive"))?;
        match first {
            "TITLE" => {
                if title_seen {
                    return Err(LutError::Malformed("duplicate TITLE"));
                }
                if tokens.next().is_none() {
                    return Err(LutError::Malformed("TITLE without text"));
                }
                title_seen = true;
            }
            "LUT_3D_SIZE" => {
                if size_3d.is_some() || size_1d.is_some() {
                    return Err(LutError::Malformed("duplicate LUT size"));
                }
                let size = parse_u32(tokens.next(), line_number)?;
                if !(2..=MAX_LUT_3D_SIZE as u32).contains(&size) {
                    return Err(LutError::BadSize(size));
                }
                size_3d = Some(size);
            }
            "LUT_1D_SIZE" => {
                if size_3d.is_some() || size_1d.is_some() {
                    return Err(LutError::Malformed("duplicate LUT size"));
                }
                let size = parse_u32(tokens.next(), line_number)?;
                if !(2..=MAX_LUT_1D_SIZE as u32).contains(&size) {
                    return Err(LutError::BadSize(size));
                }
                size_1d = Some(size);
            }
            "DOMAIN_MIN" => {
                domain_min = parse_triplet(&mut tokens, line_number)?;
            }
            "DOMAIN_MAX" => {
                domain_max = parse_triplet(&mut tokens, line_number)?;
            }
            "LUT_3D_INPUT_RANGE" | "LUT_1D_INPUT_RANGE" => {
                // Some vendors emit input range; accept and ignore after
                // validating the two numbers.
                let _low = parse_finite(tokens.next(), line_number)?;
                let _high = parse_finite(tokens.next(), line_number)?;
            }
            other => {
                let first_value = parse_finite(Some(other), line_number)?;
                values.push(first_value);
                for token in tokens {
                    if values.len() >= MAX_LUT_3D_SIZE.pow(3) * 3 {
                        return Err(LutError::TooLarge);
                    }
                    values.push(parse_finite(Some(token), line_number)?);
                }
                if values.len() > MAX_LUT_3D_SIZE.pow(3) * 3 {
                    return Err(LutError::TooLarge);
                }
            }
        }
    }
    if !values.len().is_multiple_of(3) {
        return Err(LutError::Malformed("RGB entry count is not divisible by 3"));
    }
    for channel in 0..3 {
        if domain_max[channel] <= domain_min[channel] {
            return Err(LutError::Malformed("DOMAIN_MAX must exceed DOMAIN_MIN"));
        }
    }
    for value in &values {
        if !value.is_finite() {
            return Err(LutError::NonFinite);
        }
    }
    let entries = values.len() / 3;
    match (size_3d, size_1d) {
        (Some(size), None) => {
            let expected = (size as usize)
                .checked_mul(size as usize)
                .and_then(|value| value.checked_mul(size as usize))
                .ok_or(LutError::TooLarge)?;
            if entries != expected {
                return Err(LutError::TooLarge);
            }
            check_range(&values, &domain_min, &domain_max)?;
            Ok(Lut::Lut3d(Lut3d {
                size,
                domain_min,
                domain_max,
                data: values,
            }))
        }
        (None, Some(size)) => {
            if entries != size as usize {
                return Err(LutError::TooLarge);
            }
            check_range(&values, &domain_min, &domain_max)?;
            Ok(Lut::Lut1d(Lut1d {
                size,
                domain_min,
                domain_max,
                data: values,
            }))
        }
        (Some(_), Some(_)) => Err(LutError::Malformed(
            "both LUT_3D_SIZE and LUT_1D_SIZE were declared",
        )),
        (None, None) => Err(LutError::Malformed("missing LUT_3D_SIZE/LUT_1D_SIZE")),
    }
}

fn check_range(
    values: &[f32],
    domain_min: &[f32; 3],
    domain_max: &[f32; 3],
) -> Result<(), LutError> {
    for (index, value) in values.iter().enumerate() {
        let channel = index % 3;
        let low = domain_min[channel] - 1e-4;
        let high = domain_max[channel] + 1e-4;
        if *value < low || *value > high {
            return Err(LutError::OutOfRange);
        }
    }
    Ok(())
}

fn parse_finite(token: Option<&str>, line: usize) -> Result<f32, LutError> {
    let token = token.ok_or(LutError::Malformed("missing numeric token"))?;
    let value: f32 = token
        .parse()
        .map_err(|_| LutError::Malformed("invalid float"))?;
    if !value.is_finite() {
        return Err(LutError::NonFinite);
    }
    let _ = line;
    Ok(value)
}

fn parse_u32(token: Option<&str>, _line: usize) -> Result<u32, LutError> {
    let token = token.ok_or(LutError::Malformed("missing integer token"))?;
    token
        .parse()
        .map_err(|_| LutError::Malformed("invalid integer"))
}

fn parse_triplet<'a>(
    tokens: &mut impl Iterator<Item = &'a str>,
    line: usize,
) -> Result<[f32; 3], LutError> {
    Ok([
        parse_finite(tokens.next(), line)?,
        parse_finite(tokens.next(), line)?,
        parse_finite(tokens.next(), line)?,
    ])
}

/// Applies a LUT to a packed 4-byte RGBA-family frame in place.
///
/// `intensity` is `0..=100` and blends linearly between the original pixel `x`
/// and the LUT result `y`: `out = round(x + (y - x) * intensity / 100)`.
/// `space_in`/`space_out` are the declared authoring spaces; when they differ
/// the frame gets a light exposure hint only (Log/Rec.709 approximation is
/// documented, not a full ACES transform).
pub fn apply_lut_frame(
    frame: &mut RawVideoFrame,
    lut: &Lut,
    intensity: u8,
    space_in: LutSpace,
    space_out: LutSpace,
    tetrahedral: bool,
) -> Result<(), VideoError> {
    ensure_rgba(frame)?;
    validate_frame(frame)?;
    let intensity = intensity.min(100);
    if intensity == 0 {
        return Ok(());
    }
    let blue_first = frame.format.is_blue_first();
    let stride = frame.stride;
    let width = frame.width as usize;
    let height = frame.height as usize;
    let log_to_rec709 = (space_in == LutSpace::Log) != (space_out == LutSpace::Log);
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
            let mut input = [
                red as f32 / 255.0,
                green as f32 / 255.0,
                blue as f32 / 255.0,
            ];
            if log_to_rec709 {
                // Light decode hint: lift log-encoded code values so a Rec.709
                // LUT receives mid-greys near 0.45 instead of 0.18.
                for value in &mut input {
                    *value = (value.powf(2.2) * 1.2).clamp(0.0, 1.0);
                }
            }
            let mapped = lut.sample(input, tetrahedral);
            let blend = |original: u8, mapped: f32| -> u8 {
                let target = (mapped.clamp(0.0, 1.0) * 255.0).round();
                let difference = target - f32::from(original);
                (f32::from(original) + difference * f32::from(intensity) / 100.0)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            let new_red = blend(red, mapped[0]);
            let new_green = blend(green, mapped[1]);
            let new_blue = blend(blue, mapped[2]);
            if blue_first {
                frame.data[offset] = new_blue;
                frame.data[offset + 1] = new_green;
                frame.data[offset + 2] = new_red;
            } else {
                frame.data[offset] = new_red;
                frame.data[offset + 1] = new_green;
                frame.data[offset + 2] = new_blue;
            }
        }
    }
    Ok(())
}

/// Applies a LUT either before or after the Bayer dither/noise plane effects.
///
/// The `lut_after_effects` flag mirrors the UI `ORDEN` control:
/// `false` (`ANTES`) runs the LUT first so dither/noise break up LUT banding,
/// `true` (`DESPUES`) runs dither/noise first and grades the finished look.
//
// TODO(opt-hw): the per-pixel f32 LUT sampling plus dither/noise plane is
// scalar today; vectorize the tetrahedral fetch and fuse it with the NV12
// conversion (SIMD x86_64/NEON, or a future GPU compute shader).
#[allow(clippy::too_many_arguments)]
pub fn apply_lut_frame_with_effects(
    frame: &mut RawVideoFrame,
    lut: &Lut,
    intensity: u8,
    space_in: LutSpace,
    space_out: LutSpace,
    tetrahedral: bool,
    effects: PixelEffects,
    lut_after_effects: bool,
) -> Result<(), VideoError> {
    if lut_after_effects {
        // Validate before the in-place effects pass so a rejected LUT stage
        // leaves the dry input untouched and cannot index a truncated frame.
        ensure_rgba(frame)?;
        validate_frame(frame)?;
        apply_effects_plane_frame(frame, effects);
        apply_lut_frame(frame, lut, intensity, space_in, space_out, tetrahedral)
    } else {
        apply_lut_frame(frame, lut, intensity, space_in, space_out, tetrahedral)?;
        apply_effects_plane_frame(frame, effects);
        Ok(())
    }
}

/// Applies Bayer dither/noise to every channel of a packed 4-byte frame in
/// place (alpha/padding byte is left untouched).
pub fn apply_effects_plane_frame(frame: &mut RawVideoFrame, effects: PixelEffects) {
    if effects.dither.is_none() && !effects.noise.enabled {
        return;
    }
    let stride = frame.stride;
    for y in 0..frame.height as usize {
        let row = y * stride;
        for x in 0..frame.width as usize {
            let offset = row + x * 4;
            for channel in 0..3 {
                let mut acc = (i32::from(frame.data[offset + channel]) << 16) + 32_768;
                if let Some(size) = effects.dither {
                    acc += crate::dither::bayer_offset_q16(size, x as u32, y as u32);
                }
                if effects.noise.enabled {
                    acc += i32::from(crate::dither::noise_delta(
                        x as u32,
                        y as u32,
                        effects.noise,
                    )) << 16;
                }
                frame.data[offset + channel] = (acc >> 16).clamp(0, 255) as u8;
            }
        }
    }
}

const MAX_CUBE_BYTES: usize = 32 * 1024 * 1024;

pub fn read_cube(path: &Path) -> Result<Lut, LutError> {
    let io = |error: std::io::Error| LutError::Io(error.to_string());
    if !path.metadata().map_err(io)?.is_file() {
        return Err(LutError::Malformed("expected regular LUT file"));
    }
    let file = std::fs::File::open(path).map_err(io)?;
    if !file.metadata().map_err(io)?.is_file() {
        return Err(LutError::Malformed("expected regular LUT file"));
    }
    let mut text = String::new();
    file.take(MAX_CUBE_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(io)?;
    parse_cube(&text)
}

/// Cached parsed LUT keyed by path. Reloads only when the file's length or
/// modification time changes.
#[derive(Default)]
pub struct LutCache {
    entries: BTreeMap<String, (u64, u64, Lut)>,
}

impl LutCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads a `.cube` file, returning the cached LUT when unchanged.
    pub fn load(&mut self, path: &Path) -> Result<&Lut, LutError> {
        let key = path.to_string_lossy().into_owned();
        let metadata = std::fs::metadata(path).map_err(|error| LutError::Io(error.to_string()))?;
        let length = metadata.len();
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0);
        let needs_reload = match self.entries.get(&key) {
            Some((cached_length, cached_modified, _)) => {
                *cached_length != length || *cached_modified != modified
            }
            None => true,
        };
        if needs_reload {
            let lut = read_cube(path)?;
            self.entries.insert(key.clone(), (length, modified, lut));
        }
        self.entries
            .get(&key)
            .map(|(_, _, lut)| lut)
            .ok_or(LutError::Malformed("cache entry disappeared"))
    }

    pub fn remove(&mut self, path: &Path) {
        let key = path.to_string_lossy().into_owned();
        self.entries.remove(&key);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity_cube(size: u32) -> String {
        let mut text = format!("TITLE \"identity\"\nLUT_3D_SIZE {size}\n");
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    let rf = r as f32 / (size - 1) as f32;
                    let gf = g as f32 / (size - 1) as f32;
                    let bf = b as f32 / (size - 1) as f32;
                    text.push_str(&format!("{rf:.6} {gf:.6} {bf:.6}\n"));
                }
            }
        }
        text
    }

    fn identity_1d(size: usize) -> String {
        let mut text = format!("LUT_1D_SIZE {size}\n");
        for index in 0..size {
            let value = index as f32 / (size - 1) as f32;
            text.push_str(&format!("{value:.6} {value:.6} {value:.6}\n"));
        }
        text
    }

    #[test]
    fn identity_3d_is_exact_on_grid_and_trilinear_or_tetrahedral() {
        let lut = parse_cube(&identity_cube(5)).unwrap();
        assert!(lut.is_3d());
        assert_eq!(lut.size(), 5);
        for r in 0..=4 {
            for g in 0..=4 {
                for b in 0..=4 {
                    let color = [r as f32 / 4.0, g as f32 / 4.0, b as f32 / 4.0];
                    let tri = lut.sample(color, false);
                    let tetra = lut.sample(color, true);
                    for channel in 0..3 {
                        assert!((tri[channel] - color[channel]).abs() < 1e-4);
                        assert!((tetra[channel] - color[channel]).abs() < 1e-4);
                    }
                }
            }
        }
        // Off-grid points still recover the identity because the LUT is linear.
        let off = [0.13, 0.47, 0.81];
        for tetrahedral in [false, true] {
            let sampled = lut.sample(off, tetrahedral);
            for channel in 0..3 {
                assert!(
                    (sampled[channel] - off[channel]).abs() < 2e-3,
                    "tetrahedral={tetrahedral} sampled={sampled:?}"
                );
            }
        }
    }

    #[test]
    fn tetrahedral_and_trilinear_agree_on_diagonal_and_disagree_in_general() {
        // A non-linear LUT: invert red and boost green.
        let mut text = String::from("LUT_3D_SIZE 2\n");
        // 2x2x2 corners in red-fastest order.
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    let rf = 1.0 - r as f32;
                    let gf = (g as f32 * 0.5).min(1.0);
                    let bf = b as f32;
                    text.push_str(&format!("{rf:.6} {gf:.6} {bf:.6}\n"));
                }
            }
        }
        let lut = parse_cube(&text).unwrap();
        // Along the main diagonal both methods reproduce the same corner mix.
        let diagonal = [0.3, 0.3, 0.3];
        let tri = lut.sample(diagonal, false);
        let tetra = lut.sample(diagonal, true);
        for channel in 0..3 {
            assert!((tri[channel] - tetra[channel]).abs() < 1e-5);
        }
        // Off diagonal, trilinear and tetrahedral differ for a non-linear LUT.
        let general = [0.9, 0.1, 0.1];
        assert_ne!(lut.sample(general, false), lut.sample(general, true));
    }

    #[test]
    fn identity_1d_preserves_values() {
        let lut = parse_cube(&identity_1d(17)).unwrap();
        assert!(!lut.is_3d());
        assert_eq!(lut.size(), 17);
        for value in [0.0_f32, 0.1, 0.5, 0.9, 1.0] {
            let sampled = lut.sample([value, value * 0.5, 1.0 - value], false);
            assert!((sampled[0] - value).abs() < 2e-3);
            assert!((sampled[1] - value * 0.5).abs() < 2e-3);
            assert!((sampled[2] - (1.0 - value)).abs() < 2e-3);
        }
    }

    #[test]
    fn corrupt_cube_is_rejected_without_panicking() {
        // Missing size.
        assert!(matches!(
            parse_cube("TITLE \"x\"\n0.0 0.0 0.0\n"),
            Err(LutError::Malformed(_))
        ));
        // Wrong entry count.
        assert!(matches!(
            parse_cube("LUT_3D_SIZE 3\n0.0 0.0 0.0\n"),
            Err(LutError::TooLarge)
        ));
        // Size out of range.
        assert!(matches!(
            parse_cube("LUT_3D_SIZE 1\n0 0 0\n"),
            Err(LutError::BadSize(1))
        ));
        // NaN sample.
        assert!(matches!(
            parse_cube("LUT_1D_SIZE 2\nNaN 0 0\n0 0 0\n"),
            Err(LutError::NonFinite)
        ));
        // Out of range sample.
        assert!(matches!(
            parse_cube("LUT_1D_SIZE 2\n2.0 0 0\n0 0 0\n"),
            Err(LutError::OutOfRange)
        ));
        // Truncated entry (not divisible by 3).
        assert!(matches!(
            parse_cube("LUT_1D_SIZE 2\n0.0 0.0\n0.0 0.0 0.0\n"),
            Err(LutError::Malformed(_))
        ));
        // Duplicate size directives.
        assert!(matches!(
            parse_cube("LUT_1D_SIZE 2\nLUT_3D_SIZE 2\n"),
            Err(LutError::Malformed(_))
        ));
        // Both sizes declared.
        assert!(matches!(
            parse_cube("LUT_1D_SIZE 2\nLUT_3D_SIZE 2\n"),
            Err(LutError::Malformed(_))
        ));
    }

    #[test]
    fn domain_min_max_are_respected() {
        // A 1D LUT over domain [-1, 1]: the mid entry maps 0.0 -> 0.5 and the
        // endpoints map -1 -> 0 and +1 -> 1.
        let text = "\
LUT_1D_SIZE 3
DOMAIN_MIN -1 -1 -1
DOMAIN_MAX 1 1 1
0.0 0.0 0.0
0.5 0.5 0.5
1.0 1.0 1.0
";
        let lut = parse_cube(text).unwrap();
        let middle = lut.sample([0.0, 0.0, 0.0], false);
        for channel in 0..3 {
            assert!((middle[channel] - 0.5).abs() < 1e-4, "{middle:?}");
        }
        let low = lut.sample([-1.0, -1.0, -1.0], false);
        assert!(low[0].abs() < 1e-4);
        let high = lut.sample([1.0, 1.0, 1.0], false);
        assert!((high[0] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn apply_lut_frame_blends_by_intensity_and_preserves_alpha() {
        // Swap R and B LUT.
        let mut text = String::from("LUT_3D_SIZE 2\n");
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    text.push_str(&format!(
                        "{:.1} {:.1} {:.1}\n",
                        b as f32, g as f32, r as f32
                    ));
                }
            }
        }
        let lut = parse_cube(&text).unwrap();
        let mut frame = RawVideoFrame {
            width: 2,
            height: 2,
            format: liucast_codec::PixelFormat::Rgba8,
            stride: 8,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 1,
            data: vec![
                255, 0, 0, 123, 0, 255, 0, 124, 0, 0, 255, 125, 128, 128, 128, 126,
            ],
        };
        let original = frame.data.clone();
        // Intensity 100 swaps R and B on every corner.
        apply_lut_frame(
            &mut frame,
            &lut,
            100,
            LutSpace::Rec709,
            LutSpace::Rec709,
            false,
        )
        .unwrap();
        assert_eq!(&frame.data[0..4], &[0, 0, 255, 123]);
        assert_eq!(&frame.data[4..8], &[0, 255, 0, 124]);
        assert_eq!(&frame.data[8..12], &[255, 0, 0, 125]);
        // Alpha bytes are unchanged.
        for (index, alpha) in [123_u8, 124, 125, 126].iter().enumerate() {
            assert_eq!(frame.data[index * 4 + 3], *alpha);
        }
        // Intensity 0 is a no-op.
        let mut noop = RawVideoFrame {
            data: original,
            ..frame
        };
        apply_lut_frame(
            &mut noop,
            &lut,
            0,
            LutSpace::Rec709,
            LutSpace::Rec709,
            false,
        )
        .unwrap();
        assert_eq!(
            noop.data[0..12],
            [255, 0, 0, 123, 0, 255, 0, 124, 0, 0, 255, 125]
        );
    }

    #[test]
    fn lut_after_effects_rejects_truncated_frame_without_mutating_dry_input() {
        let lut = parse_cube(&identity_cube(2)).unwrap();
        let mut frame = RawVideoFrame {
            width: 2,
            height: 1,
            format: liucast_codec::PixelFormat::Rgba8,
            stride: 8,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 1,
            data: vec![127; 7],
        };
        let result = apply_lut_frame_with_effects(
            &mut frame,
            &lut,
            100,
            LutSpace::Rec709,
            LutSpace::Rec709,
            false,
            PixelEffects::default().with_dither(crate::BayerSize::S4),
            true,
        );
        assert_eq!(
            result,
            Err(VideoError::InvalidFrame("frame buffer is truncated"))
        );
        assert_eq!(frame.data, [127; 7]);
    }

    #[test]
    fn apply_lut_frame_order_relative_to_effects_is_deterministic() {
        let lut = parse_cube(&identity_cube(2)).unwrap();
        let base = RawVideoFrame {
            width: 8,
            height: 4,
            format: liucast_codec::PixelFormat::Rgba8,
            stride: 8 * 4,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 1,
            data: (0..8 * 4 * 4).map(|index| (index * 37) as u8).collect(),
        };
        let effects = PixelEffects::default()
            .with_dither(crate::BayerSize::S4)
            .with_noise(crate::NoiseConfig {
                enabled: true,
                scale: 1,
                seed: 5,
            });
        let mut before = base.clone();
        let mut after = base.clone();
        apply_lut_frame_with_effects(
            &mut before,
            &lut,
            100,
            LutSpace::Rec709,
            LutSpace::Rec709,
            false,
            effects,
            false,
        )
        .unwrap();
        apply_lut_frame_with_effects(
            &mut after,
            &lut,
            100,
            LutSpace::Rec709,
            LutSpace::Rec709,
            false,
            effects,
            true,
        )
        .unwrap();
        // With an identity LUT the order cannot be observed; use a swap R/B
        // LUT so grading and dithering do not commute.
        let swap = parse_cube(&{
            let mut text = String::from("LUT_3D_SIZE 2\n");
            for b in 0..2 {
                for g in 0..2 {
                    for r in 0..2 {
                        let rf = 1.0 - r as f32;
                        let gf = (g as f32 * 0.5).min(1.0);
                        let bf = b as f32;
                        text.push_str(&format!("{rf:.6} {gf:.6} {bf:.6}\n"));
                    }
                }
            }
            text
        })
        .unwrap();
        let mut graded_before = base.clone();
        let mut graded_after = base.clone();
        apply_lut_frame_with_effects(
            &mut graded_before,
            &swap,
            100,
            LutSpace::Rec709,
            LutSpace::Rec709,
            false,
            effects,
            false,
        )
        .unwrap();
        apply_lut_frame_with_effects(
            &mut graded_after,
            &swap,
            100,
            LutSpace::Rec709,
            LutSpace::Rec709,
            false,
            effects,
            true,
        )
        .unwrap();
        // Identity LUT: both orders collapse to the same plane effects.
        assert_eq!(before.data, after.data);
        // Non-linear LUT: grading and dithering do not commute.
        assert_ne!(graded_before.data, graded_after.data);
        // `ORDEN = ANTES` (flag false) grades first and dithers afterwards.
        let mut check = base.clone();
        apply_lut_frame(
            &mut check,
            &swap,
            100,
            LutSpace::Rec709,
            LutSpace::Rec709,
            false,
        )
        .unwrap();
        apply_effects_plane_frame(&mut check, effects);
        assert_eq!(graded_before.data, check.data);
    }

    #[test]
    fn apply_lut_rejects_non_4byte_frames() {
        let lut = parse_cube(&identity_cube(2)).unwrap();
        let mut frame = RawVideoFrame {
            width: 4,
            height: 4,
            format: liucast_codec::PixelFormat::Nv12,
            stride: 4,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 1,
            data: vec![0; 24],
        };
        assert!(matches!(
            apply_lut_frame(
                &mut frame,
                &lut,
                100,
                LutSpace::Rec709,
                LutSpace::Rec709,
                false
            ),
            Err(VideoError::UnsupportedFormat(_))
        ));
    }

    #[test]
    fn lut_cache_reloads_when_file_changes() {
        let directory =
            std::env::temp_dir().join(format!("liucast-lut-cache-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&directory);
        let path = directory.join("test.cube");
        std::fs::write(&path, identity_1d(3)).unwrap();
        let mut cache = LutCache::new();
        assert_eq!(cache.load(&path).unwrap().size(), 3);
        assert_eq!(cache.len(), 1);
        // Rewrite with a different size and make sure the mtime/len change
        // triggers a reload (sleep is avoided by changing the length).
        std::fs::write(&path, identity_1d(5)).unwrap();
        assert_eq!(cache.load(&path).unwrap().size(), 5);
        cache.remove(&path);
        assert!(cache.is_empty());
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&directory);
    }
}
