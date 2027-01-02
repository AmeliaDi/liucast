use liucast_core::{Point, Rect};
use liucast_graph::{FilterKind, GraphNode, NodeKind, PortKind, NODE_HEIGHT, NODE_WIDTH};
#[cfg(test)]
use liucast_ui_core::CANVAS_LANDSCAPE;
use liucast_ui_core::{
    bayer_label, codec_label, color_label, colorspace_label, format_label, lut_order_label,
    lut_space_label, range_label, scale_label, transfer_label, AudioChannel, ChromeState,
    InspectorControl, InspectorControlKind, NodeInspector, NodeParams, PaletteCategory,
    PreviewSlot, UiModuleKind,
};

use super::{HeadlessBackend, UiBackend, UiError, UiEvent, UiSnapshot};

#[cfg(target_os = "linux")]
pub(crate) mod wayland;
#[cfg(target_os = "windows")]
mod win32;
#[cfg(target_os = "linux")]
mod x11;

mod chrome;
pub(crate) mod components;
pub(crate) mod design;
mod font;
mod freetype;
pub(crate) mod icons;
mod interaction;
mod nodal;
pub(crate) mod preview;
pub(crate) mod scale;
mod theme;
pub(crate) mod tokens;

pub const NATIVE_WIDTH: usize = 960;
pub const NATIVE_HEIGHT: usize = 540;
/// Default size of the adaptive studio window (16:9, base of the wide layout).
pub const WIDE_WIDTH: usize = 1280;
pub const WIDE_HEIGHT: usize = 720;
/// Smallest and largest window accepted by the adaptive layout.
pub const MIN_WIDTH: usize = 960;
pub const MIN_HEIGHT: usize = 540;
pub const MAX_WIDTH: usize = 3840;
pub const MAX_HEIGHT: usize = 2160;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeBackendKind {
    X11,
    Wayland,
    Win32,
    Headless,
}

fn try_render_ui_sized(
    snapshot: &UiSnapshot,
    width: usize,
    height: usize,
) -> Result<RenderedUi, UiError> {
    if let Some(state) = snapshot.design_state {
        design::render_live(snapshot, state, width, height)
    } else {
        nodal::render(snapshot, width, height)
    }
}

enum NativeInner {
    #[cfg(target_os = "linux")]
    X11(Box<x11::X11Backend>),
    #[cfg(target_os = "linux")]
    Wayland(Box<wayland::WaylandBackend>),
    #[cfg(target_os = "windows")]
    Win32(Box<win32::Win32Backend>),
    Headless(HeadlessBackend),
}

pub struct NativeBackend {
    inner: NativeInner,
    fallback_reason: Option<String>,
}

impl NativeBackend {
    /// True when the window server reported an expose/configure event or the
    /// backend wants to repaint after an input interaction. Headless
    /// backends always report false.
    pub fn wants_redraw(&mut self) -> bool {
        match &mut self.inner {
            #[cfg(target_os = "linux")]
            NativeInner::X11(backend) => backend.take_redraw(),
            #[cfg(target_os = "linux")]
            NativeInner::Wayland(backend) => backend.take_redraw(),
            #[cfg(target_os = "windows")]
            NativeInner::Win32(backend) => backend.take_redraw(),
            NativeInner::Headless(_) => false,
        }
    }

    pub fn new() -> Result<Self, UiError> {
        #[cfg(target_os = "linux")]
        {
            if wayland::WaylandBackend::available() {
                match wayland::WaylandBackend::open() {
                    Ok(backend) => {
                        return Ok(Self {
                            inner: NativeInner::Wayland(Box::new(backend)),
                            fallback_reason: None,
                        });
                    }
                    Err(error) => {
                        liucast_log::warn!(
                            "ui::native",
                            "Wayland unavailable, falling back to X11: {error}"
                        );
                    }
                }
            }
            x11::X11Backend::open().map(|backend| Self {
                inner: NativeInner::X11(Box::new(backend)),
                fallback_reason: None,
            })
        }
        #[cfg(target_os = "windows")]
        {
            win32::Win32Backend::open().map(|backend| Self {
                inner: NativeInner::Win32(Box::new(backend)),
                fallback_reason: None,
            })
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            Err(UiError::Unsupported(
                "las ventanas nativas estan implementadas para Linux y Windows",
            ))
        }
    }

    pub fn headless() -> Self {
        Self {
            inner: NativeInner::Headless(HeadlessBackend::default()),
            fallback_reason: None,
        }
    }

    pub fn with_fallback() -> Self {
        match Self::new() {
            Ok(backend) => backend,
            Err(error) => Self {
                inner: NativeInner::Headless(HeadlessBackend::default()),
                fallback_reason: Some(error.to_string()),
            },
        }
    }

    pub const fn kind(&self) -> NativeBackendKind {
        match &self.inner {
            #[cfg(target_os = "linux")]
            NativeInner::X11(_) => NativeBackendKind::X11,
            #[cfg(target_os = "linux")]
            NativeInner::Wayland(_) => NativeBackendKind::Wayland,
            #[cfg(target_os = "windows")]
            NativeInner::Win32(_) => NativeBackendKind::Win32,
            NativeInner::Headless(_) => NativeBackendKind::Headless,
        }
    }

    pub fn fallback_reason(&self) -> Option<&str> {
        self.fallback_reason.as_deref()
    }
}

impl UiBackend for NativeBackend {
    fn poll_event(&mut self) -> Result<Option<UiEvent>, UiError> {
        match &mut self.inner {
            #[cfg(target_os = "linux")]
            NativeInner::X11(backend) => backend.poll_event(),
            #[cfg(target_os = "linux")]
            NativeInner::Wayland(backend) => backend.poll_event(),
            #[cfg(target_os = "windows")]
            NativeInner::Win32(backend) => backend.poll_event(),
            NativeInner::Headless(backend) => backend.poll_event(),
        }
    }

    fn present(&mut self, snapshot: &UiSnapshot) -> Result<(), UiError> {
        if self.kind() == NativeBackendKind::Headless {
            try_render_ui_sized(snapshot, WIDE_WIDTH, WIDE_HEIGHT)?;
        }
        match &mut self.inner {
            #[cfg(target_os = "linux")]
            NativeInner::X11(backend) => backend.present(snapshot),
            #[cfg(target_os = "linux")]
            NativeInner::Wayland(backend) => backend.present(snapshot),
            #[cfg(target_os = "windows")]
            NativeInner::Win32(backend) => backend.present(snapshot),
            NativeInner::Headless(backend) => backend.present(snapshot),
        }
    }
}

/// Semantic actions attached to screen rectangles of the last rendered
/// frame. Native backends hit-test pointer events against this map, so the
/// renderer and the input handling share one geometry definition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UiHit {
    StudioCut,
    StudioControl(liucast_ui_core::StudioControl),
    UndoGraph,
    RedoGraph,
    Viewport {
        zoom: u16,
        x: i32,
        y: i32,
    },
    PanelResize {
        left: u16,
        right: u16,
        monitors: u16,
        axis: u8,
    },
    Record,
    Emit,
    Canvas(u64),
    SaveLayout,
    ModuleConfig(UiModuleKind),
    ModuleToggle(UiModuleKind),
    Scene(u64),
    Design(u32),
    MuteMic,
    MuteSystem,
    MuteMaster,
    Solo(AudioChannel),
    GainDown(AudioChannel),
    GainUp(AudioChannel),
    ConfigClose,
    ConfigOutputFormat,
    ConfigOutputBitrate(i32),
    GraphGroup,
    GraphNode(u64),
    GraphPortOut {
        node: u64,
        port: u8,
    },
    GraphPortIn {
        node: u64,
        port: u8,
    },
    GraphSubgraph(u32),
    GraphSnap,
    GraphSearch,
    GraphPaletteCategory(PaletteCategory),
    GraphPaletteAdd(NodeKind),
    LibraryTab(u8),
    StudioPage(u8),
    SingleViewer,
    ExpandViewers,
    ThemeMenu,
    ThemeSelect(u8),
    ThemeSave,
    CodecMenu,
    CodecSelect(u8),
    /// Extended inspector row widget (`-`/`+`, toggle, cycle, focus, trigger).
    InspectorRow(InspectorControl, InspectorRowAction),
    /// Scenes tab CRUD controls.
    SceneAdd,
    SceneDup(u64),
    SceneRename(u64),
    /// Casual fuentes list row; selects the engine node without starting a graph drag.
    SelectListedNode(u64),
    /// Widget chrome on PREVIEW/PROGRAM: move, resize, hide.
    SourceMove(u64),
    SourceResize(u64),
    SourceHide(u64),
    ThemeToken(u8),
    ThemeSlider {
        token: u8,
        channel: u8,
    },
    ThemeApply,
    ThemeCancel,
}

/// Action owned by one extended inspector row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InspectorRowAction {
    Dec,
    Inc,
    Toggle,
    Cycle,
    Focus,
    Trigger,
    Reset,
}

impl UiHit {
    /// True for regions that belong to the `[CFG]` modal window, which blocks
    /// every underlying hit while it is open.
    pub(crate) fn is_config(self) -> bool {
        matches!(
            self,
            Self::ConfigClose | Self::ConfigOutputFormat | Self::ConfigOutputBitrate(_)
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct HotRegion {
    pub rect: Rect,
    pub hit: UiHit,
}

#[derive(Clone, Debug)]
pub(crate) struct HitMap {
    pub presentation_percent: u16,
    pub regions: Vec<HotRegion>,
    /// Screen origin and clamp bounds of the node-graph canvas; empty when
    /// the graph view is not active.
    pub graph_panel: Rect,
    pub graph_zoom_percent: u16,
    pub graph_pan_x: i32,
    pub graph_pan_y: i32,
    /// Multi-selection set of the node view (Ctrl/Shift+click and marquee).
    pub selected_nodes: Vec<u64>,
    /// Node whose contextual inspector is drawn in the right panel.
    pub inspector_node: Option<u64>,
    /// Window size in pixels the renderer used; interaction clamps pointer
    /// coordinates against it so the drag/resize mapping matches the layout.
    pub window: (i32, i32),
    pub nodal: bool,
    pub next_node_id: u64,
    pub inspector_steps: Vec<(InspectorControl, i32)>,
    pub inspector_codec: Option<u8>,
    pub search_at: (i32, i32),
    /// Fitted PREVIEW video rect in window pixels; empty when the casual studio is closed.
    pub preview_video: Rect,
    /// Fitted PROGRAM video rect in window pixels.
    pub program_video: Rect,
    /// Active canvas size used to map monitor pointers onto widget coordinates.
    pub canvas_size: (u32, u32),
}

impl Default for HitMap {
    fn default() -> Self {
        Self {
            presentation_percent: 100,
            regions: Vec::new(),
            graph_panel: Rect::default(),
            graph_zoom_percent: 100,
            graph_pan_x: 0,
            graph_pan_y: 0,
            selected_nodes: Vec::new(),
            inspector_node: None,
            window: (NATIVE_WIDTH as i32, NATIVE_HEIGHT as i32),
            nodal: false,
            next_node_id: 1,
            inspector_steps: Vec::new(),
            inspector_codec: None,
            search_at: (240, 280),
            preview_video: Rect::default(),
            program_video: Rect::default(),
            canvas_size: (1920, 1080),
        }
    }
}

fn graph_pointer(
    transform: liucast_blood::GraphPointerTransform,
    zoom: u16,
    position: [i32; 2],
    origin: [i32; 2],
) -> Option<[i32; 2]> {
    match liucast_blood::studio_graph_pointer(transform, zoom, position, origin) {
        Ok(point) => Some(point),
        Err(error) => {
            liucast_log::warn!("ui", "coordenadas del grafo no disponibles: {error}");
            None
        }
    }
}

impl HitMap {
    fn logical_point(&self, x: i32, y: i32) -> (i32, i32) {
        let scale = |value: i32| {
            (i64::from(value) * 100).div_euclid(i64::from(self.presentation_percent)) as i32
        };
        (scale(x), scale(y))
    }
    pub(crate) fn to_graph(&self, x: i32, y: i32) -> Option<[i32; 2]> {
        graph_pointer(
            liucast_blood::GraphPointerTransform::Point([self.graph_pan_x, self.graph_pan_y]),
            self.graph_zoom_percent,
            [x, y],
            [self.graph_panel.x as i32, self.graph_panel.y as i32],
        )
    }

    pub(crate) fn hit(&self, x: i32, y: i32) -> Option<UiHit> {
        let point = Point::new(f64::from(x), f64::from(y));
        self.regions
            .iter()
            .rev()
            .find(|region| region.rect.contains(point))
            .map(|region| region.hit)
    }
}

pub(crate) struct RenderedUi {
    pub pixels: Vec<u32>,
    pub hitmap: HitMap,
}

#[allow(clippy::too_many_arguments)]
fn rectangle(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
) {
    if w <= 0 || h <= 0 {
        return;
    }
    let x0 = x.clamp(0, width as i32) as usize;
    let y0 = y.clamp(0, height as i32) as usize;
    let x1 = x.saturating_add(w).clamp(0, width as i32) as usize;
    let y1 = y.saturating_add(h).clamp(0, height as i32) as usize;
    for row in y0..y1 {
        pixels[row * width + x0..row * width + x1].fill(color);
    }
}

#[cfg(test)]
fn render_ui(snapshot: &UiSnapshot) -> RenderedUi {
    chrome::reset();
    nodal::render(snapshot, NATIVE_WIDTH, NATIVE_HEIGHT).unwrap()
}

fn text_width(text: &str, scale: i32) -> i32 {
    font::text_width(text, font::PX_LABEL.saturating_mul(scale.max(1)), false)
}

fn blend_coverage(dst: u32, src: u32, coverage: u8) -> u32 {
    if coverage == 0 {
        return dst;
    }
    if coverage == 255 {
        return src;
    }
    let alpha = u32::from(coverage);
    let inverse = 255 - alpha;
    let mix = |shift: u32| {
        let dest = (dst >> shift) & 0xff;
        let source = (src >> shift) & 0xff;
        ((source * alpha + dest * inverse) / 255) & 0xff
    };
    (mix(16) << 16) | (mix(8) << 8) | mix(0)
}

#[allow(clippy::too_many_arguments)]
fn put_coverage(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    color: u32,
    coverage: u8,
) {
    if coverage == 0 || x < 0 || y < 0 {
        return;
    }
    let (x, y) = (x as usize, y as usize);
    if x >= width || y >= height {
        return;
    }
    let index = y * width + x;
    pixels[index] = blend_coverage(pixels[index], color, coverage);
}

/// Draws coverage text clipped at `max_x`; returns the end column.
#[allow(clippy::too_many_arguments)]
fn draw_text(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    scale: i32,
    color: u32,
    text: &str,
    max_x: i32,
) -> i32 {
    draw_text_clipped(
        pixels,
        width,
        height,
        x,
        y,
        scale,
        color,
        text,
        max_x,
        height as i32,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_text_clipped(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    scale: i32,
    color: u32,
    text: &str,
    max_x: i32,
    max_y: i32,
) -> i32 {
    draw_text_ex(
        pixels,
        width,
        height,
        x,
        y,
        font::PX_LABEL.saturating_mul(scale.max(1)),
        false,
        color,
        text,
        max_x,
        max_y,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_text_ex(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    px: i32,
    mono: bool,
    color: u32,
    text: &str,
    max_x: i32,
    max_y: i32,
) -> i32 {
    let mut cursor = x;
    for ch in text.chars() {
        let glyph = font::raster(ch, px, mono);
        if cursor + glyph.advance > max_x {
            break;
        }
        for row in 0..glyph.height {
            let py = y + row;
            if py >= max_y {
                break;
            }
            for column in 0..glyph.width {
                let coverage = glyph.coverage[(row * glyph.width + column) as usize];
                put_coverage(pixels, width, height, cursor + column, py, color, coverage);
            }
        }
        cursor += glyph.advance;
    }
    cursor
}

/// Rasterizes a validated panel to RGB pixels on the widget worker, not on a frame thread.
pub fn raster_widget_panel(
    panel: &liucast_widget::reactive::Panel<'_>,
) -> Result<(usize, Vec<u32>), liucast_blood::BloodError> {
    let width = panel.definition.width;
    let theme = panel.definition.theme;
    let rgb = |[r, g, b]: [u8; 3]| u32::from_be_bytes([0, r, g, b]);
    let glyphs = panel
        .lines
        .iter()
        .map(|line| line.chars().map(font::glyph).collect())
        .collect::<Vec<_>>();
    liucast_blood::widget_raster(
        width,
        [
            rgb(theme.background),
            rgb(theme.accent),
            rgb(theme.foreground),
        ],
        panel.progress_percent,
        &glyphs,
    )
}

fn centered_text(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    rect: (i32, i32, i32, i32),
    scale: i32,
    color: u32,
    text: &str,
) {
    let (x, y, w, h) = rect;
    let text_end = x + (w - text_width(text, scale)) / 2;
    let text_y = y + (h - font::line_height(font::PX_LABEL.saturating_mul(scale.max(1)))) / 2;
    draw_text(
        pixels,
        width,
        height,
        text_end,
        text_y,
        scale,
        color,
        text,
        x + w,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn fit_canvas(spec_width: u32, spec_height: u32, available: Rect) -> Rect {
    // Robustness: a container squeezed to (near) zero by window resize or an
    // oversized panel must yield an empty, non-negative rect instead of one
    // with negative size that every downstream blit would have to re-guard.
    if available.width <= 0.0 || available.height <= 0.0 {
        return Rect::new(available.x, available.y, 0.0, 0.0);
    }
    let spec_w = f64::from(spec_width.max(1));
    let spec_h = f64::from(spec_height.max(1));
    let scale = (available.width / spec_w)
        .min(available.height / spec_h)
        .max(0.0);
    let width = ((spec_w * scale) + 0.5).floor().clamp(0.0, available.width);
    let height = ((spec_h * scale) + 0.5)
        .floor()
        .clamp(0.0, available.height);
    Rect::new(
        available.x + ((available.width - width) / 2.0).floor(),
        available.y + ((available.height - height) / 2.0).floor(),
        width,
        height,
    )
}

fn telemetry_line(snapshot: &UiSnapshot) -> String {
    let local = snapshot.recording_metrics;
    let local_active = snapshot.recording && local.is_active();
    let cpu = snapshot
        .cpu_load_percent
        .map(|value| format!("{value:.0}%"))
        .unwrap_or_else(|| "--".into());
    let gpu = gpu_label(snapshot);
    let local_encoder = if local.encoder.is_empty() {
        None
    } else {
        Some(local.encoder)
    };
    let enc = snapshot
        .encoder_backend
        .as_deref()
        .or(local_encoder)
        .map(|name| name.to_uppercase())
        .unwrap_or_else(|| "--".into());
    let fps = if local_active && local.fps > 0.0 {
        format!("{:.0}", local.fps)
    } else if snapshot.recording && snapshot.target_fps > 0 {
        snapshot.target_fps.to_string()
    } else {
        "--".into()
    };
    let drops = if snapshot.streaming {
        snapshot.packets_dropped
    } else if local_active {
        local.packets_dropped
    } else {
        snapshot.packets_dropped
    };
    let bitrate_bps = if snapshot.streaming {
        snapshot.bitrate_bps
    } else if local_active {
        local.bitrate_bps
    } else {
        snapshot.bitrate_bps
    };
    format!(
        "CPU {} | GPU {} | ENC {} | FPS {} | DROPS {} | BITRATE {} KBPS | SALIDAS {} ACTIVAS",
        cpu,
        gpu,
        enc,
        fps,
        drops,
        bitrate_bps / 1000,
        snapshot.active_outputs
    )
}

/// Extracts the GPU id from the hardware status line (e.g. `HW: GPU 1002:73ff`)
/// without claiming a GPU when no probe ran.
fn gpu_label(snapshot: &UiSnapshot) -> String {
    let Some(position) = snapshot.hardware_status.find("GPU ") else {
        return "--".into();
    };
    let token = snapshot.hardware_status[position + 4..]
        .split(" |")
        .next()
        .unwrap_or("")
        .trim();
    if token.is_empty() || token == "sin detectar" {
        "--".into()
    } else {
        token.to_string()
    }
}

/// Value text shown by an extended inspector row: Spanish label, unit or
/// enum name already formatted for the inspector value column.
fn inspector_row_value(params: &NodeParams, control: InspectorControl) -> String {
    use InspectorControl as C;
    let onoff = |value: bool| -> String { if value { "SI" } else { "NO" }.into() };
    match control {
        C::Crop => format!("{}%", params.crop_percent),
        C::Scale => format!("{}.{}x", params.scale_tenths / 10, params.scale_tenths % 10),
        C::Gain => format!("{}dB", params.gain_db),
        C::Mute => onoff(params.mute),
        C::Mock => onoff(params.mock),
        C::Text => params.text.clone(),
        C::Ingest => params.ingest.clone(),
        C::VideoSource => params.source.clone(),
        C::Width => params.width.to_string(),
        C::Height => params.height.to_string(),
        C::Fps => params.fps.to_string(),
        C::Format => format_label(params.format).into(),
        C::CropLeft => format!("{}%", params.crop_left),
        C::CropRight => format!("{}%", params.crop_right),
        C::CropTop => format!("{}%", params.crop_top),
        C::CropBottom => format!("{}%", params.crop_bottom),
        C::ScaleMode => scale_label(params.scale_mode).into(),
        C::Rotation => format!("{} deg", params.rotation),
        C::Device => params.device.clone(),
        C::NoiseGate => onoff(params.noise_gate),
        C::GateThreshold => format!("{}dB", params.gate_threshold_db),
        C::SoftLimiter => onoff(params.soft_limiter),
        C::Ducking => onoff(params.ducking),
        C::DuckAmount => format!("{}dB", params.duck_db),
        C::Colorspace => colorspace_label(params.colorspace).into(),
        C::Range => range_label(params.range).into(),
        C::Bayer => bayer_label(params.bayer).into(),
        C::Noise => onoff(params.noise),
        C::NoiseIntensity => format!("{}%", params.noise_intensity),
        C::Transfer => transfer_label(params.transfer).into(),
        C::LutFile => params.lut_file.clone(),
        C::LutIntensity => format!("{}%", params.lut_intensity),
        C::LutSpaceIn => lut_space_label(params.lut_space_in).into(),
        C::LutSpaceOut => lut_space_label(params.lut_space_out).into(),
        C::LutOrder => lut_order_label(params.lut_order).into(),
        C::LutTetra => onoff(params.lut_tetrahedral),
        C::LutCompare => onoff(params.lut_compare),
        C::KeyColor => params.key_color.clone(),
        C::KeySimilarity => format!("{}%", params.key_similarity),
        C::KeySmoothness => format!("{}%", params.key_smoothness),
        C::KeySpill => format!("{}%", params.key_spill),
        C::KeyLumaPreserve => format!("{}%", params.key_luma_preserve),
        C::KeyClipBlack => format!("{}", params.key_clip_black),
        C::KeyClipWhite => format!("{}", params.key_clip_white),
        C::KeyMaskView => onoff(params.key_mask_view),
        C::LumaKey => onoff(params.luma_key),
        C::LumaThreshold => format!("{}%", params.luma_threshold),
        C::PosX => format!("{}%", params.pos_x),
        C::PosY => format!("{}%", params.pos_y),
        C::SizeW => format!("{}%", params.size_w),
        C::SizeH => format!("{}%", params.size_h),
        C::Opacity => format!("{}%", params.opacity),
        C::Color => color_label(params.color).into(),
        C::Border => onoff(params.border),
        C::SafeSnap => onoff(params.safe_snap),
        C::MockTrigger => format!("x{}", params.mock_trigger),
        C::Codec => codec_label(params.codec).into(),
        C::Bitrate => format!("{}k", params.bitrate_kbps),
        C::OutputFps => format!("{}", params.out_fps),
        C::Idr => format!("{}f", params.idr_interval),
        C::Preflight => if params.preflight { "OK" } else { "PEND" }.into(),
        C::Bypass => String::new(),
    }
}

/// Live preview monitor fed by the last frame published by the pipeline (or a
/// clearly labelled mock pattern / "SIN SENAL" placeholder).
fn draw_preview_monitor(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    rect: Rect,
    slot: &PreviewSlot,
    mock_enabled: bool,
) {
    let rx = rect.x.round() as i32;
    let ry = rect.y.round() as i32;
    let rw = rect.width.round() as i32;
    let rh = rect.height.round() as i32;
    if rw <= 0 || rh <= 0 {
        return;
    }
    // TODO(opt-hw): zero-copy DMA-BUF / VA-API surface import into the
    // monitor, dirty-rect uploads and SIMD nearest/bilinear downscale instead
    // of a scalar per-pixel blit.
    if slot.is_real() && slot.width > 0 && slot.height > 0 {
        preview::blit_preview_physical(
            pixels,
            width,
            height,
            preview::DestRect {
                x: rx,
                y: ry,
                w: rw,
                h: rh,
            },
            slot.width,
            slot.height,
            slot.pixels.as_slice(),
            preview::PreviewFit::Fit,
            0x0011_1111,
        );
        return;
    }
    if mock_enabled {
        let chrome = ChromeState {
            dither_enabled: true,
            noise_enabled: false,
            noise_seed: 1,
        };
        let mut cell_y = 0u32;
        let mut y = ry + 1;
        while y < ry + rh - 1 {
            let mut cell_x = 0u32;
            let mut x = rx + 1;
            while x < rx + rw - 1 {
                if chrome.dither_at(cell_x, cell_y) && ((x + y) / 4) % 2 == 0 {
                    rectangle(pixels, width, height, x, y, 4, 4, theme::active().panel);
                }
                x += 8;
                cell_x += 1;
            }
            y += 4;
            cell_y += 1;
        }
        return;
    }
    centered_text(
        pixels,
        width,
        height,
        (rx, ry - 6, rw, rh),
        1,
        theme::active().text,
        "SIN SENAL",
    );
    centered_text(
        pixels,
        width,
        height,
        (rx, ry + 6, rw, rh),
        1,
        theme::active().muted,
        "ESPERANDO CAPTURA",
    );
}
