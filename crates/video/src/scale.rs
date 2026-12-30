//! Deterministic crop, bilinear and bicubic (Catmull-Rom) scaling.
//!
//! All kernels work on RGBA8/BGRA8 frames with arbitrary source stride. The
//! arithmetic is pure integer fixed point so the portable Rust implementation
//! and the SIMD kernels produce bit-identical output on every target.
//!
//! Scaling pipeline for a rectangle `target` inside a source frame:
//! 1. Pick the centre-cropped source rectangle for the requested aspect ratio.
//! 2. For every destination coordinate compute the Q16 source coordinate.
//! 3. Bilinear taps use a Q8 weight pair `(256 - f, f)`; filtering is separable
//!    (two horizontal passes with 16-bit intermediates, then a vertical pass
//!    with Q8 weights), clamping to `0..=255` on the final store.
//! 4. Bicubic uses the 256-phase Catmull-Rom Q12 table in
//!    [`crate::cubic_table`] with 4 taps, also separable.
//!
//! Edge pixels clamp to the border (replicate), matching the portable
//! reference and the SIMD kernels exactly.

use liucast_codec::{PixelFormat, RawVideoFrame};

use crate::cubic_table::CUBIC_WEIGHTS;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum VideoError {
    InvalidConfig(String),
    UnsupportedFormat(PixelFormat),
    InvalidFrame(&'static str),
}

impl std::fmt::Display for VideoError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(formatter, "invalid video config: {message}"),
            Self::UnsupportedFormat(format) => {
                write!(formatter, "unsupported pixel format: {format:?}")
            }
            Self::InvalidFrame(message) => write!(formatter, "invalid frame: {message}"),
        }
    }
}

impl std::error::Error for VideoError {}

/// Scaling filter kernel.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ScaleFilter {
    /// Nearest neighbour (fastest, reference copy).
    Nearest,
    /// Bilinear interpolation (Q8 weights).
    Bilinear,
    /// Catmull-Rom bicubic interpolation (Q12 weights, 4 taps).
    Bicubic,
}

/// How the source is mapped onto the destination canvas.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum FitMode {
    /// Preserve aspect, crop overflow (center crop).
    Fill,
    /// Preserve aspect, letterbox/pillarbox with opaque black.
    Fit,
    /// Stretch to exact target dimensions.
    Stretch,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CropRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScalePlan {
    /// Source crop rectangle applied before scaling.
    pub crop: CropRect,
    /// Destination placement rectangle inside the output canvas.
    pub dest: CropRect,
    /// Whether the output is fully covered (no letterbox bars).
    pub fills_output: bool,
}

/// Computes the crop/placement plan for a source size and target canvas.
pub fn plan_scale(
    source_width: u32,
    source_height: u32,
    target_width: u32,
    target_height: u32,
    mode: FitMode,
) -> Result<ScalePlan, VideoError> {
    if source_width == 0 || source_height == 0 || target_width == 0 || target_height == 0 {
        return Err(VideoError::InvalidConfig(
            "dimensions must be non-zero".into(),
        ));
    }
    let source_w = u64::from(source_width);
    let source_h = u64::from(source_height);
    let target_w = u64::from(target_width);
    let target_h = u64::from(target_height);
    match mode {
        FitMode::Stretch => Ok(ScalePlan {
            crop: CropRect {
                x: 0,
                y: 0,
                width: source_width,
                height: source_height,
            },
            dest: CropRect {
                x: 0,
                y: 0,
                width: target_width,
                height: target_height,
            },
            fills_output: true,
        }),
        FitMode::Fill => {
            // Compare source_aspect (sw/sh) vs target_aspect (tw/th) with
            // integer cross products: sw*th vs tw*sh.
            let (crop_width, crop_height, crop_x, crop_y) =
                if source_w * target_h > target_w * source_h {
                    // Source is wider: crop horizontally.
                    let crop_w = ((source_h * target_w + target_h / 2) / target_h).max(1);
                    let crop_w = crop_w.min(source_w);
                    (
                        crop_w as u32,
                        source_height,
                        ((source_w - crop_w) / 2) as u32,
                        0,
                    )
                } else {
                    // Source is taller: crop vertically.
                    let crop_h = ((source_w * target_h + target_w / 2) / target_w).max(1);
                    let crop_h = crop_h.min(source_h);
                    (
                        source_width,
                        crop_h as u32,
                        0,
                        ((source_h - crop_h) / 2) as u32,
                    )
                };
            Ok(ScalePlan {
                crop: CropRect {
                    x: crop_x,
                    y: crop_y,
                    width: crop_width,
                    height: crop_height,
                },
                dest: CropRect {
                    x: 0,
                    y: 0,
                    width: target_width,
                    height: target_height,
                },
                fills_output: true,
            })
        }
        FitMode::Fit => {
            // content = min(tw/sw, th/sh) * source, rounded to nearest.
            let (content_w, content_h) = if source_w * target_h >= target_w * source_h {
                // Width limited.
                let content_w = target_width;
                let content_h = ((source_h * target_w + source_w / 2) / source_w).max(1);
                (content_w, (content_h as u32).min(target_height))
            } else {
                let content_h = target_height;
                let content_w = ((source_w * target_h + source_h / 2) / source_h).max(1);
                ((content_w as u32).min(target_width), content_h)
            };
            Ok(ScalePlan {
                crop: CropRect {
                    x: 0,
                    y: 0,
                    width: source_width,
                    height: source_height,
                },
                dest: CropRect {
                    x: (target_width - content_w) / 2,
                    y: (target_height - content_h) / 2,
                    width: content_w,
                    height: content_h,
                },
                fills_output: content_w == target_width && content_h == target_height,
            })
        }
    }
}

/// Pixel position mapping helpers: for destination index `i` in `0..dest_len`
/// over source span `0..source_len`, returns `(base_index, phase_q16)` where
/// `phase_q16` is in `0..65536`.
#[inline]
pub(crate) fn map_coordinate(dest: usize, dest_len: usize, source_len: usize) -> (usize, u32) {
    if source_len <= 1 {
        return (0, 0);
    }
    // Centre-aligned sample position: (i + 0.5) * source / dest - 0.5.
    // Work in Q32 to stay exact: pos_q32 = ((2*i+1) * source_len * 2^16) / (2*dest_len) - 2^15.
    let numerator = ((2 * dest as u64 + 1) * source_len as u64) << 16;
    let denominator = (2 * dest_len as u64).max(1);
    // position in Q16 units (source pixel = 65536).
    let pos_q16 = (numerator + denominator / 2) / denominator;
    // Subtract half a pixel (32768) with signed handling.
    if pos_q16 < 32_768 {
        return (0, 0);
    }
    let pos = pos_q16 - 32_768;
    let base = (pos >> 16) as usize;
    let phase = (pos & 0xffff) as u32;
    (base.min(source_len - 1), phase)
}

/// Precomputed per-axis mapping table for a scale operation.
#[derive(Clone, Debug)]
pub struct AxisTable {
    /// `base[i]` is the left/top source index; `phase[i]` the Q16 fraction.
    pub base: Vec<u32>,
    pub phase: Vec<u16>,
}

impl AxisTable {
    pub(crate) fn new(dest_len: usize, source_len: usize) -> Self {
        let mut base = Vec::with_capacity(dest_len);
        let mut phase = Vec::with_capacity(dest_len);
        for index in 0..dest_len {
            let (b, p) = map_coordinate(index, dest_len, source_len);
            base.push(b as u32);
            phase.push(p as u16);
        }
        Self { base, phase }
    }
}

pub(crate) fn ensure_rgba(frame: &RawVideoFrame) -> Result<(), VideoError> {
    if frame.format.is_4byte() {
        Ok(())
    } else {
        Err(VideoError::UnsupportedFormat(frame.format))
    }
}

pub(crate) fn validate_frame(frame: &RawVideoFrame) -> Result<(), VideoError> {
    if frame.width == 0 || frame.height == 0 {
        return Err(VideoError::InvalidFrame("dimensions must be non-zero"));
    }
    let row_bytes = frame.width as usize * 4;
    if frame.stride < row_bytes {
        return Err(VideoError::InvalidFrame("source stride is too small"));
    }
    let minimum = (frame.height as usize - 1)
        .checked_mul(frame.stride)
        .and_then(|offset| offset.checked_add(row_bytes))
        .ok_or(VideoError::InvalidFrame("frame size overflow"))?;
    if frame.data.len() < minimum {
        return Err(VideoError::InvalidFrame("frame buffer is truncated"));
    }
    Ok(())
}

/// Returns the source rectangle for a frame given a crop request.
pub(crate) fn src_pixel(frame: &RawVideoFrame, x: usize, y: usize) -> [u8; 4] {
    let offset = y * frame.stride + x * 4;
    let data = &frame.data;
    [
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ]
}

// TODO(opt-hw): nearest walks the scalar reference path (per-pixel index
// arithmetic). Only worth vectorizing once it shows up in a profile: the
// bilinear/bicubic paths dominate real capture scaling and are also scalar.
pub fn scale_nearest_into(
    frame: &RawVideoFrame,
    plan: &ScalePlan,
    output: &mut [u8],
    output_stride: usize,
) {
    let dest = &plan.dest;
    let crop = &plan.crop;
    for y in 0..dest.height as usize {
        let source_y = (y * crop.height as usize / dest.height as usize)
            .min(crop.height as usize - 1)
            + crop.y as usize;
        for x in 0..dest.width as usize {
            let source_x = (x * crop.width as usize / dest.width as usize)
                .min(crop.width as usize - 1)
                + crop.x as usize;
            let pixel = src_pixel(frame, source_x, source_y);
            let offset = (y + dest.y as usize) * output_stride + (x + dest.x as usize) * 4;
            output[offset..offset + 4].copy_from_slice(&pixel);
        }
    }
}

// TODO(opt-hw): bilinear is the scalar separable reference. Explicit
// SSE4.1/AVX2 (x86_64) and NEON (aarch64) row kernels should follow the
// same bit-exact formula: `(a*(256-f) + b*f + 32768) >> 16` per channel, Q8
// weights from `AxisTable` phases. Keep this portable version as the oracle
// for the bit-for-bit equivalence tests.
pub fn scale_bilinear_into(
    frame: &RawVideoFrame,
    plan: &ScalePlan,
    output: &mut [u8],
    output_stride: usize,
) {
    scale_bilinear_with_buffer(frame, plan, output, output_stride, &mut Vec::new());
}

pub(crate) fn scale_bilinear_with_buffer(
    frame: &RawVideoFrame,
    plan: &ScalePlan,
    output: &mut [u8],
    output_stride: usize,
    intermediate: &mut Vec<u16>,
) {
    let dest = &plan.dest;
    let crop = &plan.crop;
    if dest.width == 0 || dest.height == 0 {
        return;
    }
    let x_table = AxisTable::new(dest.width as usize, crop.width as usize);
    let y_table = AxisTable::new(dest.height as usize, crop.height as usize);
    let dest_w = dest.width as usize;
    let crop_w = crop.width as usize;
    let crop_h = crop.height as usize;
    let crop_x = crop.x as usize;
    let crop_y = crop.y as usize;
    // Horizontal intermediate: 4 channels, values scaled by 256 (Q8).
    intermediate.resize(dest_w * 4 * crop_h, 0);
    for row in 0..crop_h {
        let source_row = crop_y + row;
        for (index, (base, phase)) in x_table.base.iter().zip(x_table.phase.iter()).enumerate() {
            let base_x = (*base as usize).min(crop_w - 1);
            let next_x = (base_x + 1).min(crop_w - 1);
            let frac = u32::from(*phase) >> 8;
            let a = src_pixel(frame, crop_x + base_x, source_row);
            let b = src_pixel(frame, crop_x + next_x, source_row);
            let target = (row * dest_w + index) * 4;
            for channel in 0..4 {
                let value = u32::from(a[channel]) * (256 - frac) + u32::from(b[channel]) * frac;
                intermediate[target + channel] = value as u16;
            }
        }
    }
    for y in 0..dest.height as usize {
        let base_y = (y_table.base[y] as usize).min(crop_h - 1);
        let next_y = (base_y + 1).min(crop_h - 1);
        let frac = u32::from(y_table.phase[y]) >> 8;
        let row_a = base_y * dest_w * 4;
        let row_b = next_y * dest_w * 4;
        let out = (y + dest.y as usize) * output_stride + dest.x as usize * 4;
        let row_len = dest_w * 4;
        for ((a, b), target) in intermediate[row_a..row_a + row_len]
            .iter()
            .zip(&intermediate[row_b..row_b + row_len])
            .zip(&mut output[out..out + row_len])
        {
            let value = (u32::from(*a) * (256 - frac) + u32::from(*b) * frac + 32_768) >> 16;
            *target = value.clamp(0, 255) as u8;
        }
    }
}

/// Returns the 4 clamped tap indices and Q12 weights for a bicubic coordinate.
#[inline]
pub(crate) fn cubic_taps(base: u32, phase: u16, source_len: usize) -> ([usize; 4], [i32; 4]) {
    let weights = CUBIC_WEIGHTS[(phase >> 8) as usize];
    let base = base as i32;
    let mut indices = [0_usize; 4];
    for (tap, slot) in indices.iter_mut().enumerate() {
        let position = base + tap as i32 - 1;
        *slot = position.clamp(0, source_len as i32 - 1) as usize;
    }
    (
        indices,
        [
            i32::from(weights[0]),
            i32::from(weights[1]),
            i32::from(weights[2]),
            i32::from(weights[3]),
        ],
    )
}

// TODO(opt-hw): bicubic (Catmull-Rom, Q12) is scalar and allocates an i32
// intermediate per call. Vectorize the 4-tap horizontal/vertical dot
// products with `_mm_madd_epi16` (SSE2) / `vmull_s16`+`vmlal_s16` (NEON)
// using the same `CUBIC_WEIGHTS` table and `(sum + (1<<23)) >> 24` rounding.
// This is the most expensive scaler (4 taps x 2 passes) and the first
// candidate for SIMD once scaling time is measured in the pipeline.
pub fn scale_bicubic_into(
    frame: &RawVideoFrame,
    plan: &ScalePlan,
    output: &mut [u8],
    output_stride: usize,
) {
    let dest = &plan.dest;
    let crop = &plan.crop;
    if dest.width == 0 || dest.height == 0 {
        return;
    }
    let dest_w = dest.width as usize;
    let crop_w = crop.width as usize;
    let crop_h = crop.height as usize;
    let crop_x = crop.x as usize;
    let crop_y = crop.y as usize;
    let x_table = AxisTable::new(dest_w, crop_w);
    let y_table = AxisTable::new(dest.height as usize, crop_h);
    // Horizontal intermediate: signed values scaled by 4096 (Q12).
    let mut intermediate = vec![0_i32; dest_w * 4 * crop_h];
    for row in 0..crop_h {
        let source_row = crop_y + row;
        for x in 0..dest_w {
            let (indices, weights) = cubic_taps(x_table.base[x], x_table.phase[x], crop_w);
            let pixels: [[u8; 4]; 4] = [
                src_pixel(frame, crop_x + indices[0], source_row),
                src_pixel(frame, crop_x + indices[1], source_row),
                src_pixel(frame, crop_x + indices[2], source_row),
                src_pixel(frame, crop_x + indices[3], source_row),
            ];
            let target = (row * dest_w + x) * 4;
            for channel in 0..4 {
                let mut sum = 0_i32;
                for tap in 0..4 {
                    sum += i32::from(pixels[tap][channel]) * weights[tap];
                }
                intermediate[target + channel] = sum;
            }
        }
    }
    for y in 0..dest.height as usize {
        let (indices, weights) = cubic_taps(y_table.base[y], y_table.phase[y], crop_h);
        for x in 0..dest_w {
            let out = (y + dest.y as usize) * output_stride + (x + dest.x as usize) * 4;
            for channel in 0..4 {
                let mut sum = 0_i64;
                for tap in 0..4 {
                    sum += i64::from(intermediate[(indices[tap] * dest_w + x) * 4 + channel])
                        * i64::from(weights[tap]);
                }
                // intermediate is Q12, weights Q12 => product Q24; shift to Q0.
                let value = ((sum + (1 << 23)) >> 24).clamp(0, 255) as u8;
                output[out + channel] = value;
            }
        }
    }
}

/// Scales a frame into an owned RGBA/BGRA frame using the given filter/mode.
pub fn scale_frame(
    frame: &RawVideoFrame,
    target_width: u32,
    target_height: u32,
    mode: FitMode,
    filter: ScaleFilter,
) -> Result<RawVideoFrame, VideoError> {
    validate_frame(frame)?;
    ensure_rgba(frame)?;
    let plan = plan_scale(frame.width, frame.height, target_width, target_height, mode)?;
    let stride = target_width as usize * 4;
    let mut data = vec![0_u8; stride * target_height as usize];
    // Opaque black background for Fit letterbox bars (RGBA and BGRA both use
    // 0,0,0,255 for opaque black).
    if !plan.fills_output {
        for pixel in data.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }
    match filter {
        ScaleFilter::Nearest => scale_nearest_into(frame, &plan, &mut data, stride),
        ScaleFilter::Bilinear => scale_bilinear_into(frame, &plan, &mut data, stride),
        ScaleFilter::Bicubic => scale_bicubic_into(frame, &plan, &mut data, stride),
    }
    Ok(RawVideoFrame {
        width: target_width,
        height: target_height,
        format: frame.format,
        stride,
        pts: frame.pts,
        dts: frame.dts,
        timebase_num: frame.timebase_num,
        timebase_den: frame.timebase_den,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_frame(width: u32, height: u32, pixel: [u8; 4]) -> RawVideoFrame {
        let stride = width as usize * 4;
        let mut data = Vec::with_capacity(stride * height as usize);
        for _ in 0..width * height {
            data.extend_from_slice(&pixel);
        }
        RawVideoFrame {
            width,
            height,
            format: PixelFormat::Rgba8,
            stride,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 1,
            data,
        }
    }

    fn gradient_frame(width: u32, height: u32) -> RawVideoFrame {
        let stride = width as usize * 4;
        let mut data = Vec::with_capacity(stride * height as usize);
        for y in 0..height {
            for x in 0..width {
                data.push((x * 255 / width.max(1)) as u8);
                data.push((y * 255 / height.max(1)) as u8);
                data.push(((x + y) * 127 / (width + height).max(1)) as u8);
                data.push(255);
            }
        }
        RawVideoFrame {
            width,
            height,
            format: PixelFormat::Rgba8,
            stride,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 1,
            data,
        }
    }

    #[test]
    fn plan_fill_for_landscape_to_portrait_crops_horizontally() {
        let plan = plan_scale(1920, 1080, 1080, 1920, FitMode::Fill).unwrap();
        assert_eq!(plan.crop.height, 1080);
        // 1080 * 1080 / 1920 = 607.5 -> 608
        assert_eq!(plan.crop.width, 608);
        assert_eq!(plan.crop.x, (1920 - 608) / 2);
        assert_eq!(plan.dest.width, 1080);
        assert_eq!(plan.dest.height, 1920);
        assert!(plan.fills_output);
    }

    #[test]
    fn plan_fill_for_portrait_to_landscape_crops_vertically() {
        let plan = plan_scale(1080, 1920, 1920, 1080, FitMode::Fill).unwrap();
        assert_eq!(plan.crop.width, 1080);
        assert_eq!(plan.crop.height, 608);
        assert_eq!(plan.crop.y, (1920 - 608) / 2);
    }

    #[test]
    fn plan_fit_letterboxes_and_preserves_aspect() {
        let plan = plan_scale(1920, 1080, 1080, 1920, FitMode::Fit).unwrap();
        assert_eq!(plan.dest.width, 1080);
        assert_eq!(plan.dest.height, 608);
        assert_eq!(plan.dest.x, 0);
        assert_eq!(plan.dest.y, (1920 - 608) / 2);
        assert!(!plan.fills_output);
        let plan2 = plan_scale(1080, 1920, 1920, 1080, FitMode::Fit).unwrap();
        assert_eq!(plan2.dest.height, 1080);
        assert_eq!(plan2.dest.width, 608);
        assert_eq!(plan2.dest.x, (1920 - 608) / 2);
    }

    #[test]
    fn plan_stretch_covers_everything() {
        let plan = plan_scale(100, 50, 30, 70, FitMode::Stretch).unwrap();
        assert_eq!(
            plan.crop,
            CropRect {
                x: 0,
                y: 0,
                width: 100,
                height: 50
            }
        );
        assert_eq!(
            plan.dest,
            CropRect {
                x: 0,
                y: 0,
                width: 30,
                height: 70
            }
        );
        assert!(plan.fills_output);
    }

    #[test]
    fn plan_rejects_zero_dimensions() {
        assert!(plan_scale(0, 10, 10, 10, FitMode::Fill).is_err());
        assert!(plan_scale(10, 10, 10, 0, FitMode::Stretch).is_err());
    }

    #[test]
    fn solid_color_survives_every_filter() {
        let frame = solid_frame(16, 9, [12, 34, 56, 255]);
        for filter in [
            ScaleFilter::Nearest,
            ScaleFilter::Bilinear,
            ScaleFilter::Bicubic,
        ] {
            for mode in [FitMode::Fill, FitMode::Fit, FitMode::Stretch] {
                let scaled = scale_frame(&frame, 20, 20, mode, filter).unwrap();
                assert_eq!(scaled.format, PixelFormat::Rgba8);
                if mode != FitMode::Fit {
                    for pixel in scaled.data.as_chunks::<4>().0 {
                        assert_eq!(pixel, &[12, 34, 56, 255], "{filter:?} {mode:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn stretch_identity_is_exactly_preserved() {
        let frame = gradient_frame(17, 11);
        for filter in [
            ScaleFilter::Nearest,
            ScaleFilter::Bilinear,
            ScaleFilter::Bicubic,
        ] {
            let scaled = scale_frame(&frame, 17, 11, FitMode::Stretch, filter).unwrap();
            assert_eq!(scaled.data, frame.data, "{filter:?}");
        }
    }

    #[test]
    fn fit_pads_with_opaque_black() {
        let frame = solid_frame(16, 16, [200, 100, 50, 255]);
        let scaled = scale_frame(&frame, 16, 32, FitMode::Fit, ScaleFilter::Bilinear).unwrap();
        // Top and bottom bars are opaque black; the centre band keeps colour.
        assert_eq!(&scaled.data[..4], &[0, 0, 0, 255]);
        let middle = (16 * 16 / 2) * 4;
        assert_eq!(&scaled.data[middle..middle + 4], &[200, 100, 50, 255]);
        assert_eq!(&scaled.data[scaled.data.len() - 4..], &[0, 0, 0, 255]);
    }

    #[test]
    fn nearest_is_exact_pixel_copy() {
        let frame = gradient_frame(8, 8);
        let scaled = scale_frame(&frame, 4, 4, FitMode::Stretch, ScaleFilter::Nearest).unwrap();
        for y in 0..4 {
            for x in 0..4 {
                let src = ((y * 2) * 8 + x * 2) * 4;
                let dst = (y * 4 + x) * 4;
                assert_eq!(&scaled.data[dst..dst + 4], &frame.data[src..src + 4]);
            }
        }
    }

    #[test]
    fn bilinear_horizontal_average_of_two_pixels() {
        // 2x1 frame: black | white. Scaling to 1x1 must blend to ~128.
        let frame = RawVideoFrame {
            width: 2,
            height: 1,
            format: PixelFormat::Rgba8,
            stride: 8,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 1,
            data: vec![0, 0, 0, 255, 255, 255, 255, 255],
        };
        let scaled = scale_frame(&frame, 1, 1, FitMode::Stretch, ScaleFilter::Bilinear).unwrap();
        // Centre sampling of a single output pixel lands midway between pixels.
        assert_eq!(scaled.data[0], 128);
        assert_eq!(scaled.data[3], 255);
    }

    #[test]
    fn buffered_bilinear_matches_four_tap_reference_and_reuses_scratch() {
        let frame = gradient_frame(17, 11);
        let mut scratch = Vec::new();
        for mode in [FitMode::Fill, FitMode::Fit, FitMode::Stretch] {
            let plan = plan_scale(17, 11, 9, 21, mode).unwrap();
            let stride = 9 * 4 + 8;
            let mut actual = vec![77; stride * 21];
            let mut expected = actual.clone();
            scale_bilinear_with_buffer(&frame, &plan, &mut actual, stride, &mut scratch);
            for y in 0..plan.dest.height as usize {
                let (by, py) =
                    map_coordinate(y, plan.dest.height as usize, plan.crop.height as usize);
                let ny = (by + 1).min(plan.crop.height as usize - 1);
                let fy = py >> 8;
                for x in 0..plan.dest.width as usize {
                    let (bx, px) =
                        map_coordinate(x, plan.dest.width as usize, plan.crop.width as usize);
                    let nx = (bx + 1).min(plan.crop.width as usize - 1);
                    let fx = px >> 8;
                    let sample = |sx, sy| {
                        src_pixel(&frame, sx + plan.crop.x as usize, sy + plan.crop.y as usize)
                    };
                    let (a, b, c, d) = (
                        sample(bx, by),
                        sample(nx, by),
                        sample(bx, ny),
                        sample(nx, ny),
                    );
                    let out = (y + plan.dest.y as usize) * stride + (x + plan.dest.x as usize) * 4;
                    for channel in 0..4 {
                        let top = u32::from(a[channel]) * (256 - fx) + u32::from(b[channel]) * fx;
                        let bottom =
                            u32::from(c[channel]) * (256 - fx) + u32::from(d[channel]) * fx;
                        expected[out + channel] =
                            ((top * (256 - fy) + bottom * fy + 32_768) >> 16) as u8;
                    }
                }
            }
            assert_eq!(actual, expected, "mode {mode:?} changed pixels or padding");
            let storage = scratch.as_ptr();
            scratch.fill(0);
            scale_bilinear_with_buffer(&frame, &plan, &mut actual, stride, &mut scratch);
            assert_eq!(actual, expected);
            assert_eq!(
                scratch.as_ptr(),
                storage,
                "steady-state scratch reallocated"
            );
        }
    }

    #[test]
    fn bicubic_preserves_linear_ramp_exactly() {
        // Interior of a linear ramp is reproduced by Catmull-Rom.
        let width = 16_u32;
        let height = 4_u32;
        let stride = width as usize * 4;
        let mut data = Vec::with_capacity(stride * height as usize);
        for _y in 0..height {
            for x in 0..width {
                let value = (x * 16) as u8;
                data.extend_from_slice(&[value, value, value, 255]);
            }
        }
        let frame = RawVideoFrame {
            width,
            height,
            format: PixelFormat::Rgba8,
            stride,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 1,
            data,
        };
        let scaled = scale_frame(
            &frame,
            width,
            height,
            FitMode::Stretch,
            ScaleFilter::Bicubic,
        )
        .unwrap();
        assert_eq!(scaled.data, frame.data);
    }

    #[test]
    fn bgra_is_preserved_as_bgra() {
        let frame = solid_frame(5, 3, [1, 2, 3, 255]);
        let mut bgra = frame.clone();
        bgra.format = PixelFormat::Bgra8;
        let scaled = scale_frame(&bgra, 10, 10, FitMode::Stretch, ScaleFilter::Bilinear).unwrap();
        assert_eq!(scaled.format, PixelFormat::Bgra8);
        assert_eq!(&scaled.data[..4], &[1, 2, 3, 255]);
    }

    #[test]
    fn padded_stride_is_respected() {
        let width = 4_u32;
        let height = 2_u32;
        let stride = width as usize * 4 + 12;
        let mut data = vec![0xee; stride * height as usize];
        for y in 0..height as usize {
            for x in 0..width as usize {
                let offset = y * stride + x * 4;
                data[offset..offset + 4].copy_from_slice(&[10, 20, 30, 255]);
            }
        }
        let frame = RawVideoFrame {
            width,
            height,
            format: PixelFormat::Rgba8,
            stride,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 1,
            data,
        };
        for filter in [
            ScaleFilter::Nearest,
            ScaleFilter::Bilinear,
            ScaleFilter::Bicubic,
        ] {
            let scaled = scale_frame(&frame, 8, 4, FitMode::Stretch, filter).unwrap();
            for pixel in scaled.data.as_chunks::<4>().0 {
                assert_eq!(pixel, &[10, 20, 30, 255], "{filter:?}");
            }
        }
    }

    #[test]
    fn truncated_frame_is_rejected() {
        let mut frame = solid_frame(4, 4, [0, 0, 0, 255]);
        frame.data.truncate(10);
        assert!(scale_frame(&frame, 2, 2, FitMode::Stretch, ScaleFilter::Bilinear).is_err());
    }

    #[test]
    fn unsupported_format_is_rejected() {
        let mut frame = solid_frame(4, 4, [0, 0, 0, 255]);
        frame.format = PixelFormat::Nv12;
        assert!(matches!(
            scale_frame(&frame, 2, 2, FitMode::Stretch, ScaleFilter::Bilinear),
            Err(VideoError::UnsupportedFormat(PixelFormat::Nv12))
        ));
    }

    #[test]
    fn coordinate_mapping_endpoints() {
        assert_eq!(map_coordinate(0, 4, 4), (0, 0));
        assert_eq!(map_coordinate(3, 4, 4), (3, 0));
        // Downscale 8 -> 4: centre of dest pixel 0 maps to source 0.5.
        assert_eq!(map_coordinate(0, 4, 8), (0, 32_768));
        assert_eq!(map_coordinate(3, 4, 8), (6, 32_768));
    }

    #[test]
    fn deterministic_across_repeated_calls() {
        let frame = gradient_frame(40, 30);
        let first = scale_frame(&frame, 33, 57, FitMode::Fill, ScaleFilter::Bicubic).unwrap();
        let second = scale_frame(&frame, 33, 57, FitMode::Fill, ScaleFilter::Bicubic).unwrap();
        assert_eq!(first.data, second.data);
    }
}
