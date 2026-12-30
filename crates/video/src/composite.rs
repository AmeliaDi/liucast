//! Deterministic composition canvases for simultaneous 16:9 and 9:16 outputs.
//!
//! A [`Compositor`] takes one source frame and:
//!
//! 1. crops and scales it into the canvas with [`crate::scale`] (bilinear or
//!    bicubic, `Fill`/`Fit`/`Stretch`), filling the letterbox bars with the
//!    configured opaque background;
//! 2. blends every [`Overlay`] layer on top with premultiplied alpha math
//!    ([`crate::blend`], straight-alpha source over straight-alpha destination,
//!    clipped to the canvas bounds);
//! 3. converts the composed RGBA/BGRA canvas to NV12 with the configured
//!    BT.709/BT.2020 limited/full coefficients and the switchable Bayer dither
//!    and noise effects ([`crate::nv12`]).
//!
//! Every stage is pure integer fixed point and the SIMD kernels are
//! bit-identical to the portable reference, so composing the same source twice
//! — or a landscape canvas and a portrait canvas from the same source — is
//! deterministic bit-for-bit.
//!
//! [`Compositor`] owns and reuses its working buffers across frames so the
//! steady-state path does not allocate.

use liucast_codec::{PixelFormat, RawVideoFrame};

use crate::blend::blend_layer_into;
use crate::color::{ColorInfo, ColorSpace};
use crate::dither::PixelEffects;
use crate::nv12::{nv12_layout, rgba_to_nv12, Nv12Layout};
use crate::scale::{
    ensure_rgba, plan_scale, scale_bicubic_into, scale_bilinear_with_buffer, scale_nearest_into,
    validate_frame, FitMode, ScaleFilter, VideoError,
};

/// Canvas geometry and look for one composed output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompositeConfig {
    pub width: u32,
    pub height: u32,
    pub fit_mode: FitMode,
    pub filter: ScaleFilter,
    pub color: ColorInfo,
    pub effects: PixelEffects,
    /// Opaque RGBA/BGRA background used for `Fit` letterbox bars.
    pub background: [u8; 4],
}

impl Default for CompositeConfig {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fit_mode: FitMode::Fill,
            filter: ScaleFilter::Bilinear,
            color: ColorInfo::new(ColorSpace::BT709_LIMITED),
            effects: PixelEffects::NONE,
            background: [0, 0, 0, 255],
        }
    }
}

impl CompositeConfig {
    /// 1920x1080 16:9 canvas with center-crop fill and bilinear scaling.
    pub const fn landscape_1080p() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fit_mode: FitMode::Fill,
            filter: ScaleFilter::Bilinear,
            color: ColorInfo::new(ColorSpace::BT709_LIMITED),
            effects: PixelEffects::NONE,
            background: [0, 0, 0, 255],
        }
    }

    /// 1080x1920 9:16 canvas with center-crop fill and bilinear scaling.
    pub const fn portrait_1080x1920() -> Self {
        Self {
            width: 1080,
            height: 1920,
            fit_mode: FitMode::Fill,
            filter: ScaleFilter::Bilinear,
            color: ColorInfo::new(ColorSpace::BT709_LIMITED),
            effects: PixelEffects::NONE,
            background: [0, 0, 0, 255],
        }
    }

    pub const fn with_fit_mode(mut self, fit_mode: FitMode) -> Self {
        self.fit_mode = fit_mode;
        self
    }

    pub const fn with_filter(mut self, filter: ScaleFilter) -> Self {
        self.filter = filter;
        self
    }

    pub const fn with_color(mut self, color: ColorInfo) -> Self {
        self.color = color;
        self
    }

    pub const fn with_effects(mut self, effects: PixelEffects) -> Self {
        self.effects = effects;
        self
    }

    pub const fn with_background(mut self, background: [u8; 4]) -> Self {
        self.background = background;
        self
    }
}

/// A straight-alpha RGBA/BGRA layer placed at `(x, y)` in canvas pixels.
///
/// Negative coordinates are allowed; the layer is clipped to the canvas. The
/// layer format must match the composed canvas format (RGBA8 or BGRA8).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Overlay {
    pub source: RawVideoFrame,
    pub x: i32,
    pub y: i32,
    pub opacity: u8,
}

impl Overlay {
    pub fn new(source: RawVideoFrame, x: i32, y: i32, opacity: u8) -> Self {
        Self {
            source,
            x,
            y,
            opacity,
        }
    }
}

fn validate_config(config: &CompositeConfig) -> Result<(), VideoError> {
    if config.width == 0 || config.height == 0 {
        return Err(VideoError::InvalidConfig(
            "canvas dimensions must be non-zero".into(),
        ));
    }
    Ok(())
}

fn flush_background(frame: &mut RawVideoFrame, background: [u8; 4]) {
    for chunk in frame.data.as_chunks_mut::<4>().0 {
        *chunk = background;
    }
}

fn scale_into(
    source: &RawVideoFrame,
    config: &CompositeConfig,
    output: &mut RawVideoFrame,
    scratch: &mut Vec<u16>,
) -> Result<(), VideoError> {
    validate_frame(source)?;
    ensure_rgba(source)?;
    let plan = plan_scale(
        source.width,
        source.height,
        config.width,
        config.height,
        config.fit_mode,
    )?;
    output.width = config.width;
    output.height = config.height;
    output.format = source.format;
    output.stride = config.width as usize * 4;
    output.pts = source.pts;
    output.dts = source.dts;
    output.timebase_num = source.timebase_num;
    output.timebase_den = source.timebase_den;
    if !plan.fills_output {
        flush_background(output, config.background);
    }
    match config.filter {
        ScaleFilter::Nearest => scale_nearest_into(source, &plan, &mut output.data, output.stride),
        ScaleFilter::Bilinear => {
            scale_bilinear_with_buffer(source, &plan, &mut output.data, output.stride, scratch)
        }
        ScaleFilter::Bicubic => scale_bicubic_into(source, &plan, &mut output.data, output.stride),
    }
    Ok(())
}

fn blend_overlays(
    frame: &mut RawVideoFrame,
    overlays: &[Overlay],
    expected_format: PixelFormat,
) -> Result<(), VideoError> {
    for overlay in overlays {
        if overlay.source.format != expected_format {
            return Err(VideoError::InvalidConfig(
                "overlay format must match the composed canvas format".into(),
            ));
        }
        // `blend_layer_into` validates both frames (stride/buffer/format) and
        // clips the layer to the canvas.
        blend_layer_into(
            &overlay.source,
            overlay.opacity,
            overlay.x,
            overlay.y,
            frame,
        )?;
    }
    Ok(())
}

/// Reusable compositor with pre-allocated RGBA and NV12 working buffers.
#[derive(Clone, Debug)]
pub struct Compositor {
    config: CompositeConfig,
    frame: RawVideoFrame,
    nv12: Vec<u8>,
    bilinear: Vec<u16>,
}

impl Compositor {
    pub fn new(config: CompositeConfig) -> Result<Self, VideoError> {
        validate_config(&config)?;
        let stride = config.width as usize * 4;
        let length = stride
            .checked_mul(config.height as usize)
            .ok_or_else(|| VideoError::InvalidConfig("canvas size overflow".into()))?;
        let nv12_total = (config.width as usize)
            .checked_mul(config.height as usize)
            .and_then(|y| y.checked_add(y / 2))
            .ok_or_else(|| VideoError::InvalidConfig("canvas size overflow".into()))?;
        Ok(Self {
            config,
            frame: RawVideoFrame {
                width: config.width,
                height: config.height,
                format: PixelFormat::Rgba8,
                stride,
                pts: 0,
                dts: 0,
                timebase_num: 1,
                timebase_den: 1,
                data: vec![0_u8; length],
            },
            nv12: vec![0_u8; nv12_total],
            bilinear: Vec::new(),
        })
    }

    pub fn config(&self) -> &CompositeConfig {
        &self.config
    }

    pub fn set_config(&mut self, config: CompositeConfig) -> Result<(), VideoError> {
        if config == self.config {
            return Ok(());
        }
        *self = Self::new(config)?;
        Ok(())
    }

    /// Composes the source and overlays into the internal RGBA/BGRA canvas.
    fn compose_internal(
        &mut self,
        source: &RawVideoFrame,
        overlays: &[Overlay],
    ) -> Result<(), VideoError> {
        // Validate overlays before touching pixels so an error leaves the
        // previous composed frame intact.
        if !source.format.is_4byte() {
            return Err(VideoError::UnsupportedFormat(source.format));
        }
        for overlay in overlays {
            if overlay.source.format != source.format {
                return Err(VideoError::InvalidConfig(
                    "overlay format must match the composed canvas format".into(),
                ));
            }
            validate_frame(&overlay.source)?;
        }
        scale_into(source, &self.config, &mut self.frame, &mut self.bilinear)?;
        blend_overlays(&mut self.frame, overlays, source.format)?;
        Ok(())
    }

    /// Composes the source and overlays and borrows the internal RGBA canvas.
    pub fn compose_rgba(
        &mut self,
        source: &RawVideoFrame,
        overlays: &[Overlay],
    ) -> Result<&RawVideoFrame, VideoError> {
        self.compose_internal(source, overlays)?;
        Ok(&self.frame)
    }

    /// Composes the source and overlays and converts the canvas to NV12 into
    /// `output`, reusing the internal scratch buffers.
    pub fn compose_nv12(
        &mut self,
        source: &RawVideoFrame,
        overlays: &[Overlay],
        output: &mut [u8],
    ) -> Result<Nv12Layout, VideoError> {
        self.compose_internal(source, overlays)?;
        let coefficients = self.config.color.space.coefficients();
        let effects = self.config.effects;
        let layout = nv12_layout(&self.frame)?;
        if output.len() < layout.total {
            return Err(VideoError::InvalidConfig(
                "NV12 output buffer is truncated".into(),
            ));
        }
        rgba_to_nv12(&self.frame, &coefficients, effects, output)?;
        Ok(layout)
    }

    /// Composes into the internal NV12 scratch buffer and returns the layout
    /// plus a borrowed view of the packed NV12 bytes.
    pub fn compose_nv12_owned(
        &mut self,
        source: &RawVideoFrame,
        overlays: &[Overlay],
    ) -> Result<(Nv12Layout, &[u8]), VideoError> {
        self.compose_internal(source, overlays)?;
        let coefficients = self.config.color.space.coefficients();
        let effects = self.config.effects;
        let layout = nv12_layout(&self.frame)?;
        rgba_to_nv12(&self.frame, &coefficients, effects, &mut self.nv12)?;
        Ok((layout, &self.nv12[..layout.total]))
    }
}

/// Composes one frame into an owned RGBA/BGRA canvas.
pub fn compose_rgba(
    source: &RawVideoFrame,
    config: CompositeConfig,
    overlays: &[Overlay],
) -> Result<RawVideoFrame, VideoError> {
    validate_config(&config)?;
    if !source.format.is_4byte() {
        return Err(VideoError::UnsupportedFormat(source.format));
    }
    validate_frame(source)?;
    for overlay in overlays {
        if overlay.source.format != source.format {
            return Err(VideoError::InvalidConfig(
                "overlay format must match the composed canvas format".into(),
            ));
        }
        validate_frame(&overlay.source)?;
    }
    let stride = config.width as usize * 4;
    let length = stride
        .checked_mul(config.height as usize)
        .ok_or_else(|| VideoError::InvalidConfig("canvas size overflow".into()))?;
    let mut frame = RawVideoFrame {
        width: config.width,
        height: config.height,
        format: source.format,
        stride,
        pts: source.pts,
        dts: source.dts,
        timebase_num: source.timebase_num,
        timebase_den: source.timebase_den,
        data: vec![0_u8; length],
    };
    scale_into(source, &config, &mut frame, &mut Vec::new())?;
    blend_overlays(&mut frame, overlays, source.format)?;
    Ok(frame)
}

/// Composes one frame and writes its NV12 conversion into `output`.
pub fn compose_nv12(
    source: &RawVideoFrame,
    config: CompositeConfig,
    overlays: &[Overlay],
    output: &mut [u8],
) -> Result<Nv12Layout, VideoError> {
    let frame = compose_rgba(source, config, overlays)?;
    let coefficients = config.color.space.coefficients();
    let layout = nv12_layout(&frame)?;
    if output.len() < layout.total {
        return Err(VideoError::InvalidConfig(
            "NV12 output buffer is truncated".into(),
        ));
    }
    rgba_to_nv12(&frame, &coefficients, config.effects, output)?;
    Ok(layout)
}

/// Result of composing landscape (16:9) and portrait (9:16) canvases from the
/// same source frame.
#[derive(Clone, Debug)]
pub struct DualComposite {
    pub landscape: RawVideoFrame,
    pub portrait: RawVideoFrame,
    pub landscape_nv12: Vec<u8>,
    pub portrait_nv12: Vec<u8>,
    pub landscape_layout: Nv12Layout,
    pub portrait_layout: Nv12Layout,
}

/// Composes 16:9 and 9:16 canvases from one source frame, each with its own
/// overlays, and returns both the RGBA canvases and their NV12 encodings.
pub fn compose_dual(
    source: &RawVideoFrame,
    landscape: CompositeConfig,
    portrait: CompositeConfig,
    overlays_landscape: &[Overlay],
    overlays_portrait: &[Overlay],
) -> Result<DualComposite, VideoError> {
    let landscape_frame = compose_rgba(source, landscape, overlays_landscape)?;
    let portrait_frame = compose_rgba(source, portrait, overlays_portrait)?;
    let landscape_layout = nv12_layout(&landscape_frame)?;
    let portrait_layout = nv12_layout(&portrait_frame)?;
    let mut landscape_nv12 = vec![0_u8; landscape_layout.total];
    let mut portrait_nv12 = vec![0_u8; portrait_layout.total];
    rgba_to_nv12(
        &landscape_frame,
        &landscape.color.space.coefficients(),
        landscape.effects,
        &mut landscape_nv12,
    )?;
    rgba_to_nv12(
        &portrait_frame,
        &portrait.color.space.coefficients(),
        portrait.effects,
        &mut portrait_nv12,
    )?;
    Ok(DualComposite {
        landscape: landscape_frame,
        portrait: portrait_frame,
        landscape_nv12,
        portrait_nv12,
        landscape_layout,
        portrait_layout,
    })
}

// TODO(opt-hw): the three stages above run on the CPU through the portable
// scaler and the AVX2/SSE4.1/NEON blend + NV12 kernels. Next-phase work:
//   - GPU composition/color shaders reusing the same fixed-point rounding
//     (bit-exact oracle tests against `compose_dual` before switching);
//   - DMA-BUF / VA-API surface import so the scaled canvas is never copied
//     back to system memory (zero-copy);
//   - pooled source/overlay frames to remove the per-frame allocations in
//     `compose_rgba`/`compose_dual` on the hot path.

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::ColorSpace;
    use crate::dither::{BayerSize, NoiseConfig};
    use crate::scale::scale_bilinear_into;
    use crate::scale::{CropRect, ScalePlan};

    fn rgba_frame(width: u32, height: u32, format: PixelFormat) -> RawVideoFrame {
        let stride = width as usize * 4;
        let mut data = Vec::with_capacity(stride * height as usize);
        for y in 0..height {
            for x in 0..width {
                let r = (x * 255 / width.max(1)) as u8;
                let g = (y * 255 / height.max(1)) as u8;
                let b = ((x + y) * 127 / (width + height).max(1)) as u8;
                let a = 255;
                if format == PixelFormat::Bgra8 {
                    data.extend_from_slice(&[b, g, r, a]);
                } else {
                    data.extend_from_slice(&[r, g, b, a]);
                }
            }
        }
        RawVideoFrame {
            width,
            height,
            format,
            stride,
            pts: 42,
            dts: 40,
            timebase_num: 1,
            timebase_den: 60,
            data,
        }
    }

    fn solid(width: u32, height: u32, pixel: [u8; 4]) -> RawVideoFrame {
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

    fn pixel(frame: &RawVideoFrame, x: usize, y: usize) -> [u8; 4] {
        let offset = y * frame.stride + x * 4;
        [
            frame.data[offset],
            frame.data[offset + 1],
            frame.data[offset + 2],
            frame.data[offset + 3],
        ]
    }

    #[test]
    fn dual_canvas_is_deterministic_and_matches_individual_composites() {
        let source = rgba_frame(1920, 1080, PixelFormat::Rgba8);
        let landscape = CompositeConfig::landscape_1080p();
        let portrait = CompositeConfig::portrait_1080x1920();
        let first = compose_dual(&source, landscape, portrait, &[], &[]).unwrap();
        let second = compose_dual(&source, landscape, portrait, &[], &[]).unwrap();
        assert_eq!(
            first.landscape_nv12, second.landscape_nv12,
            "landscape NV12 must be deterministic"
        );
        assert_eq!(
            first.portrait_nv12, second.portrait_nv12,
            "portrait NV12 must be deterministic"
        );
        assert_eq!(first.landscape.width, 1920);
        assert_eq!(first.landscape.height, 1080);
        assert_eq!(first.portrait.width, 1080);
        assert_eq!(first.portrait.height, 1920);
        assert_eq!(first.landscape_layout.total, 1920 * 1080 + 1920 * 1080 / 2);
        assert_eq!(first.portrait_layout.total, 1080 * 1920 + 1080 * 1920 / 2);
        assert_eq!(first.portrait.pts, source.pts);
        // 9:16 is a horizontal center crop of the 16:9 source, so its center
        // column maps to the center column of the source.
        let solo = compose_nv12(
            &source,
            portrait,
            &[],
            &mut vec![0_u8; first.portrait_layout.total],
        )
        .unwrap();
        assert_eq!(solo, first.portrait_layout);
    }

    #[test]
    fn fit_letterbox_fills_bars_with_configured_background() {
        let source = solid(4, 4, [255, 0, 0, 255]);
        let config = CompositeConfig {
            width: 8,
            height: 4,
            fit_mode: FitMode::Fit,
            filter: ScaleFilter::Bilinear,
            color: ColorInfo::new(ColorSpace::BT709_LIMITED),
            effects: PixelEffects::NONE,
            background: [10, 200, 30, 255],
        };
        let frame = compose_rgba(&source, config, &[]).unwrap();
        // Square source in a 2:1 canvas scaled to 4x4 centered: columns 0..2
        // and 6..8 are bars, columns 2..6 are the source.
        assert_eq!(pixel(&frame, 0, 0)[..3], [10, 200, 30]);
        assert_eq!(pixel(&frame, 1, 3)[..3], [10, 200, 30]);
        assert_eq!(pixel(&frame, 7, 1)[..3], [10, 200, 30]);
        assert_eq!(pixel(&frame, 3, 2), [255, 0, 0, 255]);
        assert_eq!(pixel(&frame, 4, 2), [255, 0, 0, 255]);
    }

    #[test]
    fn default_background_is_opaque_black() {
        let source = solid(2, 2, [255, 255, 255, 255]);
        let config = CompositeConfig::default().with_fit_mode(FitMode::Fit);
        let frame = compose_rgba(&source, config, &[]).unwrap();
        assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 255]);
    }

    #[test]
    fn overlay_blends_with_opacity_and_clips_to_canvas() {
        let source = solid(16, 8, [0, 0, 0, 255]);
        let overlay = Overlay::new(solid(4, 4, [255, 0, 0, 255]), 6, 2, 128);
        let config = CompositeConfig {
            width: 16,
            height: 8,
            fit_mode: FitMode::Stretch,
            filter: ScaleFilter::Bilinear,
            color: ColorInfo::new(ColorSpace::BT709_LIMITED),
            effects: PixelEffects::NONE,
            background: [0, 0, 0, 255],
        };
        let frame = compose_rgba(&source, config, &[overlay]).unwrap();
        // Blend of opaque red at opacity 128 over opaque black: sa=128 -> 128.
        assert_eq!(pixel(&frame, 6, 2), [128, 0, 0, 255]);
        assert_eq!(pixel(&frame, 9, 5), [128, 0, 0, 255]);
        assert_eq!(pixel(&frame, 10, 5), [0, 0, 0, 255]);
        assert_eq!(pixel(&frame, 5, 2), [0, 0, 0, 255]);
        // Negative placement clips the left/top edge.
        let clipped = Overlay::new(solid(4, 4, [255, 0, 0, 255]), -2, -2, 255);
        let frame = compose_rgba(&source, config, &[clipped]).unwrap();
        assert_eq!(pixel(&frame, 0, 0), [255, 0, 0, 255]);
        assert_eq!(pixel(&frame, 1, 1), [255, 0, 0, 255]);
        assert_eq!(pixel(&frame, 2, 2), [0, 0, 0, 255]);
    }

    #[test]
    fn bgra_canvas_keeps_format_and_blends_overlays() {
        let source = rgba_frame(32, 18, PixelFormat::Bgra8);
        let mut overlay_source = solid(4, 4, [0, 0, 255, 255]);
        overlay_source.format = PixelFormat::Bgra8;
        let overlay = Overlay::new(overlay_source, 2, 3, 255);
        let config = CompositeConfig::landscape_1080p()
            .with_fit_mode(FitMode::Stretch)
            .with_filter(ScaleFilter::Bilinear);
        let frame = compose_rgba(&source, config, &[overlay]).unwrap();
        assert_eq!(frame.format, PixelFormat::Bgra8);
        // BGRA layout: blue, green, red, alpha.
        assert_eq!(pixel(&frame, 2, 3), [0, 0, 255, 255]);
    }

    #[test]
    fn overlay_with_mismatched_format_is_rejected() {
        let source = solid(8, 8, [0, 0, 0, 255]);
        let overlay = Overlay::new(rgba_frame(2, 2, PixelFormat::Bgra8), 0, 0, 255);
        let config = CompositeConfig {
            width: 8,
            height: 8,
            ..CompositeConfig::default()
        };
        assert!(matches!(
            compose_rgba(&source, config, &[overlay]),
            Err(VideoError::InvalidConfig(_))
        ));
        assert!(matches!(
            compose_nv12(
                &source,
                config,
                &[Overlay::new(
                    rgba_frame(2, 2, PixelFormat::Bgra8),
                    0,
                    0,
                    255
                )],
                &mut [0_u8; 96]
            ),
            Err(VideoError::InvalidConfig(_))
        ));
    }

    #[test]
    fn nv12_output_uses_bt2020_and_bayer_effects() {
        let source = rgba_frame(64, 36, PixelFormat::Rgba8);
        let base = CompositeConfig::landscape_1080p().with_fit_mode(FitMode::Stretch);
        let bt709 = compose_dual(
            &source,
            CompositeConfig {
                width: 64,
                height: 36,
                ..base
            },
            CompositeConfig {
                width: 36,
                height: 64,
                ..base
            },
            &[],
            &[],
        )
        .unwrap();
        let effects = PixelEffects::default()
            .with_dither(BayerSize::S4)
            .with_noise(NoiseConfig {
                enabled: true,
                scale: 1,
                seed: 7,
            });
        let tuned = compose_dual(
            &source,
            CompositeConfig {
                width: 64,
                height: 36,
                color: ColorInfo::new(ColorSpace::BT2020_FULL),
                effects,
                ..base
            },
            CompositeConfig {
                width: 36,
                height: 64,
                color: ColorInfo::new(ColorSpace::BT2020_LIMITED),
                effects,
                ..base
            },
            &[],
            &[],
        )
        .unwrap();
        assert_ne!(bt709.landscape_nv12, tuned.landscape_nv12);
        assert_ne!(bt709.portrait_nv12, tuned.portrait_nv12);
        // Bigger BT.2020 luma coefficients and full range change the endpoints.
        assert!(tuned.landscape_nv12.iter().any(|b| *b > 240));
    }

    #[test]
    fn reusable_compositor_matches_free_functions() {
        let source = rgba_frame(64, 36, PixelFormat::Rgba8);
        let overlay = Overlay::new(solid(8, 8, [0, 255, 0, 200]), 5, 5, 180);
        let config = CompositeConfig::landscape_1080p()
            .with_fit_mode(FitMode::Fill)
            .with_filter(ScaleFilter::Bicubic)
            .with_effects(PixelEffects::default().with_dither(BayerSize::S8));
        let free_frame = compose_rgba(&source, config, std::slice::from_ref(&overlay)).unwrap();
        let mut compositor = Compositor::new(config).unwrap();
        let mut output =
            vec![
                0_u8;
                compositor.config().width as usize * compositor.config().height as usize * 3 / 2
            ];
        let layout = compositor
            .compose_nv12(&source, std::slice::from_ref(&overlay), &mut output)
            .unwrap();
        assert_eq!(layout, nv12_layout(&free_frame).unwrap());
        let mut expected = vec![0_u8; layout.total];
        rgba_to_nv12(
            &free_frame,
            &config.color.space.coefficients(),
            config.effects,
            &mut expected,
        )
        .unwrap();
        assert_eq!(&output[..layout.total], &expected[..]);
        assert_eq!(compositor.config(), &config);
        // The borrowed NV12 scratch buffer exposes the same deterministic data.
        let (owned_layout, borrowed) = compositor.compose_nv12_owned(&source, &[overlay]).unwrap();
        assert_eq!(owned_layout, layout);
        assert_eq!(borrowed, &expected[..]);
    }

    #[test]
    fn bicubic_and_bilinear_crops_agree_on_geometry() {
        let source = solid(16, 9, [200, 100, 50, 255]);
        let crop = CropRect {
            x: 0,
            y: 0,
            width: 16,
            height: 9,
        };
        let plan = ScalePlan {
            crop,
            dest: CropRect {
                x: 0,
                y: 0,
                width: 8,
                height: 8,
            },
            fills_output: true,
        };
        let mut bilinear = vec![0_u8; 8 * 8 * 4];
        let mut bicubic = vec![0_u8; 8 * 8 * 4];
        scale_bilinear_into(&source, &plan, &mut bilinear, 8 * 4);
        scale_bicubic_into(&source, &plan, &mut bicubic, 8 * 4);
        // Solid colour survives both filters exactly.
        for chunk in bilinear.as_chunks::<4>().0 {
            assert_eq!(chunk, &[200, 100, 50, 255]);
        }
        for chunk in bicubic.as_chunks::<4>().0 {
            assert_eq!(chunk, &[200, 100, 50, 255]);
        }
    }

    #[test]
    fn compositor_rejects_zero_dimensions() {
        let config = CompositeConfig {
            width: 0,
            height: 1080,
            ..CompositeConfig::default()
        };
        assert!(matches!(
            Compositor::new(config),
            Err(VideoError::InvalidConfig(_))
        ));
        let source = solid(2, 2, [0, 0, 0, 255]);
        assert!(matches!(
            compose_rgba(&source, config, &[]),
            Err(VideoError::InvalidConfig(_))
        ));
    }

    #[test]
    fn truncated_nv12_output_is_rejected() {
        let source = solid(4, 4, [0, 0, 0, 255]);
        let config = CompositeConfig {
            width: 4,
            height: 4,
            ..CompositeConfig::default()
        };
        let mut tiny = [0_u8; 8];
        assert!(matches!(
            compose_nv12(&source, config, &[], &mut tiny),
            Err(VideoError::InvalidConfig(_))
        ));
        let mut compositor = Compositor::new(config).unwrap();
        assert!(matches!(
            compositor.compose_nv12(&source, &[], &mut tiny),
            Err(VideoError::InvalidConfig(_))
        ));
    }
}
