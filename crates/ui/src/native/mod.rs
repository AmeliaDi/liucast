use liucast_core::{Point, Rect};
use liucast_graph::{
    CaptureNodeKind, FilterKind, GraphNode, NodeAvailability, NodeKind, NodeThumbnail,
    OutputNodeKind, PortKind, WidgetNodeKind, NODE_HEIGHT, NODE_WIDTH,
};
use liucast_ui_core::{
    bayer_label, codec_label, color_label, colorspace_label, format_label, lut_order_label,
    lut_space_label, range_label, scale_label, transfer_label, AudioChannel, ChromeState,
    ConfigState, ConfigTarget, InspectorControl, InspectorControlKind, LeftTab, NodeInspector,
    NodeParams, PaletteCategory, PreviewSlot, PreviewSource, RecentTopic, UiModuleKind,
    UiModuleState, ViewMode, CANVAS_LANDSCAPE, CANVAS_PORTRAIT,
};
use liucast_widget::{CanvasSpec, Widget, WidgetKind};

use super::{HeadlessBackend, UiBackend, UiError, UiEvent, UiSnapshot};

#[cfg(target_os = "windows")]
mod win32;
#[cfg(target_os = "linux")]
mod x11;

pub(crate) mod design;
mod font;
mod interaction;
mod studio;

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
        Ok(render_ui_sized(snapshot, width, height))
    }
}

enum NativeInner {
    #[cfg(target_os = "linux")]
    X11(Box<x11::X11Backend>),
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
            #[cfg(target_os = "windows")]
            NativeInner::Win32(backend) => backend.take_redraw(),
            NativeInner::Headless(_) => false,
        }
    }

    pub fn new() -> Result<Self, UiError> {
        #[cfg(target_os = "linux")]
        {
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
            #[cfg(target_os = "windows")]
            NativeInner::Win32(backend) => backend.poll_event(),
            NativeInner::Headless(backend) => backend.poll_event(),
        }
    }

    fn present(&mut self, snapshot: &UiSnapshot) -> Result<(), UiError> {
        if snapshot.design_state.is_some() && self.kind() == NativeBackendKind::Headless {
            try_render_ui_sized(snapshot, WIDE_WIDTH, WIDE_HEIGHT)?;
        }
        match &mut self.inner {
            #[cfg(target_os = "linux")]
            NativeInner::X11(backend) => backend.present(snapshot),
            #[cfg(target_os = "windows")]
            NativeInner::Win32(backend) => backend.present(snapshot),
            NativeInner::Headless(backend) => backend.present(snapshot),
        }
    }
}

const DESKTOP: u32 = 0x0008_0f20;
const FACE: u32 = 0x0010_1e32;
const SOFT: u32 = 0x0020_364a;
const LIGHT: u32 = 0x00e3_f2ff;
const SHADOW: u32 = 0x008b_a6bc;
const DARK: u32 = 0x00e3_f2ff;
const NAVY: u32 = 0x0047_d7ea;
const RED: u32 = 0x00ef_79d8;
const GREEN: u32 = 0x0075_e2ae;
const CYAN: u32 = 0x0047_d7ea;
const YELLOW: u32 = 0x00ff_c66d;
const CANVAS_BG: u32 = 0x0018_2028;
const MOCK_TEXT: u32 = 0x00e6_f0c8;

// Fixed 1985-1998 layout, in window pixels (960x540).
const TITLE_BAR: (i32, i32, i32, i32) = (12, 12, 936, 26);
const MENU_BAR: (i32, i32, i32, i32) = (12, 44, 936, 40);
const LEFT_PANEL: (i32, i32, i32, i32) = (16, 92, 148, 336);
const CENTER_PANEL: (i32, i32, i32, i32) = (172, 92, 616, 336);
const RIGHT_PANEL: (i32, i32, i32, i32) = (796, 92, 148, 336);
const BOTTOM_PANEL: (i32, i32, i32, i32) = (16, 436, 928, 72);

const RECORD_BUTTON: (i32, i32, i32, i32) = (20, 51, 104, 26);
const LANDSCAPE_BUTTON: (i32, i32, i32, i32) = (128, 51, 60, 26);
const PORTRAIT_BUTTON: (i32, i32, i32, i32) = (192, 51, 60, 26);
const DITHER_BUTTON: (i32, i32, i32, i32) = (262, 51, 112, 26);
const NOISE_BUTTON: (i32, i32, i32, i32) = (378, 51, 112, 26);
const MOCK_BUTTON: (i32, i32, i32, i32) = (494, 51, 96, 26);
const EMIT_BUTTON: (i32, i32, i32, i32) = (600, 51, 112, 26);
const MODE_RAPIDO_BUTTON: (i32, i32, i32, i32) = (716, 51, 58, 26);
const MODE_NODOS_BUTTON: (i32, i32, i32, i32) = (776, 51, 56, 26);
const SAVE_BUTTON: (i32, i32, i32, i32) = (836, 51, 104, 26);

/// Graph-local origin of the node view inside `CENTER_PANEL`.
const GRAPH_ORIGIN: (i32, i32) = (CENTER_PANEL.0 + 8, CENTER_PANEL.1 + 34);
const GRAPH_PANEL_W: i32 = CENTER_PANEL.2 - 16;
const GRAPH_PANEL_H: i32 = CENTER_PANEL.3 - 42;
const GRAPH_PRESET_BUTTON: (i32, i32, i32, i32) = (CENTER_PANEL.0 + 8, CENTER_PANEL.1 + 6, 112, 14);
/// Compact category filters of the node palette in the graph header row.
const GRAPH_CAT_BUTTONS: [(PaletteCategory, (i32, i32, i32, i32)); 4] = [
    (PaletteCategory::Entrada, (296, 98, 50, 14)),
    (PaletteCategory::Filtro, (348, 98, 50, 14)),
    (PaletteCategory::Widget, (400, 98, 50, 14)),
    (PaletteCategory::Salida, (452, 98, 50, 14)),
];
const GRAPH_SEARCH_RECT: (i32, i32, i32, i32) = (506, 98, 272, 14);
const GRAPH_SNAP_BUTTON: (i32, i32, i32, i32) = (
    GRAPH_ORIGIN.0 + GRAPH_PANEL_W - 52,
    GRAPH_ORIGIN.1 + 3,
    48,
    12,
);

// High-contrast typed-port palette on the dark graph canvas.
const PORT_VIDEO_COLOR: u32 = 0x0038_78d8;
const PORT_AUDIO_COLOR: u32 = 0x0028_b048;
const PORT_WIDGET_COLOR: u32 = 0x00e8_c030;
const PORT_CONTROL_COLOR: u32 = 0x00d8_3838;

// Bottom bar split: mixer on the left, telemetry on the right.
// Each of the three rows (MIC / SISTEMA / MASTER) holds the bitmap level
// bars, a [MUTE] and [SOLO] toggle and a -/+ gain fader with its value in dB.
const MIXER_LABEL_X: i32 = 32;
const MIXER_BARS_X: i32 = 76;
const MIXER_BARS_SEGMENTS: i32 = 8;
const MIXER_BARS_STEP: i32 = 4;
const MIXER_BARS_W: i32 = 3;
const MIXER_MUTE_X: i32 = 110;
const MIXER_MUTE_W: i32 = 28;
const MIXER_SOLO_X: i32 = 140;
const MIXER_SOLO_W: i32 = 28;
const MIXER_GAIN_DEC_X: i32 = 170;
const MIXER_GAIN_DEC_W: i32 = 10;
const MIXER_GAIN_VAL_X: i32 = 181;
const MIXER_GAIN_VAL_W: i32 = 32;
const MIXER_GAIN_INC_X: i32 = 214;
const MIXER_GAIN_INC_W: i32 = 10;
const MIXER_ROW_STEP: i32 = 17;
const MIXER_BUTTON_H: i32 = 13;
const TELEMETRY_X: i32 = 232;
const TELEMETRY_RIGHT: i32 = 936;

const PALETTE_X: i32 = 24;
const PALETTE_Y: i32 = 120;
const PALETTE_W: i32 = 132;
const PALETTE_H: i32 = 34;
const PALETTE_STEP: i32 = 44;

const MODULE_X: i32 = 804;
const MODULE_Y: i32 = 116;
const MODULE_W: i32 = 132;
const MODULE_H: i32 = 60;
const MODULE_STEP: i32 = 62;

const MODAL_RECT: (i32, i32, i32, i32) = (240, 100, 480, 340);

const PALETTE: [WidgetKind; 7] = [
    WidgetKind::Chat,
    WidgetKind::Alert,
    WidgetKind::Donation,
    WidgetKind::Metrics,
    WidgetKind::Text,
    WidgetKind::Image,
    WidgetKind::Camera,
];

/// Compact metrics of the AGREGAR palette in the 960x540 layout: the seven
/// widget buttons plus a `NODOS:` grid of typed graph nodes below.
const PALETTE_H_COMPACT: i32 = 26;
const PALETTE_STEP_COMPACT: i32 = 30;

/// Short labels of the `NODOS:` grid (capture, filter and output kinds).
const NODE_PALETTE: [(NodeKind, &str); 18] = [
    (NodeKind::Capture(CaptureNodeKind::WaylandPortal), "WAYLAND"),
    (NodeKind::Capture(CaptureNodeKind::PipeWire), "PIPEWIRE"),
    (NodeKind::Capture(CaptureNodeKind::DrmKms), "DRM"),
    (
        NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
        "SINTET.",
    ),
    (NodeKind::Capture(CaptureNodeKind::AlsaAudio), "ALSA"),
    (NodeKind::Filter(FilterKind::ColorDitherNoise), "COLOR"),
    (NodeKind::Filter(FilterKind::AudioMix), "MEZCLA"),
    (NodeKind::Filter(FilterKind::Lut), "LUT"),
    (NodeKind::Filter(FilterKind::ChromaKey), "KEY"),
    (NodeKind::Output(OutputNodeKind::Mkv), "MKV"),
    (NodeKind::Output(OutputNodeKind::Fmp4), "FMP4"),
    (NodeKind::Output(OutputNodeKind::Twitch), "TWITCH"),
    (NodeKind::Output(OutputNodeKind::YouTube), "YOUTUBE"),
    (NodeKind::Output(OutputNodeKind::TikTok), "TIKTOK"),
    (NodeKind::Output(OutputNodeKind::Rtmp), "RTMP"),
    (NodeKind::Output(OutputNodeKind::Rtmps), "RTMPS"),
    (NodeKind::Output(OutputNodeKind::Srt), "SRT"),
    (NodeKind::Output(OutputNodeKind::Whip), "WHIP"),
];

/// Semantic actions attached to screen rectangles of the last rendered
/// frame. Native backends hit-test pointer events against this map, so the
/// renderer and the input handling share one geometry definition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UiHit {
    StudioCut,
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
    ToggleDither,
    ToggleNoise,
    ToggleMock,
    SaveLayout,
    AddWidget(WidgetKind),
    SelectModule(UiModuleKind),
    ModuleConfig(UiModuleKind),
    ModuleToggle(UiModuleKind),
    Scene(u64),
    SourceNode(u64),
    Setup(bool),
    Design(u32),
    SidebarPage {
        scenes: u16,
        sources: u16,
    },
    LayerUp(u64),
    LayerDown(u64),
    LayerVisible(u64),
    LayerLock(u64),
    Widget {
        id: u64,
    },
    Grip {
        id: u64,
    },
    MuteMic,
    MuteSystem,
    MuteMaster,
    Solo(AudioChannel),
    GainDown(AudioChannel),
    GainUp(AudioChannel),
    ConfigClose,
    ConfigFocusText,
    ConfigWidgetSize(i32),
    ConfigWidgetOpacity(i32),
    ConfigSafeSnap,
    ConfigOutputFormat,
    ConfigOutputBitrate(i32),
    ViewMode(ViewMode),
    GraphPreset,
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
    NodeBypass(u64),
    NodeMute(u64),
    NodeSolo(u64),
    GraphSnap,
    GraphSearch,
    GraphPaletteCategory(PaletteCategory),
    GraphPaletteAdd(NodeKind),
    InspectorDec(InspectorControl),
    InspectorInc(InspectorControl),
    InspectorToggle(InspectorControl),
    InspectorFocus(InspectorControl),
    /// Extended inspector row widget (`-`/`+`, toggle, cycle, focus, trigger).
    InspectorRow(InspectorControl, InspectorRowAction),
    /// Palette entry from the `NODOS:` grid in the AGREGAR tab.
    AddNode(NodeKind),
    /// Scenes tab CRUD controls.
    SceneAdd,
    SceneDup(u64),
    SceneRename(u64),
    /// Layers tab link-to-node button.
    LayerLink(u64),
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
}

impl UiHit {
    /// True for regions that belong to the `[CFG]` modal window, which blocks
    /// every underlying hit while it is open.
    pub(crate) fn is_config(self) -> bool {
        matches!(
            self,
            Self::ConfigClose
                | Self::ConfigFocusText
                | Self::ConfigWidgetSize(_)
                | Self::ConfigWidgetOpacity(_)
                | Self::ConfigSafeSnap
                | Self::ConfigOutputFormat
                | Self::ConfigOutputBitrate(_)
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
    pub regions: Vec<HotRegion>,
    pub canvas_screen: Rect,
    pub canvas_width: f64,
    pub canvas_height: f64,
    /// Screen origin and clamp bounds of the node-graph canvas; empty when
    /// the graph view is not active.
    pub graph_panel: Rect,
    pub graph_zoom_percent: u16,
    pub graph_pan_x: i32,
    pub graph_pan_y: i32,
    /// Multi-selection set of the node view (Ctrl/Shift+click and marquee).
    pub selected_nodes: Vec<u64>,
    /// Graph-local `(id, x, y)` of every rendered node, used to drag a
    /// multi-selection by a shared delta.
    pub graph_nodes: Vec<(u64, i32, i32)>,
    /// Node whose contextual inspector is drawn in the right panel.
    pub inspector_node: Option<u64>,
    /// Primary selected node (used to bind a layer to the inspected node).
    pub selected_node: Option<u64>,
    /// Window size in pixels the renderer used; interaction clamps pointer
    /// coordinates against it so the drag/resize mapping matches the layout.
    pub window: (i32, i32),
}

impl Default for HitMap {
    fn default() -> Self {
        Self {
            regions: Vec::new(),
            canvas_screen: Rect::default(),
            canvas_width: 0.0,
            canvas_height: 0.0,
            graph_panel: Rect::default(),
            graph_zoom_percent: 100,
            graph_pan_x: 0,
            graph_pan_y: 0,
            selected_nodes: Vec::new(),
            graph_nodes: Vec::new(),
            inspector_node: None,
            selected_node: None,
            window: (NATIVE_WIDTH as i32, NATIVE_HEIGHT as i32),
        }
    }
}

impl HitMap {
    pub(crate) fn to_graph(&self, x: i32, y: i32) -> (i32, i32) {
        let scale = f64::from(self.graph_zoom_percent.clamp(25, 200)) / 100.0;
        (
            ((f64::from(x) - self.graph_panel.x) / scale + f64::from(self.graph_pan_x)).round()
                as i32,
            ((f64::from(y) - self.graph_panel.y) / scale + f64::from(self.graph_pan_y)).round()
                as i32,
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

    /// Converts window pixels into canvas pixels, clamped to the canvas so a
    /// drag that leaves the window still snaps at the borders.
    pub(crate) fn to_canvas(&self, x: i32, y: i32) -> Option<(f64, f64)> {
        if self.canvas_screen.width <= 0.0 || self.canvas_screen.height <= 0.0 {
            return None;
        }
        let cx =
            (f64::from(x) - self.canvas_screen.x) / self.canvas_screen.width * self.canvas_width;
        let cy =
            (f64::from(y) - self.canvas_screen.y) / self.canvas_screen.height * self.canvas_height;
        Some((
            cx.clamp(0.0, self.canvas_width),
            cy.clamp(0.0, self.canvas_height),
        ))
    }
}

pub(crate) struct RenderedUi {
    pub pixels: Vec<u32>,
    pub hitmap: HitMap,
}

fn fill(pixels: &mut [u32], color: u32) {
    pixels.fill(color);
}

// TODO(opt-hw): the software renderer fills bevels, glyphs, dither and noise
// pixel by pixel on the CPU. Move the canvas to scanned-line SIMD passes
// (x86 SSE2/AVX2, ARM NEON) or a GPU shader through the display backend so
// full-window repaints stay free for the capture thread.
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

#[allow(clippy::too_many_arguments)]
fn bevel(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
) {
    rectangle(pixels, width, height, x, y, w, h, color);
    rectangle(pixels, width, height, x, y, w, 1, LIGHT);
    rectangle(pixels, width, height, x, y, 1, h, LIGHT);
    rectangle(pixels, width, height, x, y + h - 1, w, 1, DARK);
    rectangle(pixels, width, height, x + w - 1, y, 1, h, DARK);
    if w > 2 && h > 2 {
        rectangle(pixels, width, height, x + 1, y + h - 2, w - 2, 1, SHADOW);
        rectangle(pixels, width, height, x + w - 2, y + 1, 1, h - 2, SHADOW);
    }
}

#[allow(clippy::too_many_arguments)]
fn outline(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
) {
    rectangle(pixels, width, height, x, y, w, 1, color);
    rectangle(pixels, width, height, x, y + h - 1, w, 1, color);
    rectangle(pixels, width, height, x, y, 1, h, color);
    rectangle(pixels, width, height, x + w - 1, y, 1, h, color);
}

fn text_width(text: &str, scale: i32) -> i32 {
    let chars = text.chars().count() as i32;
    if chars == 0 {
        0
    } else {
        chars * font::ADVANCE * scale - scale
    }
}

/// Draws bitmap text clipped at `max_x`; returns the end column.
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
    let mut cursor = x;
    for ch in text.chars() {
        if cursor + font::GLYPH_WIDTH * scale > max_x {
            break;
        }
        let rows = font::glyph(ch);
        for (row_index, bits) in rows.iter().enumerate() {
            for column in 0..font::GLYPH_WIDTH {
                if bits & (1 << (4 - column)) != 0 {
                    rectangle(
                        pixels,
                        width,
                        height,
                        cursor + column * scale,
                        y + row_index as i32 * scale,
                        scale,
                        scale,
                        color,
                    );
                }
            }
        }
        cursor += font::ADVANCE * scale;
    }
    cursor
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
    let text_y = y + (h - font::GLYPH_HEIGHT * scale) / 2;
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
fn button(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    rect: (i32, i32, i32, i32),
    label: &str,
    active: bool,
    color: u32,
    text_color: u32,
    regions: &mut Vec<HotRegion>,
    hit: UiHit,
) {
    let (x, y, w, h) = rect;
    bevel(pixels, width, height, x, y, w, h, color);
    if active {
        outline(pixels, width, height, x - 1, y - 1, w + 2, h + 2, NAVY);
    }
    centered_text(pixels, width, height, rect, 2, text_color, label);
    regions.push(HotRegion {
        rect: Rect::new(f64::from(x), f64::from(y), f64::from(w), f64::from(h)),
        hit,
    });
}

/// Compact 1x-scale bitmap button used inside dense panels and the config
/// modal. Pushes its hit region after drawing so overlapping regions resolve
/// in paint order.
#[allow(clippy::too_many_arguments)]
fn small_button(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    rect: (i32, i32, i32, i32),
    label: &str,
    active: bool,
    color: u32,
    text_color: u32,
    regions: &mut Vec<HotRegion>,
    hit: UiHit,
) {
    let (x, y, w, h) = rect;
    bevel(pixels, width, height, x, y, w, h, color);
    if active {
        outline(pixels, width, height, x - 1, y - 1, w + 2, h + 2, NAVY);
    }
    centered_text(pixels, width, height, rect, 1, text_color, label);
    regions.push(HotRegion {
        rect: Rect::new(f64::from(x), f64::from(y), f64::from(w), f64::from(h)),
        hit,
    });
}

fn fit_canvas(spec_width: u32, spec_height: u32, available: Rect) -> Rect {
    let spec_w = f64::from(spec_width.max(1));
    let spec_h = f64::from(spec_height.max(1));
    let scale = (available.width / spec_w).min(available.height / spec_h);
    let width = ((spec_w * scale) + 0.5).floor().min(available.width);
    let height = ((spec_h * scale) + 0.5).floor().min(available.height);
    Rect::new(
        available.x + ((available.width - width) / 2.0).floor(),
        available.y + ((available.height - height) / 2.0).floor(),
        width,
        height,
    )
}

fn widget_label(kind: WidgetKind) -> &'static str {
    match kind {
        WidgetKind::Chat => "CHAT",
        WidgetKind::Alert => "ALERTA",
        WidgetKind::Donation => "DONAC",
        WidgetKind::Metrics => "METRIC",
        WidgetKind::Text => "TEXTO",
        WidgetKind::Image => "IMAGEN",
        WidgetKind::Camera => "CAMARA",
    }
}

fn module_label(kind: UiModuleKind) -> &'static str {
    match kind {
        UiModuleKind::Twitch => "TWITCH",
        UiModuleKind::YouTube => "YOUTUBE",
        UiModuleKind::TikTok => "TIKTOK",
        UiModuleKind::Rtmp => "RTMP",
        UiModuleKind::Srt => "SRT",
    }
}

fn module_state_label(state: UiModuleState) -> (&'static str, u32) {
    match state {
        UiModuleState::Live => (state.label_es(), GREEN),
        UiModuleState::Contract => (state.label_es(), NAVY),
        UiModuleState::Unavailable => (state.label_es(), RED),
    }
}

fn scene_label(name: &str) -> String {
    if name.eq_ignore_ascii_case("main") {
        "PRINCIPAL".into()
    } else {
        name.to_uppercase()
    }
}

/// Wraps `text` into at most two lines of `max_chars`, adding a trailing dot
/// when it had to be truncated.
fn wrap_two_lines(text: &str, max_chars: usize) -> (String, String) {
    if text.chars().count() <= max_chars {
        return (text.to_string(), String::new());
    }
    let chars: Vec<char> = text.chars().collect();
    let mut first: String = chars[..max_chars].iter().collect();
    first.pop();
    first.push('.');
    let rest: String = chars[max_chars..].iter().collect();
    let second = if rest.chars().count() <= max_chars {
        rest
    } else {
        let mut line: String = rest.chars().take(max_chars).collect();
        line.pop();
        line.push('.');
        line
    };
    (first, second)
}

/// Single clipped line of `max_chars` for compact cards.
fn clip_line(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut line: String = text.chars().take(max_chars).collect();
    line.pop();
    line.push('.');
    line
}

/// Wraps `text` in at most `max_lines` lines of `max_chars`, breaking only at
/// word boundaries. When the text does not fit, the last line ends with a dot
/// instead of cutting a word in half.
fn wrap_words(text: &str, max_chars: usize, max_lines: usize) -> Vec<String> {
    if max_lines == 0 || max_chars == 0 {
        return Vec::new();
    }
    if text.chars().count() <= max_chars {
        return vec![text.to_string()];
    }
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut truncated = false;
    for word in text.split_whitespace() {
        let needed = if current.is_empty() {
            word.chars().count()
        } else {
            current.chars().count() + 1 + word.chars().count()
        };
        if needed <= max_chars {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
        } else if lines.len() + 1 >= max_lines && !current.is_empty() {
            // There is no further line available before this word.
            truncated = true;
            break;
        } else {
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            if word.chars().count() > max_chars {
                lines.push(clip_line(word, max_chars));
                truncated = true;
                break;
            }
            current.push_str(word);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if truncated {
        if let Some(last) = lines.last_mut() {
            if last.chars().count() < max_chars {
                last.push('.');
            } else {
                last.pop();
                last.push('.');
            }
        }
    }
    lines
}

/// Spanish type label of a node kind for the palette rows.
fn node_type_label_es(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Capture(_) => "CAPTURA",
        NodeKind::Filter(_) => "FILTRO",
        NodeKind::Widget(_) => "WIDGET",
        NodeKind::Output(_) => "SALIDA",
    }
}

fn widget_opacity(widget: &Widget) -> i32 {
    widget
        .config
        .settings
        .get("opacity")
        .and_then(|value| value.parse().ok())
        .unwrap_or(80)
        .clamp(10, 100)
}

fn widget_title(widget: &Widget) -> &str {
    if widget.config.title.is_empty() {
        widget_label(widget.kind)
    } else {
        &widget.config.title
    }
}

/// Window-size-derived geometry of the retro studio.
///
/// `layout_for(960, 540)` reproduces the historical pixel-exact compact
/// layout; any larger size expands the left/right panels and the center
/// canvas (and enables the dual 16:9 + 9:16 monitor in the Rapido view).
struct Layout {
    width: i32,
    height: i32,
    wide: bool,
    frame: (i32, i32, i32, i32),
    title_bar: (i32, i32, i32, i32),
    menu_bar: (i32, i32, i32, i32),
    left_panel: (i32, i32, i32, i32),
    center_panel: (i32, i32, i32, i32),
    right_panel: (i32, i32, i32, i32),
    bottom_panel: (i32, i32, i32, i32),
    dither_button: (i32, i32, i32, i32),
    noise_button: (i32, i32, i32, i32),
    mock_button: (i32, i32, i32, i32),
    emit_button: (i32, i32, i32, i32),
    mode_rapido_button: (i32, i32, i32, i32),
    mode_nodos_button: (i32, i32, i32, i32),
    save_button: (i32, i32, i32, i32),
    graph_origin: (i32, i32),
    graph_panel_w: i32,
    graph_panel_h: i32,
    graph_preset: (i32, i32, i32, i32),
    graph_cats: [(PaletteCategory, (i32, i32, i32, i32)); 4],
    graph_search: (i32, i32, i32, i32),
    graph_snap: (i32, i32, i32, i32),
    palette: (i32, i32, i32, i32),
    palette_step: i32,
    layers_top: i32,
    layers_row_h: i32,
    scenes_top: i32,
    scenes_step: i32,
    module: (i32, i32, i32, i32),
    module_step: i32,
    mixer_label_x: i32,
    mixer_bars_x: i32,
    mixer_mute_x: i32,
    mixer_mute_w: i32,
    mixer_solo_x: i32,
    mixer_solo_w: i32,
    mixer_gain_dec_x: i32,
    mixer_gain_dec_w: i32,
    mixer_gain_val_x: i32,
    mixer_gain_val_w: i32,
    mixer_gain_inc_x: i32,
    mixer_gain_inc_w: i32,
    mixer_separator_x: i32,
    telemetry_x: i32,
    telemetry_right: i32,
    mixed_rows_y: i32,
    mixer_row_step: i32,
    modal: (i32, i32, i32, i32),
    chrome_hint_y: i32,
}

impl Layout {
    fn right(&self) -> i32 {
        self.frame.0 + self.frame.2
    }
}

fn layout_for(width: usize, height: usize) -> Layout {
    let width = width.clamp(MIN_WIDTH, MAX_WIDTH) as i32;
    let height = height.clamp(MIN_HEIGHT, MAX_HEIGHT) as i32;
    if width == NATIVE_WIDTH as i32 && height == NATIVE_HEIGHT as i32 {
        return Layout {
            width,
            height,
            wide: false,
            frame: (8, 8, 944, 524),
            title_bar: TITLE_BAR,
            menu_bar: MENU_BAR,
            left_panel: LEFT_PANEL,
            center_panel: CENTER_PANEL,
            right_panel: RIGHT_PANEL,
            bottom_panel: BOTTOM_PANEL,
            dither_button: DITHER_BUTTON,
            noise_button: NOISE_BUTTON,
            mock_button: MOCK_BUTTON,
            emit_button: EMIT_BUTTON,
            mode_rapido_button: MODE_RAPIDO_BUTTON,
            mode_nodos_button: MODE_NODOS_BUTTON,
            save_button: SAVE_BUTTON,
            graph_origin: GRAPH_ORIGIN,
            graph_panel_w: GRAPH_PANEL_W,
            graph_panel_h: GRAPH_PANEL_H,
            graph_preset: GRAPH_PRESET_BUTTON,
            graph_cats: GRAPH_CAT_BUTTONS,
            graph_search: GRAPH_SEARCH_RECT,
            graph_snap: GRAPH_SNAP_BUTTON,
            palette: (PALETTE_X, PALETTE_Y, PALETTE_W, PALETTE_H_COMPACT),
            palette_step: PALETTE_STEP_COMPACT,
            layers_top: 122,
            layers_row_h: 30,
            scenes_top: 122,
            scenes_step: 26,
            module: (MODULE_X, MODULE_Y, MODULE_W, MODULE_H),
            module_step: MODULE_STEP,
            mixer_label_x: MIXER_LABEL_X,
            mixer_bars_x: MIXER_BARS_X,
            mixer_mute_x: MIXER_MUTE_X,
            mixer_mute_w: MIXER_MUTE_W,
            mixer_solo_x: MIXER_SOLO_X,
            mixer_solo_w: MIXER_SOLO_W,
            mixer_gain_dec_x: MIXER_GAIN_DEC_X,
            mixer_gain_dec_w: MIXER_GAIN_DEC_W,
            mixer_gain_val_x: MIXER_GAIN_VAL_X,
            mixer_gain_val_w: MIXER_GAIN_VAL_W,
            mixer_gain_inc_x: MIXER_GAIN_INC_X,
            mixer_gain_inc_w: MIXER_GAIN_INC_W,
            mixer_separator_x: 226,
            telemetry_x: TELEMETRY_X,
            telemetry_right: TELEMETRY_RIGHT,
            mixed_rows_y: 456,
            mixer_row_step: MIXER_ROW_STEP,
            modal: MODAL_RECT,
            chrome_hint_y: 88,
        };
    }
    let frame = (8, 8, width - 16, height - 16);
    let right = width - 8;
    let title_bar = (12, 12, width - 24, 26);
    let menu_bar = (12, 44, width - 24, 40);
    let bottom_panel = (16, height - 16 - 72, width - 32, 72);
    let panel_y = 92;
    let panel_bottom = bottom_panel.1 - 8;
    let panel_h = (panel_bottom - panel_y).max(120);
    let left_w = 176;
    let right_w = 196;
    let left_panel = (16, panel_y, left_w, panel_h);
    let right_panel = (right - 8 - right_w, panel_y, right_w, panel_h);
    let center_x = left_panel.0 + left_w + 8;
    let center_w = (right_panel.0 - 8 - center_x).max(380);
    let center_panel = (center_x, panel_y, center_w, panel_h);
    let save_button = (right - 20 - 104, 51, 104, 26);
    let mode_nodos_button = (save_button.0 - 8 - 56, 51, 56, 26);
    let mode_rapido_button = (mode_nodos_button.0 - 4 - 58, 51, 58, 26);
    let graph_origin = (center_panel.0 + 8, center_panel.1 + 34);
    let graph_panel_w = center_panel.2 - 16;
    let graph_panel_h = center_panel.3 - 42;
    let graph_preset = (center_panel.0 + 8, panel_y + 6, 112, 14);
    let cat_x = graph_preset.0 + 124;
    let graph_cats = [
        (PaletteCategory::Entrada, (cat_x, graph_preset.1, 50, 14)),
        (
            PaletteCategory::Filtro,
            (cat_x + 52, graph_preset.1, 50, 14),
        ),
        (
            PaletteCategory::Widget,
            (cat_x + 104, graph_preset.1, 50, 14),
        ),
        (
            PaletteCategory::Salida,
            (cat_x + 156, graph_preset.1, 50, 14),
        ),
    ];
    let search_x = cat_x + 210;
    let graph_search = (
        search_x,
        graph_preset.1,
        (center_panel.0 + center_panel.2 - 10 - search_x).max(80),
        14,
    );
    let graph_snap = (
        graph_origin.0 + graph_panel_w - 52,
        graph_origin.1 + 3,
        48,
        12,
    );
    let modal = ((width - 480) / 2, (height - 340) / 2, 480, 340);
    Layout {
        width,
        height,
        wide: true,
        frame,
        title_bar,
        menu_bar,
        left_panel,
        center_panel,
        right_panel,
        bottom_panel,
        dither_button: DITHER_BUTTON,
        noise_button: NOISE_BUTTON,
        mock_button: MOCK_BUTTON,
        emit_button: EMIT_BUTTON,
        mode_rapido_button,
        mode_nodos_button,
        save_button,
        graph_origin,
        graph_panel_w,
        graph_panel_h,
        graph_preset,
        graph_cats,
        graph_search,
        graph_snap,
        palette: (
            left_panel.0 + 8,
            left_panel.1 + 28,
            left_panel.2 - 16,
            PALETTE_H,
        ),
        palette_step: PALETTE_STEP,
        layers_top: left_panel.1 + 30,
        layers_row_h: 32,
        scenes_top: left_panel.1 + 30,
        scenes_step: 28,
        module: (
            right_panel.0 + 8,
            right_panel.1 + 24,
            right_panel.2 - 16,
            60,
        ),
        module_step: 62,
        mixer_label_x: bottom_panel.0 + 16,
        mixer_bars_x: bottom_panel.0 + 60,
        mixer_mute_x: bottom_panel.0 + 94,
        mixer_mute_w: MIXER_MUTE_W,
        mixer_solo_x: bottom_panel.0 + 124,
        mixer_solo_w: MIXER_SOLO_W,
        mixer_gain_dec_x: bottom_panel.0 + 154,
        mixer_gain_dec_w: MIXER_GAIN_DEC_W,
        mixer_gain_val_x: bottom_panel.0 + 165,
        mixer_gain_val_w: MIXER_GAIN_VAL_W,
        mixer_gain_inc_x: bottom_panel.0 + 198,
        mixer_gain_inc_w: MIXER_GAIN_INC_W,
        mixer_separator_x: bottom_panel.0 + 210,
        telemetry_x: bottom_panel.0 + 216,
        telemetry_right: bottom_panel.0 + bottom_panel.2 - 8,
        mixed_rows_y: bottom_panel.1 + 20,
        mixer_row_step: MIXER_ROW_STEP,
        modal,
        chrome_hint_y: menu_bar.1 + 44,
    }
}

#[cfg(test)]
pub(crate) fn render_snapshot(snapshot: &UiSnapshot) -> Vec<u32> {
    render_ui(snapshot).pixels
}

#[cfg(test)]
pub(crate) fn render_ui(snapshot: &UiSnapshot) -> RenderedUi {
    render_ui_sized(snapshot, NATIVE_WIDTH, NATIVE_HEIGHT)
}

pub(crate) fn render_ui_sized(
    snapshot: &UiSnapshot,
    window_width: usize,
    window_height: usize,
) -> RenderedUi {
    studio::render(snapshot, window_width, window_height)
}

fn render_layout(
    snapshot: &UiSnapshot,
    mut layout: Layout,
    source_graph: &liucast_graph::Graph,
) -> RenderedUi {
    let width = layout.width as usize;
    let height = layout.height as usize;
    let mut pixels = vec![0_u32; width * height];
    let mut regions: Vec<HotRegion> = Vec::new();
    fill(&mut pixels, DESKTOP);

    // Outer window frame and title bar.
    bevel(
        &mut pixels,
        width,
        height,
        layout.frame.0,
        layout.frame.1,
        layout.frame.2,
        layout.frame.3,
        FACE,
    );
    rectangle(
        &mut pixels,
        width,
        height,
        layout.title_bar.0,
        layout.title_bar.1,
        layout.title_bar.2,
        layout.title_bar.3,
        NAVY,
    );
    draw_text(&mut pixels, width, height, 22, 17, 2, LIGHT, "LIUCAST", 300);
    draw_text(
        &mut pixels,
        width,
        height,
        116,
        21,
        1,
        0x00c8_d8ff,
        "ESTUDIO 1985",
        300,
    );
    let title_right = format!("{} {}", snapshot.target_os, snapshot.target_arch);
    let title_right_end =
        layout.title_bar.0 + layout.title_bar.2 - 10 - text_width(&title_right, 1);
    draw_text(
        &mut pixels,
        width,
        height,
        title_right_end.max(300),
        21,
        1,
        0x00c8_d8ff,
        &title_right,
        layout.title_bar.0 + layout.title_bar.2,
    );

    // Menu bar: record, canvas selection, chrome toggles, save, shortcuts.
    bevel(
        &mut pixels,
        width,
        height,
        layout.menu_bar.0,
        layout.menu_bar.1,
        layout.menu_bar.2,
        layout.menu_bar.3,
        FACE,
    );
    button(
        &mut pixels,
        width,
        height,
        RECORD_BUTTON,
        if snapshot.recording {
            "DETENER"
        } else {
            "GRABAR"
        },
        snapshot.recording,
        if snapshot.recording { RED } else { FACE },
        if snapshot.recording { LIGHT } else { DARK },
        &mut regions,
        UiHit::Record,
    );
    button(
        &mut pixels,
        width,
        height,
        LANDSCAPE_BUTTON,
        "16:9",
        snapshot.active_canvas == 1,
        if snapshot.active_canvas == 1 {
            SOFT
        } else {
            FACE
        },
        if snapshot.active_canvas == 1 {
            NAVY
        } else {
            DARK
        },
        &mut regions,
        UiHit::Canvas(1),
    );
    button(
        &mut pixels,
        width,
        height,
        PORTRAIT_BUTTON,
        "9:16",
        snapshot.active_canvas == 2,
        if snapshot.active_canvas == 2 {
            SOFT
        } else {
            FACE
        },
        if snapshot.active_canvas == 2 {
            NAVY
        } else {
            DARK
        },
        &mut regions,
        UiHit::Canvas(2),
    );
    button(
        &mut pixels,
        width,
        height,
        layout.dither_button,
        if snapshot.chrome.dither_enabled {
            "TRAMA SI"
        } else {
            "TRAMA NO"
        },
        snapshot.chrome.dither_enabled,
        if snapshot.chrome.dither_enabled {
            SOFT
        } else {
            FACE
        },
        DARK,
        &mut regions,
        UiHit::ToggleDither,
    );
    button(
        &mut pixels,
        width,
        height,
        layout.noise_button,
        if snapshot.chrome.noise_enabled {
            "RUIDO SI"
        } else {
            "RUIDO NO"
        },
        snapshot.chrome.noise_enabled,
        if snapshot.chrome.noise_enabled {
            SOFT
        } else {
            FACE
        },
        DARK,
        &mut regions,
        UiHit::ToggleNoise,
    );
    button(
        &mut pixels,
        width,
        height,
        layout.mock_button,
        if snapshot.mock_enabled {
            "MOCK SI"
        } else {
            "MOCK NO"
        },
        snapshot.mock_enabled,
        if snapshot.mock_enabled { SOFT } else { FACE },
        DARK,
        &mut regions,
        UiHit::ToggleMock,
    );
    let has_live_output = snapshot.enabled_modules.iter().any(|kind| {
        snapshot
            .modules
            .iter()
            .any(|module| module.kind == *kind && module.state == UiModuleState::Live)
    });
    let emit_enabled = snapshot.streaming || has_live_output;
    button(
        &mut pixels,
        width,
        height,
        layout.emit_button,
        if snapshot.streaming {
            "DETENER"
        } else {
            "EMITIR"
        },
        snapshot.streaming,
        if snapshot.streaming {
            RED
        } else if emit_enabled {
            FACE
        } else {
            SOFT
        },
        if snapshot.streaming {
            LIGHT
        } else if emit_enabled {
            NAVY
        } else {
            SHADOW
        },
        &mut regions,
        UiHit::Emit,
    );
    for (mode, rect) in [
        (ViewMode::Rapido, layout.mode_rapido_button),
        (ViewMode::Nodos, layout.mode_nodos_button),
    ] {
        let active = snapshot.view_mode == mode;
        small_button(
            &mut pixels,
            width,
            height,
            rect,
            mode.label_es(),
            active,
            if active { SOFT } else { FACE },
            if active { NAVY } else { DARK },
            &mut regions,
            UiHit::ViewMode(mode),
        );
    }
    button(
        &mut pixels,
        width,
        height,
        layout.save_button,
        "GUARDAR",
        false,
        FACE,
        DARK,
        &mut regions,
        UiHit::SaveLayout,
    );

    // Left panel: compact tabs (scenes / layers / add) with per-tab content.
    bevel(
        &mut pixels,
        width,
        height,
        layout.left_panel.0,
        layout.left_panel.1,
        layout.left_panel.2,
        layout.left_panel.3,
        FACE,
    );
    draw_text(
        &mut pixels,
        width,
        height,
        layout.left_panel.0 + 8,
        layout.left_panel.1 + 4,
        1,
        NAVY,
        "PANEL",
        160,
    );
    let sidebar = layout.left_panel;
    let scenes_height = (sidebar.3 / 5)
        .max(18 + snapshot.scenes.len().min(3) as i32 * 26)
        .clamp(44, 96);
    let source_count = source_graph
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Capture(_)))
        .count();
    let layer_count = snapshot
        .layout
        .widgets
        .iter()
        .filter(|widget| widget.placement(snapshot.active_canvas).is_some())
        .count();
    let sources_height = (22 + source_count as i32 * 12 + layer_count as i32 * 28)
        .clamp(46, (sidebar.3 - scenes_height - 68).clamp(46, 144));
    let scene_offset = usize::from(snapshot.workspace.sidebar_offsets[0])
        .min(snapshot.scenes.len().saturating_sub(1));
    let source_offset = usize::from(snapshot.workspace.sidebar_offsets[1])
        .min((source_count + layer_count).saturating_sub(1));
    for (tab, offset, section_height, title) in [
        (LeftTab::Scenes, 0, scenes_height, "ESCENAS"),
        (LeftTab::Layers, scenes_height, sources_height, "FUENTES"),
        (
            LeftTab::Add,
            scenes_height + sources_height,
            sidebar.3 - scenes_height - sources_height,
            "AGREGAR",
        ),
    ] {
        layout.left_panel = (sidebar.0, sidebar.1 + offset, sidebar.2, section_height);
        layout.scenes_top = layout.left_panel.1 + 18;
        layout.layers_top = layout.left_panel.1 + 18;
        layout.layers_row_h = 28;
        layout.palette = (sidebar.0 + 8, layout.left_panel.1 + 18, sidebar.2 - 16, 12);
        layout.palette_step = 12;
        rectangle(
            &mut pixels,
            width,
            height,
            sidebar.0 + 2,
            layout.left_panel.1,
            sidebar.2 - 4,
            16,
            NAVY,
        );
        draw_text(
            &mut pixels,
            width,
            height,
            sidebar.0 + 8,
            layout.left_panel.1 + 4,
            1,
            LIGHT,
            title,
            sidebar.0 + sidebar.2 - 60,
        );
        if tab != LeftTab::Add {
            let (offset, count) = if tab == LeftTab::Scenes {
                (scene_offset, snapshot.scenes.len())
            } else {
                (source_offset, source_count + layer_count)
            };
            for (index, target, enabled, text) in [
                (0, offset.saturating_sub(1), offset > 0, "^"),
                (1, offset.saturating_add(1), offset + 1 < count, "v"),
            ] {
                if enabled {
                    let [scenes, sources] = snapshot.workspace.sidebar_offsets;
                    small_button(
                        &mut pixels,
                        width,
                        height,
                        (
                            sidebar.0 + sidebar.2 - 54 + index * 18,
                            layout.left_panel.1 + 2,
                            16,
                            12,
                        ),
                        text,
                        false,
                        FACE,
                        DARK,
                        &mut regions,
                        UiHit::SidebarPage {
                            scenes: if tab == LeftTab::Scenes {
                                target.min(u16::MAX as usize) as u16
                            } else {
                                scenes
                            },
                            sources: if tab == LeftTab::Layers {
                                target.min(u16::MAX as usize) as u16
                            } else {
                                sources
                            },
                        },
                    );
                }
            }
        }
        match tab {
            LeftTab::Add => {
                // Compact layout: two columns of widget buttons so the `NODOS:`
                // grid (capture/filter/output node kinds) also fits in the panel.
                let columns = 2;
                let col_gap = 4;
                let col_w = (layout.palette.2 - col_gap * (columns - 1)) / columns;
                let mut rows = 0;
                for (index, kind) in PALETTE.iter().enumerate() {
                    let column = index % columns as usize;
                    let row = index / columns as usize;
                    rows = row + 1;
                    let (x, y, w, h) = (
                        layout.palette.0 + column as i32 * (col_w + col_gap),
                        layout.palette.1 + row as i32 * layout.palette_step,
                        col_w,
                        layout.palette.3,
                    );
                    // The compact palette stays visible alongside both lists.
                    if y + h <= layout.left_panel.1 + layout.left_panel.3 - 2 {
                        small_button(
                            &mut pixels,
                            width,
                            height,
                            (x, y, w, h),
                            widget_label(*kind),
                            false,
                            SOFT,
                            DARK,
                            &mut regions,
                            UiHit::AddWidget(*kind),
                        );
                    }
                }
                // Typed graph nodes below the widget buttons.
                let nodes_top = layout.palette.1 + rows as i32 * layout.palette_step + 4;
                let panel_bottom = layout.left_panel.1 + layout.left_panel.3 - 4;
                if nodes_top + 12 <= panel_bottom {
                    draw_text(
                        &mut pixels,
                        width,
                        height,
                        layout.palette.0,
                        nodes_top,
                        1,
                        NAVY,
                        "NODOS:",
                        layout.left_panel.0 + layout.left_panel.2 - 6,
                    );
                }
                let grid_top = nodes_top + 12;
                let cell_h = if layout.wide { 14 } else { 12 };
                let cell_step = cell_h + 4;
                let cell_w = (layout.palette.2 - col_gap) / 2;
                for (index, (kind, label)) in NODE_PALETTE.iter().enumerate() {
                    let column = index % 2;
                    let row = index / 2;
                    let y = grid_top + row as i32 * cell_step;
                    if y + cell_h > panel_bottom {
                        break;
                    }
                    let rect = (
                        layout.palette.0 + column as i32 * (cell_w + col_gap),
                        y,
                        cell_w,
                        cell_h,
                    );
                    small_button(
                        &mut pixels,
                        width,
                        height,
                        rect,
                        label,
                        false,
                        FACE,
                        DARK,
                        &mut regions,
                        UiHit::AddNode(*kind),
                    );
                }
            }
            LeftTab::Layers => {
                for node in source_graph
                    .nodes
                    .iter()
                    .filter(|node| matches!(node.kind, NodeKind::Capture(_)))
                    .skip(source_offset)
                {
                    let y = layout.layers_top;
                    if y + 12 > layout.left_panel.1 + layout.left_panel.3 - 4 {
                        break;
                    }
                    let row = (sidebar.0 + 4, y, sidebar.2 - 8, 12);
                    small_button(
                        &mut pixels,
                        width,
                        height,
                        row,
                        &format!("N{} {}", node.id, node.title),
                        snapshot.selected_node == Some(node.id),
                        SOFT,
                        DARK,
                        &mut regions,
                        UiHit::SourceNode(node.id),
                    );
                    layout.layers_top += 12;
                }
                let mut layers: Vec<(i32, u64, &Widget)> = snapshot
                    .layout
                    .widgets
                    .iter()
                    .filter_map(|widget| {
                        widget
                            .placement(snapshot.active_canvas)
                            .map(|placement| (placement.z_index, widget.id, widget))
                    })
                    .collect();
                layers.sort_by_key(|(z_index, id, _)| (*z_index, *id));
                if layers.is_empty() {
                    draw_text(
                        &mut pixels,
                        width,
                        height,
                        layout.left_panel.0 + 8,
                        layout.layers_top + 2,
                        1,
                        SHADOW,
                        "sin capas",
                        layout.left_panel.0 + 140,
                    );
                }
                let row_x = layout.left_panel.0 + 4;
                let row_w = layout.left_panel.2 - 8;
                for (row, (_, id, widget)) in layers
                    .iter()
                    .rev()
                    .skip(source_offset.saturating_sub(source_count))
                    .enumerate()
                {
                    let y = layout.layers_top + row as i32 * layout.layers_row_h;
                    if y + 28 > layout.left_panel.1 + layout.left_panel.3 - 4 {
                        break;
                    }
                    let Some(placement) = widget.placement(snapshot.active_canvas) else {
                        continue;
                    };
                    bevel(&mut pixels, width, height, row_x, y, row_w, 28, SOFT);
                    let label = format!("{} {}", widget_label(widget.kind), id);
                    let selected = snapshot.selected_widget == Some(*id);
                    draw_text(
                        &mut pixels,
                        width,
                        height,
                        row_x + 4,
                        y + 4,
                        1,
                        if selected { NAVY } else { DARK },
                        &label,
                        row_x + 58,
                    );
                    // Selection owns the label, not the control cluster below it.
                    regions.push(HotRegion {
                        rect: Rect::new(f64::from(row_x), f64::from(y), f64::from(row_w), 13.0),
                        hit: UiHit::Widget { id: *id },
                    });
                    // Linked graph node line and compact `N` link button. The
                    // button sits left of the z/visibility/lock cluster so those
                    // fixed targets never move.
                    let linked = widget
                        .config
                        .settings
                        .get("node")
                        .and_then(|value| value.parse::<u64>().ok());
                    let link_label = match linked {
                        Some(node) => format!("N{node}"),
                        None => "N-".to_string(),
                    };
                    draw_text(
                        &mut pixels,
                        width,
                        height,
                        row_x + 4,
                        y + 16,
                        1,
                        SHADOW,
                        &link_label,
                        row_x + 22,
                    );
                    small_button(
                        &mut pixels,
                        width,
                        height,
                        (row_x + 22, y + 14, 16, 12),
                        "N",
                        linked.is_some(),
                        if linked.is_some() { GREEN } else { FACE },
                        if linked.is_some() { LIGHT } else { DARK },
                        &mut regions,
                        UiHit::LayerLink(*id),
                    );
                    small_button(
                        &mut pixels,
                        width,
                        height,
                        (row_x + 60, y + 14, 16, 12),
                        "^",
                        false,
                        FACE,
                        DARK,
                        &mut regions,
                        UiHit::LayerUp(*id),
                    );
                    small_button(
                        &mut pixels,
                        width,
                        height,
                        (row_x + 78, y + 14, 16, 12),
                        "v",
                        false,
                        FACE,
                        DARK,
                        &mut regions,
                        UiHit::LayerDown(*id),
                    );
                    small_button(
                        &mut pixels,
                        width,
                        height,
                        (row_x + 98, y + 14, 16, 12),
                        "O",
                        placement.visible,
                        if placement.visible { GREEN } else { FACE },
                        if placement.visible { LIGHT } else { DARK },
                        &mut regions,
                        UiHit::LayerVisible(*id),
                    );
                    small_button(
                        &mut pixels,
                        width,
                        height,
                        (row_x + 116, y + 14, 16, 12),
                        "L",
                        placement.locked,
                        if placement.locked { RED } else { FACE },
                        if placement.locked { LIGHT } else { DARK },
                        &mut regions,
                        UiHit::LayerLock(*id),
                    );
                }
            }
            LeftTab::Scenes => {
                let panel_right = layout.left_panel.0 + layout.left_panel.2 - 4;
                // Header row: `[+]` creates a scene; per-row `[D]` duplicates and
                // `[R]` renames the scene.
                let add_rect = (panel_right - 16, layout.left_panel.1 + 3, 16, 10);
                small_button(
                    &mut pixels,
                    width,
                    height,
                    add_rect,
                    "+",
                    false,
                    FACE,
                    DARK,
                    &mut regions,
                    UiHit::SceneAdd,
                );
                if snapshot.scenes.is_empty() {
                    draw_text(
                        &mut pixels,
                        width,
                        height,
                        layout.left_panel.0 + 8,
                        layout.scenes_top + 2,
                        1,
                        SHADOW,
                        "sin escenas",
                        layout.left_panel.0 + 140,
                    );
                }
                let row_x = layout.left_panel.0 + 4;
                let row_w = layout.left_panel.2 - 8;
                for (index, scene) in snapshot.scenes.iter().skip(scene_offset).enumerate() {
                    let y = layout.scenes_top + index as i32 * layout.scenes_step;
                    if y + 22 > layout.left_panel.1 + layout.left_panel.3 - 4 {
                        break;
                    }
                    let active = scene.id == snapshot.active_scene;
                    let label = scene_label(&scene.name);
                    bevel(
                        &mut pixels,
                        width,
                        height,
                        row_x,
                        y,
                        row_w,
                        22,
                        if active { SOFT } else { FACE },
                    );
                    if active {
                        outline(
                            &mut pixels,
                            width,
                            height,
                            row_x - 1,
                            y - 1,
                            row_w + 2,
                            24,
                            NAVY,
                        );
                    }
                    let dup_rect = (row_x + row_w - 32, y + 5, 14, 12);
                    let rename_rect = (row_x + row_w - 16, y + 5, 14, 12);
                    let renaming_here = snapshot
                        .scene_rename
                        .as_ref()
                        .is_some_and(|(id, _)| *id == scene.id);
                    if renaming_here {
                        // Editable rename field replaces the label while renaming.
                        let field = (row_x + 4, y + 4, row_w - 40, 14);
                        bevel(
                            &mut pixels,
                            width,
                            height,
                            field.0,
                            field.1,
                            field.2,
                            field.3,
                            SOFT,
                        );
                        outline(
                            &mut pixels,
                            width,
                            height,
                            field.0 - 1,
                            field.1 - 1,
                            field.2 + 2,
                            field.3 + 2,
                            LIGHT,
                        );
                        let text = snapshot
                            .scene_rename
                            .as_ref()
                            .map(|(_, text)| text.as_str())
                            .unwrap_or("");
                        let shown = if text.is_empty() {
                            "(vacio)".to_string()
                        } else {
                            clip_line(&text.to_uppercase(), ((field.2 - 6) / 6) as usize)
                        };
                        draw_text(
                            &mut pixels,
                            width,
                            height,
                            field.0 + 3,
                            field.1 + 3,
                            1,
                            if text.is_empty() { SHADOW } else { NAVY },
                            &shown,
                            field.0 + field.2 - 2,
                        );
                    } else {
                        draw_text(
                            &mut pixels,
                            width,
                            height,
                            row_x + 6,
                            y + 7,
                            1,
                            if active { NAVY } else { DARK },
                            &clip_line(&label, ((row_w - 40) / 6) as usize),
                            row_x + row_w - 36,
                        );
                    }
                    // Row selection region first so the compact buttons win hits.
                    regions.push(HotRegion {
                        rect: Rect::new(f64::from(row_x), f64::from(y), f64::from(row_w), 22.0),
                        hit: UiHit::Scene(scene.id),
                    });
                    small_button(
                        &mut pixels,
                        width,
                        height,
                        dup_rect,
                        "D",
                        false,
                        FACE,
                        DARK,
                        &mut regions,
                        UiHit::SceneDup(scene.id),
                    );
                    small_button(
                        &mut pixels,
                        width,
                        height,
                        rename_rect,
                        "R",
                        renaming_here,
                        if renaming_here { GREEN } else { FACE },
                        if renaming_here { LIGHT } else { DARK },
                        &mut regions,
                        UiHit::SceneRename(scene.id),
                    );
                }
            }
        }
    }
    layout.left_panel = sidebar;

    // Right panel: node inspector in Nodos with a selected node, compact
    // platform/protocol cards otherwise.
    match (&snapshot.node_inspector, snapshot.view_mode) {
        (Some(inspector), ViewMode::Nodos) => {
            draw_node_inspector(
                &mut pixels,
                width,
                height,
                &layout,
                snapshot,
                inspector,
                &mut regions,
            );
        }
        _ => draw_modules_panel(&mut pixels, width, height, &layout, snapshot, &mut regions),
    }

    // Center panel: preview canvas (Rapido) or node graph (Nodos).
    let spec = snapshot
        .canvases
        .iter()
        .find(|canvas| canvas.id == snapshot.active_canvas)
        .cloned()
        .unwrap_or_else(|| CanvasSpec::landscape_1080p(snapshot.active_canvas));
    let mut graph_nodes: Vec<(u64, i32, i32)> = Vec::new();
    let canvas_screen = if snapshot.view_mode == ViewMode::Nodos {
        draw_graph_panel(
            &mut pixels,
            width,
            height,
            &layout,
            snapshot,
            &mut regions,
            &mut graph_nodes,
        );
        Rect::default()
    } else {
        draw_rapido_center(
            &mut pixels,
            width,
            height,
            &layout,
            snapshot,
            &spec,
            &mut regions,
        )
    };

    // Bottom bar: recorder LED, split audio mixer (left) and compact
    // telemetry (right).
    bevel(
        &mut pixels,
        width,
        height,
        layout.bottom_panel.0,
        layout.bottom_panel.1,
        layout.bottom_panel.2,
        layout.bottom_panel.3,
        FACE,
    );
    rectangle(
        &mut pixels,
        width,
        height,
        layout.bottom_panel.0 + 4,
        layout.bottom_panel.1 + 8,
        8,
        56,
        if snapshot.recording { RED } else { GREEN },
    );

    // Audio mixer (left): three rows (MIC / SISTEMA / MASTER) with bitmap
    // level bars, MUTE/SOLO toggles and a -/+ gain fader in dB. Levels come
    // from the live snapshot, never from a fake animation.
    draw_text(
        &mut pixels,
        width,
        height,
        layout.mixer_label_x,
        layout.bottom_panel.1 + 5,
        1,
        NAVY,
        "MEZCLADOR",
        layout.mixer_mute_x + layout.mixer_mute_w,
    );
    let rows = [
        (
            AudioChannel::Mic,
            snapshot.mic_muted,
            snapshot.mic_solo,
            snapshot.mic_gain_db,
            snapshot.mic_level,
            UiHit::MuteMic,
        ),
        (
            AudioChannel::System,
            snapshot.system_muted,
            snapshot.system_solo,
            snapshot.system_gain_db,
            snapshot.system_level,
            UiHit::MuteSystem,
        ),
        (
            AudioChannel::Master,
            snapshot.master_muted,
            snapshot.master_solo,
            snapshot.master_gain_db,
            snapshot.master_level,
            UiHit::MuteMaster,
        ),
    ];
    for (row, (channel, muted, solo, gain_db, level, mute_hit)) in rows.into_iter().enumerate() {
        let y = layout.mixed_rows_y + row as i32 * layout.mixer_row_step;
        draw_text(
            &mut pixels,
            width,
            height,
            layout.mixer_label_x,
            y + 3,
            1,
            if muted { SHADOW } else { DARK },
            channel.label_es(),
            layout.mixer_bars_x - 2,
        );
        let lit = if muted {
            0
        } else {
            (level.clamp(0.0, 1.0) * MIXER_BARS_SEGMENTS as f32).round() as i32
        };
        for segment in 0..MIXER_BARS_SEGMENTS {
            let color = if muted {
                SHADOW
            } else if segment >= lit {
                DARK
            } else if segment < 4 {
                GREEN
            } else if segment < 6 {
                NAVY
            } else {
                RED
            };
            rectangle(
                &mut pixels,
                width,
                height,
                layout.mixer_bars_x + segment * MIXER_BARS_STEP,
                y + 1,
                MIXER_BARS_W,
                MIXER_BUTTON_H - 3,
                color,
            );
        }
        if channel == AudioChannel::System {
            draw_text(
                &mut pixels,
                width,
                height,
                layout.mixer_mute_x,
                y + 3,
                1,
                SHADOW,
                "SIN LOOPBACK",
                layout.mixer_separator_x - 4,
            );
            continue;
        }
        small_button(
            &mut pixels,
            width,
            height,
            (layout.mixer_mute_x, y, layout.mixer_mute_w, MIXER_BUTTON_H),
            "MUTE",
            muted,
            if muted { RED } else { FACE },
            if muted { LIGHT } else { DARK },
            &mut regions,
            mute_hit,
        );
        small_button(
            &mut pixels,
            width,
            height,
            (layout.mixer_solo_x, y, layout.mixer_solo_w, MIXER_BUTTON_H),
            "SOLO",
            solo,
            if solo { GREEN } else { FACE },
            if solo { LIGHT } else { DARK },
            &mut regions,
            UiHit::Solo(channel),
        );
        small_button(
            &mut pixels,
            width,
            height,
            (
                layout.mixer_gain_dec_x,
                y,
                layout.mixer_gain_dec_w,
                MIXER_BUTTON_H,
            ),
            "-",
            false,
            FACE,
            DARK,
            &mut regions,
            UiHit::GainDown(channel),
        );
        let gain_text = format!("{gain_db:+}dB");
        draw_text(
            &mut pixels,
            width,
            height,
            layout.mixer_gain_val_x + 2,
            y + 3,
            1,
            if gain_db == 0 { SHADOW } else { NAVY },
            &gain_text,
            layout.mixer_gain_val_x + layout.mixer_gain_val_w,
        );
        small_button(
            &mut pixels,
            width,
            height,
            (
                layout.mixer_gain_inc_x,
                y,
                layout.mixer_gain_inc_w,
                MIXER_BUTTON_H,
            ),
            "+",
            false,
            FACE,
            DARK,
            &mut regions,
            UiHit::GainUp(channel),
        );
    }
    rectangle(
        &mut pixels,
        width,
        height,
        layout.mixer_separator_x,
        layout.bottom_panel.1 + 8,
        1,
        58,
        SHADOW,
    );

    // Telemetry (right): status, live metrics, hardware, canvas and shortcuts.
    let status: String = snapshot.status.chars().take(110).collect();
    draw_text(
        &mut pixels,
        width,
        height,
        layout.telemetry_x,
        layout.bottom_panel.1 + 8,
        1,
        DARK,
        &status,
        layout.telemetry_right,
    );
    let telemetry = telemetry_line(snapshot);
    draw_text(
        &mut pixels,
        width,
        height,
        layout.telemetry_x,
        layout.bottom_panel.1 + 21,
        1,
        DARK,
        &telemetry,
        layout.telemetry_right,
    );
    let hw_text: String = format!(
        "{} | {}",
        snapshot
            .hardware_status
            .chars()
            .take(80)
            .collect::<String>(),
        telemetry_memory_line(snapshot)
    );
    draw_text(
        &mut pixels,
        width,
        height,
        layout.telemetry_x,
        layout.bottom_panel.1 + 34,
        1,
        NAVY,
        &hw_text,
        layout.telemetry_right,
    );
    let canvas_info = match snapshot.view_mode {
        ViewMode::Nodos => format!(
            "VISTA NODOS | {} NODOS | {} CABLES | SUBGRAFOS {}",
            snapshot.graph.nodes.len(),
            snapshot.graph.edges.len(),
            snapshot.graph.subgraphs.len()
        ),
        ViewMode::Rapido => format!(
            "LIENZO {} {}x{} | CAPAS {} | {}",
            if snapshot.active_canvas == 2 {
                "9:16"
            } else {
                "16:9"
            },
            spec.width,
            spec.height,
            snapshot.layout.widgets.len(),
            if snapshot.recording {
                "GRABANDO"
            } else {
                "EN ESPERA"
            }
        ),
    };
    draw_text(
        &mut pixels,
        width,
        height,
        layout.telemetry_x,
        layout.bottom_panel.1 + 47,
        1,
        DARK,
        &canvas_info,
        layout.telemetry_right,
    );
    draw_text(
        &mut pixels,
        width,
        height,
        layout.telemetry_x,
        layout.bottom_panel.1 + 60,
        1,
        SHADOW,
        "F1 GUARDAR F2 TRAMA F3 RUIDO F4 MOCK F5 GRABAR TAB/F6 VISTA 1/2 LIENZO ESC SALIR",
        layout.telemetry_right,
    );

    // Classic Bayer 4x4 dither and noise pass over flat panel faces. The
    // pattern is evaluated on a 4px lattice using the local cell within the
    // matrix so both toggles stay visible independently.
    if snapshot.chrome.dither_enabled || snapshot.chrome.noise_enabled {
        let chrome: ChromeState = snapshot.chrome;
        let x_start = layout.frame.0 + 8;
        let x_end = layout.right() - 8;
        let y_start = layout.chrome_hint_y;
        let y_end = (layout.bottom_panel.1 - 8).min(height as i32);
        for (x, y) in (x_start..x_end)
            .step_by(4)
            .flat_map(|x| (y_start..y_end).step_by(4).map(move |y| (x, y)))
        {
            let offset = y as usize * width + x as usize;
            if pixels[offset] != FACE {
                continue;
            }
            let cell_x = x as u32 / 4;
            let cell_y = y as u32 / 4;
            if chrome.dither_at(cell_x, cell_y) {
                pixels[offset] = SOFT;
            } else if chrome.noise_at(cell_x, cell_y) {
                pixels[offset] = 0x00bc_bcbc;
            }
        }
    }

    // Config modal is drawn last so its hit regions win over the base UI.
    if let Some(config) = snapshot.config {
        draw_config_modal(
            &mut pixels,
            width,
            height,
            &layout,
            snapshot,
            &config,
            &mut regions,
        );
    }

    let graph_panel = if snapshot.view_mode == ViewMode::Nodos {
        Rect::new(
            f64::from(layout.graph_origin.0),
            f64::from(layout.graph_origin.1),
            f64::from(layout.graph_panel_w),
            f64::from(layout.graph_panel_h),
        )
    } else {
        Rect::default()
    };
    let hitmap = HitMap {
        regions,
        canvas_screen,
        canvas_width: f64::from(spec.width),
        canvas_height: f64::from(spec.height),
        graph_panel,
        graph_zoom_percent: 100,
        graph_pan_x: 0,
        graph_pan_y: 0,
        selected_nodes: snapshot.selected_nodes.clone(),
        graph_nodes,
        inspector_node: snapshot
            .node_inspector
            .as_ref()
            .map(|inspector| inspector.node),
        selected_node: snapshot.selected_node,
        window: (width as i32, height as i32),
    };
    RenderedUi { pixels, hitmap }
}

/// Compact telemetry string drawn on the right half of the bottom bar. Built
/// from live snapshot fields only, so the UI never invents a connection or
/// a raw boolean.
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

/// Process/hardware memory part of the telemetry bar: `RSS 123MB | VRAM
/// 512/8192MB`. Missing samples render as `--` so the UI never invents a
/// value.
fn telemetry_memory_line(snapshot: &UiSnapshot) -> String {
    let rss = snapshot
        .rss_kb
        .map(|kb| format!("{}MB", kb / 1024))
        .unwrap_or_else(|| "--".into());
    let vram = match (snapshot.vram_used_bytes, snapshot.vram_total_bytes) {
        (Some(used), Some(total)) => {
            format!("{}/{}MB", used / (1024 * 1024), total / (1024 * 1024))
        }
        _ => "--".into(),
    };
    format!("RSS {rss} | VRAM {vram}")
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

fn port_kind_color(kind: PortKind) -> u32 {
    match kind.slot() {
        0 => PORT_VIDEO_COLOR,
        1 => PORT_AUDIO_COLOR,
        2 => PORT_WIDGET_COLOR,
        _ => PORT_CONTROL_COLOR,
    }
}

/// True when the node is not hidden inside a collapsed subgraph.
fn node_visible(node: &GraphNode, graph: &liucast_graph::Graph) -> bool {
    match node.subgraph {
        Some(id) => graph
            .subgraph(id)
            .map(|subgraph| !subgraph.collapsed)
            .unwrap_or(true),
        None => true,
    }
}

/// Screen bounds of a subgraph frame in graph-local coordinates (top padding
/// leaves room for the title and the collapse button).
fn subgraph_bounds(
    graph: &liucast_graph::Graph,
    id: u32,
    panel_w: i32,
    panel_h: i32,
) -> Option<(i32, i32, i32, i32)> {
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    for node in &graph.nodes {
        if node.subgraph != Some(id) {
            continue;
        }
        min_x = min_x.min(node.x);
        min_y = min_y.min(node.y);
        max_x = max_x.max(node.x + NODE_WIDTH);
        max_y = max_y.max(node.y + NODE_HEIGHT);
    }
    if min_x == i32::MAX {
        return None;
    }
    let pad = 5;
    let top = 16;
    let x = (min_x - pad).max(0);
    let y = (min_y - top).max(0);
    let right = (max_x + pad).min(panel_w);
    let bottom = (max_y + pad).min(panel_h);
    Some((x, y, (right - x).max(24), (bottom - y).max(24)))
}

/// Orthogonal high-contrast wire between an output and an input port center.
#[allow(clippy::too_many_arguments)]
fn draw_wire(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    color: u32,
) {
    let top = y1.min(y2);
    let tall = (y1 - y2).abs() + 1;
    if x2 >= x1 + 10 {
        let mid = x1 + 10;
        rectangle(pixels, width, height, x1, y1, mid - x1 + 1, 1, color);
        rectangle(pixels, width, height, mid, top, 1, tall, color);
        rectangle(pixels, width, height, mid, y2, x2 - mid + 1, 1, color);
    } else {
        let mid = (x1 + x2) / 2;
        rectangle(
            pixels,
            width,
            height,
            mid.min(x1),
            y1,
            (x1 - mid).abs() + 1,
            1,
            color,
        );
        rectangle(pixels, width, height, mid, top, 1, tall, color);
        rectangle(
            pixels,
            width,
            height,
            mid.min(x2),
            y2,
            (x2 - mid).abs() + 1,
            1,
            color,
        );
    }
}

/// Right panel in Rapido (and in Nodos without a selected node): compact
/// platform/protocol cards.
fn draw_modules_panel(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    layout: &Layout,
    snapshot: &UiSnapshot,
    regions: &mut Vec<HotRegion>,
) {
    bevel(
        pixels,
        width,
        height,
        layout.right_panel.0,
        layout.right_panel.1,
        layout.right_panel.2,
        layout.right_panel.3,
        FACE,
    );
    let (mx, my, mw, mh) = layout.module;
    let panel_right = layout.right_panel.0 + layout.right_panel.2 - 8;
    draw_text(
        pixels,
        width,
        height,
        mx,
        layout.right_panel.1 + 5,
        1,
        NAVY,
        "INSPECTOR / SALIDAS",
        panel_right,
    );
    draw_text(
        pixels,
        width,
        height,
        mx,
        layout.right_panel.1 + 15,
        1,
        SHADOW,
        "SIN NODO SELECCIONADO",
        panel_right,
    );
    for (index, module) in snapshot.modules.iter().enumerate() {
        let x = mx;
        let y = my + index as i32 * layout.module_step;
        if y + mh > layout.right_panel.1 + layout.right_panel.3 - 4 {
            break;
        }
        bevel(pixels, width, height, x, y, mw, mh, SOFT);
        // Card-wide region first: the CFG/toggle buttons pushed afterwards win
        // hit testing because `HitMap::hit` scans regions in reverse.
        regions.push(HotRegion {
            rect: Rect::new(f64::from(x), f64::from(y), f64::from(mw), f64::from(mh)),
            hit: UiHit::SelectModule(module.kind),
        });
        let name = module_label(module.kind);
        draw_text(
            pixels,
            width,
            height,
            x + 5,
            y + 4,
            2,
            DARK,
            name,
            x + mw - 34,
        );
        small_button(
            pixels,
            width,
            height,
            (x + mw - 30, y + 4, 26, 14),
            "CFG",
            false,
            FACE,
            DARK,
            regions,
            UiHit::ModuleConfig(module.kind),
        );
        let (state_text, state_color) = module_state_label(module.state);
        let badge_w = (text_width(state_text, 1) + 8).max(24);
        rectangle(
            pixels,
            width,
            height,
            x + 5,
            y + 20,
            badge_w,
            11,
            state_color,
        );
        draw_text(
            pixels,
            width,
            height,
            x + 9,
            y + 22,
            1,
            LIGHT,
            state_text,
            x + 5 + badge_w,
        );
        if module.state == UiModuleState::Live {
            let enabled = snapshot.enabled_modules.contains(&module.kind);
            small_button(
                pixels,
                width,
                height,
                (x + mw - 68, y + 20, 64, 16),
                if enabled { "ON" } else { "OFF" },
                enabled,
                if enabled { GREEN } else { FACE },
                if enabled { LIGHT } else { DARK },
                regions,
                UiHit::ModuleToggle(module.kind),
            );
        } else {
            let line_count = ((mh - 34) / 9).clamp(0, 3) as usize;
            let lines = wrap_words(&module.detail, ((mw - 10) / 6).max(4) as usize, line_count);
            for (index, line) in lines.iter().enumerate() {
                draw_text(
                    pixels,
                    width,
                    height,
                    x + 5,
                    y + 33 + index as i32 * 9,
                    1,
                    SHADOW,
                    line,
                    x + mw - 5,
                );
            }
        }
    }
    if snapshot.modules.is_empty() {
        draw_text(
            pixels,
            width,
            height,
            mx + 4,
            my,
            1,
            SHADOW,
            "sin modulos",
            panel_right,
        );
    }
}

/// Value text shown by an extended inspector row: Spanish label, unit or
/// enum name already formatted for the 1x bitmap font.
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

/// Contextual inspector shown in the right panel of the node view: only the
/// controls relevant to the selected node kind are drawn.
fn draw_node_inspector(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    layout: &Layout,
    snapshot: &UiSnapshot,
    inspector: &NodeInspector,
    regions: &mut Vec<HotRegion>,
) {
    bevel(
        pixels,
        width,
        height,
        layout.right_panel.0,
        layout.right_panel.1,
        layout.right_panel.2,
        layout.right_panel.3,
        FACE,
    );
    let x = layout.module.0;
    let w = layout.module.2;
    let panel_right = layout.right_panel.0 + layout.right_panel.2 - 8;
    let panel_bottom = layout.right_panel.1 + layout.right_panel.3 - 4;
    let top = layout.right_panel.1;
    draw_text(
        pixels,
        width,
        height,
        x,
        top + 5,
        1,
        NAVY,
        "INSPECTOR",
        panel_right,
    );
    let title = format!("{} {}", inspector.node, inspector.title);
    draw_text(
        pixels,
        width,
        height,
        x,
        top + 17,
        1,
        DARK,
        &clip_line(&title, ((w - 6) / 6) as usize),
        panel_right,
    );
    let (availability_text, availability_color) = match inspector.availability {
        NodeAvailability::Live => ("LISTO", GREEN),
        NodeAvailability::Contract => (inspector.availability.label_es(), NAVY),
        NodeAvailability::Unavailable => (inspector.availability.label_es(), RED),
    };
    let kind_line = format!("{} {}", inspector.kind_label, availability_text);
    draw_text(
        pixels,
        width,
        height,
        x,
        top + 28,
        1,
        availability_color,
        &clip_line(&kind_line, ((w - 6) / 6) as usize),
        panel_right,
    );
    if let Some(state) = &inspector.state_label {
        let color = if state.contains("LISTO") || state.contains("LOCAL") {
            GREEN
        } else if state.contains("CONTRATO") {
            NAVY
        } else {
            RED
        };
        let line = format!("ESTADO: {state}");
        draw_text(
            pixels,
            width,
            height,
            x,
            top + 39,
            1,
            color,
            &clip_line(&line, ((w - 6) / 6) as usize),
            panel_right,
        );
    }
    let params = &inspector.params;
    let mut y = top + 58;
    for control in &inspector.controls {
        match control {
            InspectorControl::Crop | InspectorControl::Scale | InspectorControl::Gain => {
                if y + 16 > panel_bottom {
                    break;
                }
                let label = match control {
                    InspectorControl::Crop => format!("CROP {}%", params.crop_percent),
                    InspectorControl::Scale => format!(
                        "ESC {}.{}x",
                        params.scale_tenths / 10,
                        params.scale_tenths % 10
                    ),
                    InspectorControl::Gain => format!("GAN {}dB", params.gain_db),
                    _ => String::new(),
                };
                draw_text(pixels, width, height, x, y + 3, 1, DARK, &label, x + 78);
                small_button(
                    pixels,
                    width,
                    height,
                    (x + 82, y, 20, 14),
                    "-",
                    false,
                    FACE,
                    DARK,
                    regions,
                    UiHit::InspectorDec(*control),
                );
                small_button(
                    pixels,
                    width,
                    height,
                    (x + 106, y, 20, 14),
                    "+",
                    false,
                    FACE,
                    DARK,
                    regions,
                    UiHit::InspectorInc(*control),
                );
                y += 20;
            }
            InspectorControl::Mute => {
                if y + 16 > panel_bottom {
                    break;
                }
                draw_text(pixels, width, height, x, y + 3, 1, DARK, "SONIDO", x + 78);
                small_button(
                    pixels,
                    width,
                    height,
                    (x + 82, y, 44, 14),
                    if params.mute { "MUTE SI" } else { "MUTE NO" },
                    params.mute,
                    if params.mute { RED } else { FACE },
                    if params.mute { LIGHT } else { DARK },
                    regions,
                    UiHit::InspectorToggle(InspectorControl::Mute),
                );
                y += 20;
            }
            InspectorControl::Mock => {
                if y + 16 > panel_bottom {
                    break;
                }
                small_button(
                    pixels,
                    width,
                    height,
                    (x, y, 84, 14),
                    if params.mock { "MOCK SI" } else { "MOCK NO" },
                    params.mock,
                    if params.mock { GREEN } else { FACE },
                    if params.mock { LIGHT } else { DARK },
                    regions,
                    UiHit::InspectorToggle(InspectorControl::Mock),
                );
                y += 20;
            }
            InspectorControl::Text | InspectorControl::Ingest => {
                if y + 28 > panel_bottom {
                    break;
                }
                let (caption, value) = if *control == InspectorControl::Text {
                    ("TEXTO:", params.text.as_str())
                } else {
                    ("DESTINO:", params.ingest.as_str())
                };
                draw_text(pixels, width, height, x, y, 1, DARK, caption, panel_right);
                let field = (x, y + 10, w, 14);
                bevel(
                    pixels, width, height, field.0, field.1, field.2, field.3, SOFT,
                );
                if snapshot.inspector_text_focus {
                    outline(
                        pixels,
                        width,
                        height,
                        field.0 - 1,
                        field.1 - 1,
                        field.2 + 2,
                        field.3 + 2,
                        LIGHT,
                    );
                }
                let shown = if value.is_empty() {
                    "(vacio)".to_string()
                } else {
                    clip_line(value, ((w - 6) / 6) as usize)
                };
                let color = if value.is_empty() { SHADOW } else { DARK };
                draw_text(
                    pixels,
                    width,
                    height,
                    field.0 + 3,
                    field.1 + 3,
                    1,
                    color,
                    &shown,
                    field.0 + field.2 - 2,
                );
                regions.push(HotRegion {
                    rect: Rect::new(
                        f64::from(field.0),
                        f64::from(field.1),
                        f64::from(field.2),
                        f64::from(field.3),
                    ),
                    hit: UiHit::InspectorFocus(*control),
                });
                y += 28;
            }
            // Extended controls are drawn by the later `inspector.rows` pass.
            _ => {}
        }
    }
    // Extended per-kind rows: every remaining control of `inspector.rows`
    // renders a real, hit-testable widget backed by a graph parameter.
    for control in &inspector.rows {
        if inspector.controls.contains(control) {
            continue;
        }
        let focused =
            snapshot.inspector_text_focus && snapshot.inspector_focus_control == Some(*control);
        match control.kind() {
            InspectorControlKind::Step => {
                if y + 16 > panel_bottom {
                    break;
                }
                let label = format!(
                    "{} {}",
                    control.label_es(),
                    inspector_row_value(params, *control)
                );
                draw_text(
                    pixels,
                    width,
                    height,
                    x,
                    y + 3,
                    1,
                    DARK,
                    &clip_line(&label, ((w - 46) / 6) as usize),
                    x + w - 44,
                );
                small_button(
                    pixels,
                    width,
                    height,
                    (x + w - 42, y, 20, 14),
                    "-",
                    false,
                    FACE,
                    DARK,
                    regions,
                    UiHit::InspectorRow(*control, InspectorRowAction::Dec),
                );
                small_button(
                    pixels,
                    width,
                    height,
                    (x + w - 20, y, 20, 14),
                    "+",
                    false,
                    FACE,
                    DARK,
                    regions,
                    UiHit::InspectorRow(*control, InspectorRowAction::Inc),
                );
                y += 18;
            }
            InspectorControlKind::Toggle => {
                if y + 16 > panel_bottom {
                    break;
                }
                let on = match control {
                    InspectorControl::Bypass => snapshot
                        .graph
                        .node(inspector.node)
                        .map(|node| node.bypass)
                        .unwrap_or(false),
                    _ => inspector_row_value(params, *control) == "SI",
                };
                let label = format!("{} {}", control.label_es(), if on { "SI" } else { "NO" });
                small_button(
                    pixels,
                    width,
                    height,
                    (x, y, w, 14),
                    &clip_line(&label, ((w - 6) / 6) as usize),
                    on,
                    if on { GREEN } else { FACE },
                    if on { LIGHT } else { DARK },
                    regions,
                    UiHit::InspectorRow(*control, InspectorRowAction::Toggle),
                );
                y += 18;
            }
            InspectorControlKind::Cycle => {
                if y + 16 > panel_bottom {
                    break;
                }
                let label = format!(
                    "{}: {} >",
                    control.label_es(),
                    inspector_row_value(params, *control)
                );
                small_button(
                    pixels,
                    width,
                    height,
                    (x, y, w, 14),
                    &clip_line(&label, ((w - 6) / 6) as usize),
                    false,
                    FACE,
                    DARK,
                    regions,
                    UiHit::InspectorRow(*control, InspectorRowAction::Cycle),
                );
                y += 18;
            }
            InspectorControlKind::Text => {
                if y + 28 > panel_bottom {
                    break;
                }
                let value = inspector_row_value(params, *control);
                draw_text(
                    pixels,
                    width,
                    height,
                    x,
                    y,
                    1,
                    DARK,
                    &format!("{}:", control.label_es()),
                    panel_right,
                );
                let field = (x, y + 10, w, 14);
                bevel(
                    pixels, width, height, field.0, field.1, field.2, field.3, SOFT,
                );
                if focused {
                    outline(
                        pixels,
                        width,
                        height,
                        field.0 - 1,
                        field.1 - 1,
                        field.2 + 2,
                        field.3 + 2,
                        LIGHT,
                    );
                }
                let shown = if value.is_empty() {
                    "(vacio)".to_string()
                } else {
                    clip_line(&value, ((w - 6) / 6) as usize)
                };
                let color = if value.is_empty() { SHADOW } else { DARK };
                draw_text(
                    pixels,
                    width,
                    height,
                    field.0 + 3,
                    field.1 + 3,
                    1,
                    color,
                    &shown,
                    field.0 + field.2 - 2,
                );
                regions.push(HotRegion {
                    rect: Rect::new(
                        f64::from(field.0),
                        f64::from(field.1),
                        f64::from(field.2),
                        f64::from(field.3),
                    ),
                    hit: UiHit::InspectorRow(*control, InspectorRowAction::Focus),
                });
                y += 28;
            }
            InspectorControlKind::Trigger => {
                if y + 16 > panel_bottom {
                    break;
                }
                let label = match control {
                    InspectorControl::Preflight => "PREFLIGHT",
                    _ => "PROBAR",
                };
                small_button(
                    pixels,
                    width,
                    height,
                    (x, y, 96, 14),
                    label,
                    false,
                    SOFT,
                    DARK,
                    regions,
                    UiHit::InspectorRow(*control, InspectorRowAction::Trigger),
                );
                let value = format!("x{}", params.mock_trigger);
                if *control == InspectorControl::MockTrigger {
                    draw_text(
                        pixels,
                        width,
                        height,
                        x + 102,
                        y + 3,
                        1,
                        SHADOW,
                        &value,
                        panel_right,
                    );
                } else if *control == InspectorControl::Preflight {
                    draw_text(
                        pixels,
                        width,
                        height,
                        x + 102,
                        y + 3,
                        1,
                        if params.preflight { GREEN } else { SHADOW },
                        if params.preflight { "OK" } else { "PEND" },
                        panel_right,
                    );
                }
                y += 18;
            }
        }
    }
}

/// Paints the dark canvas frame and its dotted safe-area rectangle.
fn paint_canvas_frame(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    spec: &CanvasSpec,
    canvas_screen: Rect,
) {
    let cx = canvas_screen.x.round() as i32;
    let cy = canvas_screen.y.round() as i32;
    let cw = canvas_screen.width.round() as i32;
    let ch = canvas_screen.height.round() as i32;
    rectangle(pixels, width, height, cx, cy, cw, ch, CANVAS_BG);
    outline(pixels, width, height, cx, cy, cw, ch, SHADOW);
    paint_canvas_safe_area(pixels, width, height, spec, canvas_screen);
}

/// Dotted border of the canvas safe area; kept separate from the background
/// fill so the preview monitor can paint its frame first and the safe-area
/// guide on top.
fn paint_canvas_safe_area(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    spec: &CanvasSpec,
    canvas_screen: Rect,
) {
    let cx = canvas_screen.x.round() as i32;
    let cy = canvas_screen.y.round() as i32;
    let scale_x = canvas_screen.width / f64::from(spec.width.max(1));
    let scale_y = canvas_screen.height / f64::from(spec.height.max(1));
    let safe = spec.safe_rect();
    let safe_x = cx + (safe.x * scale_x).round() as i32;
    let safe_y = cy + (safe.y * scale_y).round() as i32;
    let safe_w = (safe.width * scale_x).round() as i32;
    let safe_h = (safe.height * scale_y).round() as i32;
    for (x, y) in dotted_rect(safe_x, safe_y, safe_w, safe_h) {
        rectangle(pixels, width, height, x, y, 1, 1, SHADOW);
    }
}

/// Paints every visible widget of `spec`'s canvas inside `canvas_screen`.
/// Only the editable monitor publishes hit regions (and the selection
/// outline + resize grip) so pointer mapping stays unambiguous in dual view.
#[allow(clippy::too_many_arguments)]
fn paint_canvas_widgets(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    snapshot: &UiSnapshot,
    spec: &CanvasSpec,
    canvas_screen: Rect,
    editable: bool,
    regions: &mut Vec<HotRegion>,
) -> i32 {
    let cx = canvas_screen.x.round() as i32;
    let cy = canvas_screen.y.round() as i32;
    let cw = canvas_screen.width.round() as i32;
    let _ch = canvas_screen.height.round() as i32;
    let scale_x = canvas_screen.width / f64::from(spec.width.max(1));
    let scale_y = canvas_screen.height / f64::from(spec.height.max(1));
    let mut ordered: Vec<(i32, u64, &Widget)> = snapshot
        .layout
        .widgets
        .iter()
        .filter(|widget| widget.enabled)
        .filter_map(|widget| {
            widget
                .placement(spec.id)
                .map(|placement| (placement.z_index, widget.id, widget))
        })
        .collect();
    ordered.sort_by_key(|(z_index, id, _)| (*z_index, *id));
    let mut drawn_widgets = 0i32;
    for (_, _, widget) in &ordered {
        let Some(placement) = widget.placement(spec.id) else {
            continue;
        };
        if !placement.visible {
            continue;
        }
        drawn_widgets += 1;
        let wx = cx as f64 + placement.rect.x * f64::from(spec.width) * scale_x;
        let wy = cy as f64 + placement.rect.y * f64::from(spec.height) * scale_y;
        let ww = (placement.rect.width * f64::from(spec.width) * scale_x).round() as i32;
        let wh = (placement.rect.height * f64::from(spec.height) * scale_y).round() as i32;
        let wx = wx.round() as i32;
        let wy = wy.round() as i32;
        let ww = ww.max(10);
        let wh = wh.max(10);
        let face = if widget_opacity(widget) < 50 {
            SOFT
        } else {
            FACE
        };
        bevel(pixels, width, height, wx, wy, ww, wh, face);
        if !snapshot.recent_events.is_empty()
            && matches!(
                widget.kind,
                WidgetKind::Chat | WidgetKind::Alert | WidgetKind::Donation
            )
            && draw_live_preview(
                pixels,
                width,
                height,
                widget,
                wx,
                wy,
                ww,
                wh,
                &snapshot.recent_events,
            )
        {
            // Real live events were painted.
        } else if snapshot.mock_enabled {
            draw_mock_preview(pixels, width, height, widget, wx, wy, ww, wh);
        }
        let label = format!("{} {}", widget_label(widget.kind), widget.id);
        draw_text(
            pixels,
            width,
            height,
            wx + 4,
            wy + 4,
            1,
            DARK,
            &label,
            wx + ww - 3,
        );
        if placement.locked {
            rectangle(pixels, width, height, wx + ww - 10, wy + 4, 6, 8, RED);
            rectangle(pixels, width, height, wx + ww - 9, wy + 5, 4, 2, LIGHT);
        }
        if !editable {
            continue;
        }
        regions.push(HotRegion {
            rect: Rect::new(f64::from(wx), f64::from(wy), f64::from(ww), f64::from(wh)),
            hit: UiHit::Widget { id: widget.id },
        });
        if snapshot.selected_widget == Some(widget.id) {
            outline(pixels, width, height, wx, wy, ww, wh, NAVY);
            if ww >= 22 && wh >= 22 {
                let gx = wx + ww - 12;
                let gy = wy + wh - 12;
                rectangle(pixels, width, height, gx, gy, 10, 10, NAVY);
                rectangle(pixels, width, height, gx, gy, 10, 1, LIGHT);
                rectangle(pixels, width, height, gx, gy, 1, 10, LIGHT);
                rectangle(pixels, width, height, gx, gy + 9, 10, 1, DARK);
                rectangle(pixels, width, height, gx + 9, gy, 1, 10, DARK);
                regions.push(HotRegion {
                    rect: Rect::new(f64::from(gx - 2), f64::from(gy - 2), 14.0, 14.0),
                    hit: UiHit::Grip { id: widget.id },
                });
            }
        }
    }
    if editable {
        if snapshot.layout.widgets.is_empty() {
            draw_text(
                pixels,
                width,
                height,
                cx + 8,
                cy + 8,
                1,
                0x00a0_a8b0,
                "ANADE WIDGETS DESDE LA IZQUIERDA",
                cx + cw - 8,
            );
        } else if drawn_widgets == 0 {
            draw_text(
                pixels,
                width,
                height,
                cx + 8,
                cy + 8,
                1,
                0x00a0_a8b0,
                "CAPAS OCULTAS EN ESTE LIENZO",
                cx + cw - 8,
            );
        }
    }
    drawn_widgets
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
        let src_w = i64::from(slot.width);
        let src_h = i64::from(slot.height);
        for row in 0..rh {
            let src_y = (i64::from(row) * src_h / i64::from(rh)).clamp(0, src_h - 1) as u32;
            for column in 0..rw {
                let src_x = (i64::from(column) * src_w / i64::from(rw)).clamp(0, src_w - 1) as u32;
                if let Some(color) = slot.pixel_at(src_x, src_y) {
                    rectangle(pixels, width, height, rx + column, ry + row, 1, 1, color);
                }
            }
        }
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
                    rectangle(pixels, width, height, x, y, 4, 4, 0x0024_2c34);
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
        MOCK_TEXT,
        "SIN SENAL",
    );
    centered_text(
        pixels,
        width,
        height,
        (rx, ry + 6, rw, rh),
        1,
        SHADOW,
        "ESPERANDO CAPTURA",
    );
}

/// Draws the source badge of a monitor in its top-left corner.
fn draw_preview_badge(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    rect: Rect,
    slot: &PreviewSlot,
    mock_enabled: bool,
) {
    let rx = rect.x.round() as i32;
    let ry = rect.y.round() as i32;
    let source = if slot.is_real() {
        PreviewSource::Real
    } else if mock_enabled {
        PreviewSource::Mock
    } else {
        PreviewSource::None
    };
    let label = source.label_es();
    let label_w = text_width(label, 1) + 8;
    rectangle(pixels, width, height, rx + 2, ry + 2, label_w, 11, DARK);
    draw_text(
        pixels,
        width,
        height,
        rx + 6,
        ry + 4,
        1,
        MOCK_TEXT,
        label,
        rx + 2 + label_w - 2,
    );
}

/// One monitor of the dual preview: background, live/mock frame, safe-area
/// overlay, widgets (editable or read-only) and source badge.
#[allow(clippy::too_many_arguments)]
fn paint_monitor(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    snapshot: &UiSnapshot,
    spec: &CanvasSpec,
    screen: Rect,
    editable: bool,
    regions: &mut Vec<HotRegion>,
) {
    let cx = screen.x.round() as i32;
    let cy = screen.y.round() as i32;
    let cw = screen.width.round() as i32;
    let ch = screen.height.round() as i32;
    rectangle(pixels, width, height, cx, cy, cw, ch, CANVAS_BG);
    outline(pixels, width, height, cx, cy, cw, ch, SHADOW);
    let slot = snapshot.preview.slot(spec.id);
    draw_preview_monitor(pixels, width, height, screen, slot, snapshot.mock_enabled);
    paint_canvas_safe_area(pixels, width, height, spec, screen);
    paint_canvas_widgets(
        pixels, width, height, snapshot, spec, screen, editable, regions,
    );
    draw_preview_badge(pixels, width, height, screen, slot, snapshot.mock_enabled);
}

/// Center panel in Rapido: compact single canvas (960x540) or the dual
/// `PREVIA / PROGRAMA 16:9` + auxiliary `9:16` monitors on wider windows.
/// Returns the screen rectangle of the editable canvas.
fn draw_rapido_center(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    layout: &Layout,
    snapshot: &UiSnapshot,
    spec: &CanvasSpec,
    regions: &mut Vec<HotRegion>,
) -> Rect {
    let (px, py, pw, ph) = layout.center_panel;
    bevel(pixels, width, height, px, py, pw, ph, DARK);
    if !layout.wide {
        let available = Rect::new(
            f64::from(px + 8),
            f64::from(py + 8),
            f64::from(pw - 16),
            f64::from(ph - 16),
        );
        let canvas_screen = fit_canvas(spec.width, spec.height, available);
        paint_canvas_frame(pixels, width, height, spec, canvas_screen);
        paint_canvas_widgets(
            pixels,
            width,
            height,
            snapshot,
            spec,
            canvas_screen,
            true,
            regions,
        );
        return canvas_screen;
    }
    let inner_x = px + 8;
    let inner_y = py + 8;
    let inner_w = (pw - 16).max(120);
    let inner_h = (ph - 16).max(80);
    let label_h = 13;
    let gap = 8;
    let portrait_w = ((inner_w * 30) / 100).clamp(120, 320).min(inner_w / 2);
    let landscape_w = (inner_w - portrait_w - gap).max(80);
    let view_y = inner_y + label_h;
    let view_h = (inner_h - label_h).max(40);
    let landscape_canvas = snapshot
        .canvases
        .iter()
        .find(|canvas| canvas.id == CANVAS_LANDSCAPE)
        .cloned()
        .unwrap_or_else(|| CanvasSpec::landscape_1080p(CANVAS_LANDSCAPE));
    let portrait_canvas = snapshot
        .canvases
        .iter()
        .find(|canvas| canvas.id == CANVAS_PORTRAIT)
        .cloned()
        .unwrap_or_else(|| CanvasSpec::portrait_1080x1920(CANVAS_PORTRAIT));
    let landscape_area = Rect::new(
        f64::from(inner_x),
        f64::from(view_y),
        f64::from(landscape_w),
        f64::from(view_h),
    );
    let portrait_area = Rect::new(
        f64::from(inner_x + landscape_w + gap),
        f64::from(view_y),
        f64::from(portrait_w),
        f64::from(view_h),
    );
    let landscape_screen = fit_canvas(
        landscape_canvas.width,
        landscape_canvas.height,
        landscape_area,
    );
    let portrait_screen = fit_canvas(portrait_canvas.width, portrait_canvas.height, portrait_area);
    draw_text(
        pixels,
        width,
        height,
        inner_x + 2,
        inner_y,
        1,
        MOCK_TEXT,
        "PREVIA 16:9",
        inner_x + landscape_w - 2,
    );
    draw_text(
        pixels,
        width,
        height,
        inner_x + landscape_w + gap + 2,
        inner_y,
        1,
        MOCK_TEXT,
        if snapshot.active_canvas == CANVAS_PORTRAIT {
            "PROGRAMA 9:16"
        } else {
            "PREVIA 9:16"
        },
        inner_x + inner_w,
    );
    let landscape_editable = snapshot.active_canvas != CANVAS_PORTRAIT;
    paint_monitor(
        pixels,
        width,
        height,
        snapshot,
        &landscape_canvas,
        landscape_screen,
        landscape_editable,
        regions,
    );
    paint_monitor(
        pixels,
        width,
        height,
        snapshot,
        &portrait_canvas,
        portrait_screen,
        !landscape_editable,
        regions,
    );
    if landscape_editable {
        landscape_screen
    } else {
        portrait_screen
    }
}

/// Node-graph view (mode Nodos): dark canvas with typed ports, orthogonal
/// wires, collapsible subgraph frames, palette/search header, grid snap and
/// bitmap thumbnails on each node.
fn draw_graph_panel(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    layout: &Layout,
    snapshot: &UiSnapshot,
    regions: &mut Vec<HotRegion>,
    graph_nodes: &mut Vec<(u64, i32, i32)>,
) {
    let graph = &snapshot.graph;
    let (gx, gy) = layout.graph_origin;
    let panel_w = layout.graph_panel_w;
    let panel_h = layout.graph_panel_h;
    bevel(
        pixels,
        width,
        height,
        layout.center_panel.0,
        layout.center_panel.1,
        layout.center_panel.2,
        layout.center_panel.3,
        FACE,
    );
    small_button(
        pixels,
        width,
        height,
        layout.graph_preset,
        "PRESET 1 MIN",
        false,
        FACE,
        DARK,
        regions,
        UiHit::GraphPreset,
    );
    // Palette category filters and search field occupy the header row.
    for (category, rect) in layout.graph_cats {
        let active = snapshot.palette_category == category && snapshot.palette_open;
        small_button(
            pixels,
            width,
            height,
            rect,
            category.label_es(),
            active,
            if active { SOFT } else { FACE },
            if active { NAVY } else { DARK },
            regions,
            UiHit::GraphPaletteCategory(category),
        );
    }
    let search = layout.graph_search;
    bevel(
        pixels, width, height, search.0, search.1, search.2, search.3, SOFT,
    );
    let search_text = if snapshot.palette_query.is_empty() {
        "BUSCAR NODO".to_string()
    } else {
        format!("BUSCAR: {}", snapshot.palette_query)
    };
    let search_color = if snapshot.palette_query.is_empty() {
        SHADOW
    } else {
        DARK
    };
    let search_chars = ((search.2 - 10) / 6).max(4) as usize;
    draw_text(
        pixels,
        width,
        height,
        search.0 + 4,
        search.1 + 4,
        1,
        search_color,
        &clip_line(&search_text, search_chars),
        search.0 + search.2 - 2,
    );
    regions.push(HotRegion {
        rect: Rect::new(
            f64::from(search.0),
            f64::from(search.1),
            f64::from(search.2),
            f64::from(search.3),
        ),
        hit: UiHit::GraphSearch,
    });

    rectangle(pixels, width, height, gx, gy, panel_w, panel_h, CANVAS_BG);
    outline(pixels, width, height, gx, gy, panel_w, panel_h, SHADOW);
    // Faint 24px grid so node dragging has a visible reference.
    for grid_y in (gy + 12..gy + panel_h - 2).step_by(24) {
        for grid_x in (gx + 12..gx + panel_w - 2).step_by(24) {
            rectangle(pixels, width, height, grid_x, grid_y, 1, 1, 0x002a_343e);
        }
    }
    // Grid snap toggle in the top-right corner of the canvas; pushed before
    // nodes so a node dragged over it keeps priority.
    small_button(
        pixels,
        width,
        height,
        layout.graph_snap,
        if snapshot.snap_enabled {
            "SNAP SI"
        } else {
            "SNAP NO"
        },
        snapshot.snap_enabled,
        if snapshot.snap_enabled { SOFT } else { FACE },
        DARK,
        regions,
        UiHit::GraphSnap,
    );

    if graph.nodes.is_empty() {
        draw_text(
            pixels,
            width,
            height,
            gx + 10,
            gy + 10,
            1,
            MOCK_TEXT,
            "GRAFO VACIO - PULSA PRESET 1 MIN",
            gx + panel_w - 10,
        );
    } else {
        // Subgraph frames and titles (drawn under wires and nodes).
        for subgraph in &graph.subgraphs {
            let Some((bx, by, bw, bh)) = subgraph_bounds(graph, subgraph.id, panel_w, panel_h)
            else {
                continue;
            };
            let sx = gx + bx;
            let sy = gy + by;
            for (x, y) in dotted_rect(sx, sy, bw, bh) {
                rectangle(pixels, width, height, x, y, 1, 1, 0x0078_8894);
            }
            let title = clip_line(&subgraph.title, ((bw - 28) / 6).max(4) as usize);
            draw_text(
                pixels,
                width,
                height,
                sx + 3,
                sy + 3,
                1,
                MOCK_TEXT,
                &title,
                sx + bw - 22,
            );
        }

        // Wires: orthogonal, colored by the source port type.
        for edge in &graph.edges {
            let (Some(from), Some(to)) = (graph.node(edge.from_node), graph.node(edge.to_node))
            else {
                continue;
            };
            if !node_visible(from, graph) || !node_visible(to, graph) {
                continue;
            }
            let (Some((ox, oy)), Some((ix, iy))) = (
                from.output_port_xy(edge.from_port),
                to.input_port_xy(edge.to_port),
            ) else {
                continue;
            };
            let kind = from
                .outputs()
                .get(usize::from(edge.from_port))
                .map(|spec| spec.kind)
                .unwrap_or(PortKind::Video);
            draw_wire(
                pixels,
                width,
                height,
                gx + ox + 2,
                gy + oy + 2,
                gx + ix + 2,
                gy + iy + 2,
                port_kind_color(kind),
            );
        }

        // Nodes with typed port squares; body hit is pushed before ports so the
        // smaller port targets win the reverse-order hit test.
        for node in &graph.nodes {
            if !node_visible(node, graph) {
                continue;
            }
            let nx = gx + node.x;
            let ny = gy + node.y;
            graph_nodes.push((node.id, node.x, node.y));
            let selected = snapshot.selected_nodes.contains(&node.id)
                || snapshot.selected_node == Some(node.id);
            bevel(pixels, width, height, nx, ny, NODE_WIDTH, NODE_HEIGHT, FACE);
            if selected {
                outline(
                    pixels,
                    width,
                    height,
                    nx - 1,
                    ny - 1,
                    NODE_WIDTH + 2,
                    NODE_HEIGHT + 2,
                    LIGHT,
                );
            }
            let availability = node.availability();
            draw_text(
                pixels,
                width,
                height,
                nx + 7,
                ny + 3,
                1,
                DARK,
                &clip_line(&node.title, 12),
                nx + 80,
            );
            draw_text(
                pixels,
                width,
                height,
                nx + 7,
                ny + 12,
                1,
                SHADOW,
                &clip_line(node_kind_short(node.kind), 12),
                nx + 80,
            );
            let cached = snapshot
                .node_thumbnails
                .iter()
                .find(|(id, _)| *id == node.id)
                .map(|(_, thumbnail)| thumbnail);
            draw_node_thumbnail(
                pixels,
                width,
                height,
                node.kind,
                nx + NODE_WIDTH - 22,
                ny + 2,
                availability,
                cached,
            );
            let (label, color) = match availability {
                NodeAvailability::Live => ("LISTO", GREEN),
                NodeAvailability::Contract => (availability.label_es(), NAVY),
                NodeAvailability::Unavailable => (availability.label_es(), RED),
            };
            // Availability shares the bottom row with the [B]/[M]/[S] controls,
            // so it is clipped before them.
            draw_text(
                pixels,
                width,
                height,
                nx + 7,
                ny + 23,
                1,
                color,
                label,
                nx + 68,
            );
            regions.push(HotRegion {
                rect: Rect::new(
                    f64::from(nx),
                    f64::from(ny),
                    f64::from(NODE_WIDTH),
                    f64::from(NODE_HEIGHT),
                ),
                hit: UiHit::GraphNode(node.id),
            });
            // Bypass / mute / solo: 9x9 beveled toggles on the node's bottom row.
            for (index, (letter, flag, color_on, hit)) in [
                ("B", node.bypass, NAVY, UiHit::NodeBypass(node.id)),
                ("M", node.muted, RED, UiHit::NodeMute(node.id)),
                ("S", node.solo, GREEN, UiHit::NodeSolo(node.id)),
            ]
            .into_iter()
            .enumerate()
            {
                let button_x = nx + 69 + index as i32 * 10;
                small_button(
                    pixels,
                    width,
                    height,
                    (button_x, ny + 21, 9, 9),
                    letter,
                    false,
                    if flag { color_on } else { FACE },
                    if flag { LIGHT } else { DARK },
                    regions,
                    hit,
                );
            }
            for port in 0..u8::try_from(node.inputs().len()).unwrap_or(0) {
                let Some((px, py)) = node.input_port_xy(port) else {
                    continue;
                };
                let kind = node
                    .inputs()
                    .get(usize::from(port))
                    .map(|spec| spec.kind)
                    .unwrap_or(PortKind::Video);
                let sx = gx + px;
                let sy = gy + py;
                rectangle(pixels, width, height, sx, sy, 5, 5, port_kind_color(kind));
                if graph.input_source(node.id, port).is_some() {
                    outline(pixels, width, height, sx - 1, sy - 1, 7, 7, LIGHT);
                }
                regions.push(HotRegion {
                    rect: Rect::new(f64::from(sx - 3), f64::from(sy - 3), 11.0, 11.0),
                    hit: UiHit::GraphPortIn {
                        node: node.id,
                        port,
                    },
                });
            }
            for port in 0..u8::try_from(node.outputs().len()).unwrap_or(0) {
                let Some((px, py)) = node.output_port_xy(port) else {
                    continue;
                };
                let kind = node
                    .outputs()
                    .get(usize::from(port))
                    .map(|spec| spec.kind)
                    .unwrap_or(PortKind::Video);
                let sx = gx + px;
                let sy = gy + py;
                rectangle(pixels, width, height, sx, sy, 5, 5, port_kind_color(kind));
                let pending = snapshot.link_source == Some((node.id, port, true));
                if pending {
                    outline(pixels, width, height, sx - 2, sy - 2, 9, 9, LIGHT);
                }
                regions.push(HotRegion {
                    rect: Rect::new(f64::from(sx - 3), f64::from(sy - 3), 11.0, 11.0),
                    hit: UiHit::GraphPortOut {
                        node: node.id,
                        port,
                    },
                });
            }
        }

        // Collapse/expand buttons sit on top so they stay clickable even if a
        // draggable node overlaps the frame corner.
        for subgraph in &graph.subgraphs {
            let Some((bx, by, bw, _)) = subgraph_bounds(graph, subgraph.id, panel_w, panel_h)
            else {
                continue;
            };
            let bx = bx + bw - 20;
            let rect = (gx + bx, gy + by + 2, 18, 10);
            small_button(
                pixels,
                width,
                height,
                rect,
                if subgraph.collapsed { "[+]" } else { "[-]" },
                false,
                FACE,
                DARK,
                regions,
                UiHit::GraphSubgraph(subgraph.id),
            );
        }
    }

    // Marquee selection box (graph-local pixels) as a high-contrast dotted
    // rectangle; no hit region so it never swallows clicks.
    if let Some((x0, y0, x1, y1)) = snapshot.marquee {
        let min_x = x0.min(x1);
        let max_x = x0.max(x1);
        let min_y = y0.min(y1);
        let max_y = y0.max(y1);
        for (x, y) in dotted_rect(
            gx + min_x,
            gy + min_y,
            (max_x - min_x).max(1),
            (max_y - min_y).max(1),
        ) {
            rectangle(pixels, width, height, x, y, 1, 1, LIGHT);
        }
    }

    // Graph status at the foot of the canvas (no hit region: it must not
    // swallow clicks on the empty canvas).
    let status_color = if snapshot.graph_valid { GREEN } else { RED };
    draw_text(
        pixels,
        width,
        height,
        gx + 6,
        gy + panel_h - 10,
        1,
        status_color,
        &clip_line(&snapshot.graph_status, ((panel_w - 12) / 6).max(8) as usize),
        gx + panel_w - 6,
    );

    // Palette results overlay, drawn last so its rows win hit testing.
    if snapshot.palette_open {
        let rows = snapshot.palette_results.len().min(8);
        let overlay_x = search.0;
        let overlay_y = search.1 + search.3 + 2;
        let overlay_w = search.2;
        let overlay_h = if rows == 0 { 16 } else { rows as i32 * 13 + 4 };
        bevel(
            pixels, width, height, overlay_x, overlay_y, overlay_w, overlay_h, SOFT,
        );
        if rows == 0 {
            draw_text(
                pixels,
                width,
                height,
                overlay_x + 4,
                overlay_y + 4,
                1,
                SHADOW,
                "SIN RESULTADOS",
                overlay_x + overlay_w - 4,
            );
        }
        let row_chars = ((overlay_w - 12) / 6).max(4) as usize;
        for (index, kind) in snapshot.palette_results.iter().take(rows).enumerate() {
            let row_y = overlay_y + 2 + index as i32 * 13;
            let line = format!("{} {}", kind.label_es(), node_type_label_es(*kind));
            draw_text(
                pixels,
                width,
                height,
                overlay_x + 5,
                row_y + 2,
                1,
                DARK,
                &clip_line(&line, row_chars),
                overlay_x + overlay_w - 4,
            );
            regions.push(HotRegion {
                rect: Rect::new(
                    f64::from(overlay_x + 2),
                    f64::from(row_y),
                    f64::from(overlay_w - 4),
                    12.0,
                ),
                hit: UiHit::GraphPaletteAdd(*kind),
            });
        }
    }
}

/// 12x10 bitmap thumbnail drawn on the top-right corner of a graph node,
/// representative of the node kind so the canvas reads at a glance.
#[allow(clippy::too_many_arguments)]
fn draw_node_thumbnail(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    kind: NodeKind,
    x: i32,
    y: i32,
    availability: NodeAvailability,
    cached: Option<&NodeThumbnail>,
) {
    if let Some(thumbnail) = cached {
        let tw = thumbnail.width as i32;
        let th = thumbnail.height as i32;
        for row in 0..th {
            for column in 0..tw {
                rectangle(
                    pixels,
                    width,
                    height,
                    x + column,
                    y + row,
                    1,
                    1,
                    thumbnail
                        .pixel_at(column as u32, row as u32)
                        .unwrap_or_else(|| {
                            thumbnail.pixels
                                [(row as usize) * (thumbnail.width as usize) + column as usize]
                        }),
                );
            }
        }
        return;
    }
    match kind {
        NodeKind::Capture(CaptureNodeKind::AlsaAudio) | NodeKind::Filter(FilterKind::AudioMix) => {
            rectangle(pixels, width, height, x + 1, y + 4, 2, 5, GREEN);
            rectangle(pixels, width, height, x + 5, y + 1, 2, 8, GREEN);
            rectangle(pixels, width, height, x + 9, y + 3, 2, 6, GREEN);
        }
        NodeKind::Capture(_) => {
            rectangle(pixels, width, height, x, y, 12, 10, CANVAS_BG);
            outline(pixels, width, height, x, y, 12, 10, LIGHT);
            rectangle(pixels, width, height, x + 3, y + 3, 6, 4, SHADOW);
        }
        NodeKind::Filter(FilterKind::ColorDitherNoise) => {
            rectangle(pixels, width, height, x, y, 12, 10, DARK);
            for cell_y in 0..5 {
                for cell_x in 0..6 {
                    if (cell_x + cell_y) & 1 == 0 {
                        rectangle(
                            pixels,
                            width,
                            height,
                            x + cell_x * 2,
                            y + cell_y * 2,
                            2,
                            2,
                            LIGHT,
                        );
                    }
                }
            }
        }
        NodeKind::Filter(FilterKind::Lut) => {
            // Ramp of dithered colour cells: dark blue -> cyan -> yellow.
            const RAMP: [u32; 3] = [NAVY, CYAN, YELLOW];
            rectangle(pixels, width, height, x, y, 12, 10, DARK);
            for cell_x in 0..6i32 {
                let color = RAMP[(cell_x / 2) as usize];
                rectangle(pixels, width, height, x + cell_x * 2, y + 1, 2, 8, color);
                if cell_x & 1 == 0 {
                    rectangle(pixels, width, height, x + cell_x * 2, y + 1, 1, 8, DARK);
                }
            }
            outline(pixels, width, height, x, y, 12, 10, LIGHT);
        }
        NodeKind::Filter(FilterKind::ChromaKey) => {
            // Green plate with a keyed-out silhouette (dithered cutout).
            rectangle(pixels, width, height, x, y, 12, 10, GREEN);
            outline(pixels, width, height, x, y, 12, 10, LIGHT);
            rectangle(pixels, width, height, x + 4, y + 3, 4, 5, DARK);
            rectangle(pixels, width, height, x + 5, y + 5, 2, 3, LIGHT);
        }
        NodeKind::Widget(WidgetNodeKind::Camera) => {
            rectangle(pixels, width, height, x, y, 12, 10, CANVAS_BG);
            outline(pixels, width, height, x, y, 12, 10, LIGHT);
            rectangle(pixels, width, height, x + 4, y + 3, 4, 4, RED);
            rectangle(pixels, width, height, x + 5, y + 4, 2, 2, LIGHT);
        }
        NodeKind::Widget(WidgetNodeKind::Chat) => {
            rectangle(pixels, width, height, x + 1, y + 1, 10, 1, MOCK_TEXT);
            rectangle(pixels, width, height, x + 1, y + 4, 8, 1, MOCK_TEXT);
            rectangle(pixels, width, height, x + 1, y + 7, 6, 1, MOCK_TEXT);
        }
        NodeKind::Widget(WidgetNodeKind::Text) => {
            draw_text(
                pixels,
                width,
                height,
                x + 3,
                y + 1,
                1,
                MOCK_TEXT,
                "T",
                x + 12,
            );
        }
        NodeKind::Widget(WidgetNodeKind::Image) => {
            rectangle(pixels, width, height, x, y, 12, 10, CANVAS_BG);
            outline(pixels, width, height, x, y, 12, 10, LIGHT);
            rectangle(pixels, width, height, x + 2, y + 2, 3, 3, SHADOW);
            rectangle(pixels, width, height, x + 6, y + 5, 4, 3, SHADOW);
        }
        NodeKind::Widget(WidgetNodeKind::Alert | WidgetNodeKind::Donation) => {
            rectangle(pixels, width, height, x, y, 12, 10, NAVY);
            outline(pixels, width, height, x, y, 12, 10, LIGHT);
            rectangle(pixels, width, height, x + 5, y + 4, 2, 2, LIGHT);
        }
        NodeKind::Widget(WidgetNodeKind::Metrics) => {
            rectangle(pixels, width, height, x + 1, y + 6, 2, 3, GREEN);
            rectangle(pixels, width, height, x + 5, y + 4, 2, 5, GREEN);
            rectangle(pixels, width, height, x + 9, y + 2, 2, 7, GREEN);
        }
        NodeKind::Output(_) => {
            let color = match availability {
                NodeAvailability::Live => GREEN,
                NodeAvailability::Contract => NAVY,
                NodeAvailability::Unavailable => RED,
            };
            rectangle(pixels, width, height, x + 1, y + 1, 10, 8, color);
            outline(pixels, width, height, x, y, 12, 10, LIGHT);
        }
    }
}

/// Two-word badge for a node kind inside the compact graph box.
fn node_kind_short(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Capture(_) => "CAPTURA",
        NodeKind::Filter(_) => "FILTRO",
        NodeKind::Widget(_) => "WIDGET",
        NodeKind::Output(_) => "SALIDA",
    }
}

/// Representative bitmap content drawn inside widgets while `MOCK SI` is on so
/// offline designs can be judged without a live connection.
#[allow(clippy::too_many_arguments)]
fn draw_mock_preview(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    widget: &Widget,
    wx: i32,
    wy: i32,
    ww: i32,
    wh: i32,
) {
    let max_x = wx + ww - 4;
    let top = wy + 15;
    let line_h = 10;
    match widget.kind {
        WidgetKind::Chat => {
            for (index, line) in [
                "viewer: Hola LiuCast",
                "mod: bienvenidos",
                "supporter: 500 EUR",
                "vip: gran stream",
            ]
            .iter()
            .enumerate()
            {
                let y = top + index as i32 * line_h;
                if y + 7 > wy + wh - 3 {
                    break;
                }
                draw_text(
                    pixels,
                    width,
                    height,
                    wx + 5,
                    y,
                    1,
                    if index % 2 == 0 { DARK } else { MOCK_TEXT },
                    line,
                    max_x,
                );
            }
        }
        WidgetKind::Alert => {
            rectangle(pixels, width, height, wx + 4, top, ww - 8, 16, NAVY);
            draw_text(
                pixels,
                width,
                height,
                wx + 7,
                top + 4,
                1,
                LIGHT,
                "NUEVO SEGUIDOR",
                max_x,
            );
            draw_text(
                pixels,
                width,
                height,
                wx + 5,
                top + 20,
                1,
                DARK,
                "te ha seguido",
                max_x,
            );
        }
        WidgetKind::Donation => {
            rectangle(pixels, width, height, wx + 4, top, ww - 8, 16, GREEN);
            draw_text(
                pixels,
                width,
                height,
                wx + 7,
                top + 4,
                1,
                LIGHT,
                "500 EUR",
                max_x,
            );
            draw_text(
                pixels,
                width,
                height,
                wx + 5,
                top + 20,
                1,
                DARK,
                "supporter",
                max_x,
            );
        }
        WidgetKind::Metrics => {
            draw_text(pixels, width, height, wx + 5, top, 1, DARK, "FPS 60", max_x);
            draw_text(
                pixels,
                width,
                height,
                wx + 5,
                top + line_h,
                1,
                DARK,
                "VIEWS 42",
                max_x,
            );
            rectangle(
                pixels,
                width,
                height,
                wx + 5,
                top + 22,
                (ww - 12).max(0),
                6,
                NAVY,
            );
            rectangle(
                pixels,
                width,
                height,
                wx + 5,
                top + 22,
                ((ww - 12) * 2 / 3).max(0),
                6,
                GREEN,
            );
        }
        WidgetKind::Text => {
            draw_text(
                pixels,
                width,
                height,
                wx + 5,
                top,
                1,
                DARK,
                widget_title(widget),
                max_x,
            );
        }
        WidgetKind::Image => {
            let inner_x = wx + 5;
            let inner_y = top + 2;
            let inner_w = (ww - 10).max(0);
            let inner_h = (wh - 20).max(0);
            if inner_w > 4 && inner_h > 4 {
                outline(
                    pixels, width, height, inner_x, inner_y, inner_w, inner_h, SHADOW,
                );
                let mut step = 0;
                while step < inner_w.min(inner_h) {
                    rectangle(
                        pixels,
                        width,
                        height,
                        inner_x + step,
                        inner_y + step,
                        1,
                        1,
                        LIGHT,
                    );
                    step += 6;
                }
                draw_text(
                    pixels,
                    width,
                    height,
                    inner_x + 3,
                    inner_y + 3,
                    1,
                    MOCK_TEXT,
                    "IMG",
                    inner_x + inner_w,
                );
            }
        }
        WidgetKind::Camera => {
            let inner_x = wx + 5;
            let inner_y = top + 2;
            let inner_w = (ww - 10).max(0);
            let inner_h = (wh - 20).max(0);
            if inner_w > 4 && inner_h > 4 {
                rectangle(
                    pixels, width, height, inner_x, inner_y, inner_w, inner_h, DARK,
                );
                outline(
                    pixels, width, height, inner_x, inner_y, inner_w, inner_h, SHADOW,
                );
                draw_text(
                    pixels,
                    width,
                    height,
                    inner_x + 3,
                    inner_y + 3,
                    1,
                    MOCK_TEXT,
                    "CAM",
                    inner_x + inner_w,
                );
                rectangle(
                    pixels,
                    width,
                    height,
                    inner_x + inner_w - 5,
                    inner_y + 3,
                    3,
                    3,
                    RED,
                );
            }
        }
    }
}

/// Paints the most recent live events (Twitch IRC / YouTube live chat / local
/// TikTok bridge) inside the matching widget. Returns `true` when at least one
/// event for the widget kind was drawn, so the caller can fall back to the mock
/// preview when there is nothing live to show.
#[allow(clippy::too_many_arguments)]
fn draw_live_preview(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    widget: &Widget,
    wx: i32,
    wy: i32,
    ww: i32,
    wh: i32,
    recent: &[liucast_ui_core::RecentEvent],
) -> bool {
    let max_x = wx + ww - 4;
    let top = wy + 15;
    let line_h = 10;
    match widget.kind {
        WidgetKind::Chat => {
            let lines: Vec<&str> = recent
                .iter()
                .filter(|event| event.topic == RecentTopic::Chat)
                .map(|event| event.text.as_str())
                .rev()
                .take(4)
                .collect();
            if lines.is_empty() {
                return false;
            }
            for (index, line) in lines.iter().rev().enumerate() {
                let y = top + index as i32 * line_h;
                if y + 7 > wy + wh - 3 {
                    break;
                }
                draw_text(
                    pixels,
                    width,
                    height,
                    wx + 5,
                    y,
                    1,
                    if index % 2 == 0 { DARK } else { MOCK_TEXT },
                    line,
                    max_x,
                );
            }
            true
        }
        WidgetKind::Alert => {
            let Some(event) = recent
                .iter()
                .rev()
                .find(|event| event.topic == RecentTopic::Alert)
            else {
                return false;
            };
            rectangle(pixels, width, height, wx + 4, top, ww - 8, 16, NAVY);
            let upper = event.text.to_uppercase();
            draw_text(
                pixels,
                width,
                height,
                wx + 7,
                top + 4,
                1,
                LIGHT,
                &upper,
                max_x,
            );
            let author = event.author.as_deref().unwrap_or_default();
            draw_text(
                pixels,
                width,
                height,
                wx + 5,
                top + 20,
                1,
                DARK,
                author,
                max_x,
            );
            true
        }
        WidgetKind::Donation => {
            let Some(event) = recent
                .iter()
                .rev()
                .find(|event| event.topic == RecentTopic::Donation)
            else {
                return false;
            };
            rectangle(pixels, width, height, wx + 4, top, ww - 8, 16, GREEN);
            draw_text(
                pixels,
                width,
                height,
                wx + 7,
                top + 4,
                1,
                LIGHT,
                &event.text.to_uppercase(),
                max_x,
            );
            let author = event.author.as_deref().unwrap_or_default();
            draw_text(
                pixels,
                width,
                height,
                wx + 5,
                top + 20,
                1,
                DARK,
                author,
                max_x,
            );
            true
        }
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_config_modal(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    layout: &Layout,
    snapshot: &UiSnapshot,
    config: &ConfigState,
    regions: &mut Vec<HotRegion>,
) {
    let (mx, my, mw, mh) = layout.modal;
    bevel(pixels, width, height, mx, my, mw, mh, FACE);
    rectangle(pixels, width, height, mx + 2, my + 2, mw - 4, 18, NAVY);
    let title = match config.target {
        ConfigTarget::Widget(id) => format!("CONFIG WIDGET {id}"),
        ConfigTarget::Module(kind) => format!("CONFIG SALIDA {}", module_label(kind)),
    };
    draw_text(
        pixels,
        width,
        height,
        mx + 8,
        my + 7,
        1,
        LIGHT,
        &title,
        mx + mw - 8,
    );
    let content_x = mx + 12;
    let content_right = mx + mw - 12;
    let mut y = my + 30;
    match config.target {
        ConfigTarget::Widget(id) => {
            let widget = snapshot.layout.widget(id);
            let Some(widget) = widget else {
                draw_text(
                    pixels,
                    width,
                    height,
                    content_x,
                    y,
                    1,
                    RED,
                    "widget no encontrado",
                    content_right,
                );
                return;
            };
            draw_text(
                pixels,
                width,
                height,
                content_x,
                y,
                1,
                NAVY,
                "TITULO",
                content_right,
            );
            y += 10;
            let title_text = if widget.config.title.is_empty() {
                "(vacio)"
            } else {
                &widget.config.title
            };
            let mut field = format!(" {} ", title_text);
            if config.text_focus {
                field.push('_');
            }
            rectangle(pixels, width, height, content_x, y, 260, 14, DARK);
            draw_text(
                pixels,
                width,
                height,
                content_x + 4,
                y + 4,
                1,
                MOCK_TEXT,
                &field,
                content_x + 258,
            );
            small_button(
                pixels,
                width,
                height,
                (content_x + 268, y, 76, 14),
                if config.text_focus {
                    "EDITANDO"
                } else {
                    "EDITAR"
                },
                config.text_focus,
                if config.text_focus { GREEN } else { FACE },
                if config.text_focus { LIGHT } else { DARK },
                regions,
                UiHit::ConfigFocusText,
            );
            y += 24;
            draw_text(
                pixels,
                width,
                height,
                content_x,
                y,
                1,
                NAVY,
                "TAMANO",
                content_right,
            );
            small_button(
                pixels,
                width,
                height,
                (content_x + 80, y - 2, 20, 14),
                "-",
                false,
                FACE,
                DARK,
                regions,
                UiHit::ConfigWidgetSize(-1),
            );
            small_button(
                pixels,
                width,
                height,
                (content_x + 104, y - 2, 20, 14),
                "+",
                false,
                FACE,
                DARK,
                regions,
                UiHit::ConfigWidgetSize(1),
            );
            y += 20;
            let opacity = widget_opacity(widget);
            draw_text(
                pixels,
                width,
                height,
                content_x,
                y,
                1,
                NAVY,
                &format!("OPACIDAD {opacity}%"),
                content_right,
            );
            small_button(
                pixels,
                width,
                height,
                (content_x + 120, y - 2, 20, 14),
                "-",
                false,
                FACE,
                DARK,
                regions,
                UiHit::ConfigWidgetOpacity(-10),
            );
            small_button(
                pixels,
                width,
                height,
                (content_x + 144, y - 2, 20, 14),
                "+",
                false,
                FACE,
                DARK,
                regions,
                UiHit::ConfigWidgetOpacity(10),
            );
            y += 20;
            let safe_on = widget
                .placement(snapshot.active_canvas)
                .map(|placement| placement.snap.snap_to_safe_areas)
                .unwrap_or(false);
            small_button(
                pixels,
                width,
                height,
                (content_x, y, 140, 16),
                if safe_on {
                    "ZONA SEGURA SI"
                } else {
                    "ZONA SEGURA NO"
                },
                safe_on,
                if safe_on { GREEN } else { FACE },
                if safe_on { LIGHT } else { DARK },
                regions,
                UiHit::ConfigSafeSnap,
            );
            y += 26;
            draw_text(
                pixels,
                width,
                height,
                content_x,
                y,
                1,
                SHADOW,
                &format!("TIPO {} | ID {}", widget_label(widget.kind), widget.id),
                content_right,
            );
            y += 12;
            draw_text(
                pixels,
                width,
                height,
                content_x,
                y,
                1,
                SHADOW,
                "ESC: CERRAR | EDITAR TEXTO: ESCRIBE Y RETROCESO",
                content_right,
            );
        }
        ConfigTarget::Module(kind) => {
            let draft = snapshot
                .output_drafts
                .iter()
                .find(|(module, _)| *module == kind)
                .map(|(_, draft)| draft.clone());
            let module = snapshot.modules.iter().find(|module| module.kind == kind);
            let Some(draft) = draft else {
                draw_text(
                    pixels,
                    width,
                    height,
                    content_x,
                    y,
                    1,
                    RED,
                    "salida no disponible",
                    content_right,
                );
                return;
            };
            if let Some(module) = module {
                let (state_text, state_color) = module_state_label(module.state);
                draw_text(
                    pixels,
                    width,
                    height,
                    content_x,
                    y,
                    1,
                    state_color,
                    &format!("ESTADO: {state_text}"),
                    content_right,
                );
                y += 10;
                let (line_one, line_two) = wrap_two_lines(&module.detail, 72);
                draw_text(
                    pixels,
                    width,
                    height,
                    content_x,
                    y,
                    1,
                    SHADOW,
                    &line_one,
                    content_right,
                );
                y += 9;
                if !line_two.is_empty() {
                    draw_text(
                        pixels,
                        width,
                        height,
                        content_x,
                        y,
                        1,
                        SHADOW,
                        &line_two,
                        content_right,
                    );
                    y += 9;
                }
                y += 6;
            }
            draw_text(
                pixels,
                width,
                height,
                content_x,
                y,
                1,
                NAVY,
                "INGEST",
                content_right,
            );
            y += 10;
            let mut ingest = draft.ingest.clone();
            if config.text_focus {
                ingest.push('_');
            }
            let ingest_field = format!(" {ingest} ");
            rectangle(pixels, width, height, content_x, y, 340, 14, DARK);
            draw_text(
                pixels,
                width,
                height,
                content_x + 4,
                y + 4,
                1,
                MOCK_TEXT,
                &ingest_field,
                content_x + 338,
            );
            small_button(
                pixels,
                width,
                height,
                (content_x + 348, y, 76, 14),
                if config.text_focus {
                    "EDITANDO"
                } else {
                    "EDITAR"
                },
                config.text_focus,
                if config.text_focus { GREEN } else { FACE },
                if config.text_focus { LIGHT } else { DARK },
                regions,
                UiHit::ConfigFocusText,
            );
            y += 24;
            small_button(
                pixels,
                width,
                height,
                (content_x, y, 120, 16),
                &format!("FORMATO {}", draft.format.label_es()),
                false,
                FACE,
                NAVY,
                regions,
                UiHit::ConfigOutputFormat,
            );
            y += 24;
            draw_text(
                pixels,
                width,
                height,
                content_x,
                y,
                1,
                NAVY,
                &format!("BITRATE {} KBPS", draft.bitrate_kbps),
                content_right,
            );
            small_button(
                pixels,
                width,
                height,
                (content_x + 200, y - 2, 40, 14),
                "-500",
                false,
                FACE,
                DARK,
                regions,
                UiHit::ConfigOutputBitrate(-500),
            );
            small_button(
                pixels,
                width,
                height,
                (content_x + 244, y - 2, 40, 14),
                "+500",
                false,
                FACE,
                DARK,
                regions,
                UiHit::ConfigOutputBitrate(500),
            );
            y += 24;
            draw_text(
                pixels,
                width,
                height,
                content_x,
                y,
                1,
                SHADOW,
                "ESC: CERRAR | FORMATO: 16:9 / 9:16",
                content_right,
            );
        }
    }
    small_button(
        pixels,
        width,
        height,
        (content_right - 96, my + mh - 26, 96, 18),
        "CERRAR",
        false,
        FACE,
        DARK,
        regions,
        UiHit::ConfigClose,
    );
}

fn dotted_rect(x: i32, y: i32, w: i32, h: i32) -> Vec<(i32, i32)> {
    let mut points = Vec::new();
    for offset in (0..w).step_by(4) {
        points.push((x + offset, y));
        points.push((x + offset, y + h - 1));
    }
    for offset in (0..h).step_by(4) {
        points.push((x, y + offset));
        points.push((x + w - 1, y + offset));
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_ui_core::{AudioChannel, ConfigAction, UiCore, UiCoreEvent};

    fn hit_at(rendered: &RenderedUi, hit: UiHit) -> Option<UiHit> {
        let (x, y) =
            center_of_hit(rendered, hit).unwrap_or_else(|| panic!("missing hit region {hit:?}"));
        rendered.hitmap.hit(x, y)
    }

    fn snapshot_with_widget() -> UiSnapshot {
        let mut core = UiCore::default();
        let _ = core.add_widget(WidgetKind::Chat).unwrap();
        UiSnapshot::from_core(&core)
    }

    #[test]
    fn explicit_headless_fallback_can_present_without_a_display() {
        let core = UiCore::default();
        let snapshot = UiSnapshot::from_core(&core);
        let mut backend = NativeBackend::headless();
        backend.present(&snapshot).unwrap();
        assert_eq!(backend.kind(), NativeBackendKind::Headless);
        assert!(backend.fallback_reason().is_none());
        assert_eq!(
            render_snapshot(&snapshot).len(),
            NATIVE_WIDTH * NATIVE_HEIGHT
        );
    }

    #[test]
    fn renderer_draws_text_and_exposes_hit_regions() {
        let snapshot = snapshot_with_widget();
        let rendered = render_ui(&snapshot);
        assert_eq!(rendered.pixels.len(), NATIVE_WIDTH * NATIVE_HEIGHT);
        let title_ink = (8..32)
            .flat_map(|y| (20..280).map(move |x| y * NATIVE_WIDTH + x))
            .filter(|index| rendered.pixels[*index] == 0x0047_d7ea)
            .count();
        assert!(title_ink > 40, "studio title missing");
        for hit in [
            UiHit::Record,
            UiHit::StudioCut,
            UiHit::ToggleDither,
            UiHit::ToggleNoise,
            UiHit::SaveLayout,
            UiHit::AddWidget(WidgetKind::Chat),
            UiHit::SelectModule(UiModuleKind::Twitch),
        ] {
            assert_eq!(hit_at(&rendered, hit), Some(hit));
        }
        assert!(rendered.hitmap.graph_panel.width > 0.0);
        assert!(!rendered
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Emit));
    }

    #[test]
    fn canvas_mapping_scales_window_pixels_to_canvas_pixels() {
        let snapshot = snapshot_with_widget();
        let rendered = render_ui(&snapshot);
        let canvas = rendered.hitmap.canvas_screen;
        assert!(canvas.width > 0.0 && canvas.height > 0.0);
        assert!((canvas.width / canvas.height - 16.0 / 9.0).abs() < 0.02);
        let center_x = (canvas.x + canvas.width / 2.0) as i32;
        let center_y = (canvas.y + canvas.height / 2.0) as i32;
        let (cx, cy) = rendered.hitmap.to_canvas(center_x, center_y).unwrap();
        assert!((cx - 960.0).abs() < 10.0, "cx={cx}");
        assert!((cy - 540.0).abs() < 10.0, "cy={cy}");
        let (edge_x, edge_y) = rendered.hitmap.to_canvas(0, 0).unwrap();
        assert_eq!((edge_x, edge_y), (0.0, 0.0));
    }

    #[test]
    fn portrait_canvas_and_selection_draw_grip_region() {
        let mut core = UiCore::default();
        let id = core.add_widget(WidgetKind::Camera).unwrap();
        core.apply(UiCoreEvent::SelectCanvas(2)).unwrap();
        let snapshot = UiSnapshot::from_core(&core);
        let rendered = render_ui(&snapshot);
        let canvas = rendered.hitmap.canvas_screen;
        assert!(canvas.width > 0.0 && canvas.height > 0.0);
        assert!((canvas.width / canvas.height - 9.0 / 16.0).abs() < 0.02);
        // The selected widget exposes a resize grip at its bottom-right corner.
        let grip = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::Grip { id });
        assert!(grip.is_some(), "missing resize grip for selected widget");
    }

    #[test]
    fn module_cards_never_truncate_and_expose_cfg_and_toggle_only_when_live() {
        let rendered = render_ui(&UiSnapshot::from_core(&UiCore::default()));
        // Twitch card (first) sits at MODULE_X,MODULE_Y: the compact CFG button
        // lives at its top-right corner, the ON/OFF toggle only on Live modules
        // and the card body selects the module.
        assert_eq!(
            hit_at(&rendered, UiHit::ModuleConfig(UiModuleKind::Twitch)),
            Some(UiHit::ModuleConfig(UiModuleKind::Twitch))
        );
        assert_eq!(
            hit_at(&rendered, UiHit::ModuleToggle(UiModuleKind::Twitch)),
            Some(UiHit::ModuleToggle(UiModuleKind::Twitch))
        );
        assert_eq!(
            hit_at(&rendered, UiHit::SelectModule(UiModuleKind::Twitch)),
            Some(UiHit::SelectModule(UiModuleKind::Twitch))
        );
        // SRT card (fifth) is Contract: no toggle (its body selects instead)
        // and CFG is still reachable.
        assert_eq!(
            hit_at(&rendered, UiHit::SelectModule(UiModuleKind::Srt)),
            Some(UiHit::SelectModule(UiModuleKind::Srt))
        );
        assert_eq!(
            hit_at(&rendered, UiHit::ModuleConfig(UiModuleKind::Srt)),
            Some(UiHit::ModuleConfig(UiModuleKind::Srt))
        );
        // The CFG button sits above the card, so it wins over SelectModule.
        assert_eq!(
            rendered
                .hitmap
                .regions
                .iter()
                .filter(|region| matches!(region.hit, UiHit::ModuleToggle(_)))
                .count(),
            3,
            "only the three Live modules expose the ON/OFF toggle"
        );
    }

    #[test]
    fn sidebar_keeps_scenes_sources_and_add_actions_hittable_without_tabs() {
        let mut core = UiCore::default();
        let first = core.add_widget(WidgetKind::Chat).unwrap();
        let second = core.add_widget(WidgetKind::Alert).unwrap();
        core.apply(UiCoreEvent::SelectLeftTab(LeftTab::Add))
            .unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        // Legacy tab state no longer hides either list.
        assert_eq!(
            hit_at(&rendered, UiHit::AddWidget(WidgetKind::Chat)),
            Some(UiHit::AddWidget(WidgetKind::Chat))
        );
        assert_eq!(
            rendered
                .hitmap
                .regions
                .iter()
                .filter(|region| region.hit == UiHit::SceneAdd)
                .count(),
            1
        );
        assert_eq!(hit_at(&rendered, UiHit::Scene(1)), Some(UiHit::Scene(1)));

        core.apply(UiCoreEvent::SelectLeftTab(LeftTab::Layers))
            .unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        // Top row shows the highest z widget (the last added, `second`).
        assert_eq!(
            hit_at(&rendered, UiHit::LayerUp(second)),
            Some(UiHit::LayerUp(second))
        );
        assert_eq!(
            hit_at(&rendered, UiHit::LayerDown(second)),
            Some(UiHit::LayerDown(second))
        );
        assert_eq!(
            hit_at(&rendered, UiHit::LayerVisible(second)),
            Some(UiHit::LayerVisible(second))
        );
        assert_eq!(
            hit_at(&rendered, UiHit::LayerLock(second)),
            Some(UiHit::LayerLock(second))
        );
        assert_eq!(
            hit_at(&rendered, UiHit::Widget { id: second }),
            Some(UiHit::Widget { id: second })
        );

        core.apply(UiCoreEvent::SelectLeftTab(LeftTab::Scenes))
            .unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        assert_eq!(
            hit_at(&rendered, UiHit::Scene(1)),
            Some(UiHit::Scene(1)),
            "scene row should be selectable"
        );
        assert_eq!(
            rendered
                .hitmap
                .regions
                .iter()
                .filter(|region| matches!(region.hit, UiHit::Widget { .. }))
                .count(),
            4,
            "both sidebar rows and canvas widgets remain selectable"
        );
        let _ = first;
    }

    #[test]
    fn mock_previews_paint_inside_widgets_only_when_mock_is_enabled() {
        let mut core = UiCore::default();
        let id = core.add_widget(WidgetKind::Chat).unwrap();
        let plain = render_ui(&UiSnapshot::from_core(&core));
        core.apply(UiCoreEvent::SetMock(true)).unwrap();
        let mock = render_ui(&UiSnapshot::from_core(&core));
        let widget = mock
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::Widget { id } && region.rect.height > 13.0)
            .unwrap();
        let mut plain_lit = 0usize;
        let mut mock_lit = 0usize;
        for x in 0..NATIVE_WIDTH {
            for y in 0..NATIVE_HEIGHT {
                let fx = x as f64;
                let fy = y as f64;
                if fx >= widget.rect.x + 4.0
                    && fx < widget.rect.x + widget.rect.width - 4.0
                    && fy >= widget.rect.y + 14.0
                    && fy < widget.rect.y + widget.rect.height - 4.0
                {
                    let offset = y * NATIVE_WIDTH + x;
                    if plain.pixels[offset] != mock.pixels[offset] {
                        plain_lit += 1;
                    }
                    if mock.pixels[offset] != FACE && mock.pixels[offset] != SOFT {
                        mock_lit += 1;
                    }
                }
            }
        }
        assert!(plain_lit > 40, "mock preview did not change pixels");
        assert!(mock_lit > 40, "mock preview drew no content");
    }

    #[test]
    fn dither_and_noise_toggles_are_visible_and_independent() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetNoise(false)).unwrap();
        let dither_only = render_ui(&UiSnapshot::from_core(&core));
        core.apply(UiCoreEvent::SetDither(false)).unwrap();
        let flat = render_ui(&UiSnapshot::from_core(&core));
        core.apply(UiCoreEvent::SetNoise(true)).unwrap();
        let noise_only = render_ui(&UiSnapshot::from_core(&core));
        let sample = |pixels: &[u32]| -> usize {
            (100..400)
                .flat_map(|x| (100..400).map(move |y| y * NATIVE_WIDTH + x))
                .filter(|offset| *offset < pixels.len())
                .filter(|offset| pixels[*offset] != FACE)
                .count()
        };
        assert!(sample(&dither_only.pixels) > sample(&flat.pixels));
        assert!(sample(&noise_only.pixels) > sample(&flat.pixels));
        assert_ne!(dither_only.pixels, noise_only.pixels);
    }

    #[test]
    fn bottom_bar_reports_active_output_count_and_mixer_controls() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::ToggleMute(AudioChannel::Mic))
            .unwrap();
        core.apply(UiCoreEvent::SetAudioLevel {
            channel: AudioChannel::Mic,
            level: 0.9,
        })
        .unwrap();
        let snapshot = UiSnapshot::from_core(&core);
        assert_eq!(snapshot.active_outputs, 0);
        assert!(snapshot.mic_muted);
        assert!(!snapshot.system_muted);
        assert_eq!(snapshot.master_level, 0.0, "muted mic must silence master");
        let rendered = render_ui(&snapshot);
        let center = |hit: UiHit| -> (i32, i32) {
            let region = rendered
                .hitmap
                .regions
                .iter()
                .find(|region| region.hit == hit)
                .unwrap_or_else(|| panic!("missing mixer region for {hit:?}"));
            (
                (region.rect.x + region.rect.width / 2.0) as i32,
                (region.rect.y + region.rect.height / 2.0) as i32,
            )
        };
        // Mixer lives on the left half of the bottom bar with three rows.
        for hit_kind in [
            UiHit::MuteMic,
            UiHit::MuteMaster,
            UiHit::Solo(AudioChannel::Mic),
            UiHit::Solo(AudioChannel::Master),
            UiHit::GainDown(AudioChannel::Mic),
            UiHit::GainUp(AudioChannel::Mic),
            UiHit::GainDown(AudioChannel::Master),
            UiHit::GainUp(AudioChannel::Master),
        ] {
            let (x, y) = center(hit_kind);
            assert_eq!(
                rendered.hitmap.hit(x, y),
                Some(hit_kind),
                "region {hit_kind:?} unreachable"
            );
            assert!(
                x < 232,
                "mixer control {hit_kind:?} must stay left of telemetry"
            );
        }
        for hit in [
            UiHit::MuteSystem,
            UiHit::Solo(AudioChannel::System),
            UiHit::GainDown(AudioChannel::System),
            UiHit::GainUp(AudioChannel::System),
        ] {
            assert!(
                !rendered
                    .hitmap
                    .regions
                    .iter()
                    .any(|region| region.hit == hit),
                "unimplemented system loopback must not expose controls"
            );
        }
        // The status text must carry the numeric count, never a raw `false`.
        let status = rendered_status_line(&snapshot);
        assert!(status.contains("ACTIVAS"), "status was {status:?}");
        assert!(!status.contains("false"), "raw boolean leaked: {status}");
        assert!(status.contains("CPU "), "status was {status:?}");
        assert!(status.contains("GPU "), "status was {status:?}");
        assert!(status.contains("BITRATE "), "status was {status:?}");
    }

    #[test]
    fn mixer_meters_reflect_real_levels_and_telemetry_reports_memory() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetAudioLevel {
            channel: AudioChannel::Mic,
            level: 0.0,
        })
        .unwrap();
        let quiet = UiSnapshot::from_core(&core);
        let quiet_pixels = render_ui(&quiet).pixels;
        core.apply(UiCoreEvent::SetAudioLevel {
            channel: AudioChannel::Mic,
            level: 0.9,
        })
        .unwrap();
        let loud = UiSnapshot::from_core(&core);
        assert!((loud.mic_level - 0.9).abs() < 1e-6);
        assert!((loud.master_level - 0.9).abs() < 1e-6);
        let loud_pixels = render_ui(&loud).pixels;
        let green_count = |pixels: &[u32], y_start: i32| -> usize {
            (76..108)
                .flat_map(|x| {
                    (y_start..y_start + 13).map(move |y| y as usize * NATIVE_WIDTH + x as usize)
                })
                .filter(|offset| *offset < pixels.len())
                .filter(|offset| pixels[*offset] == GREEN)
                .count()
        };
        // Row 0 is MIC at MIXER row 0 (y=456): a loud level lights more
        // green segments than silence.
        assert!(
            green_count(&loud_pixels, 456) > green_count(&quiet_pixels, 456),
            "meter bars did not follow the measured level"
        );
        // Telemetry line reports RSS and VRAM, using `--` when absent.
        core.set_system_telemetry(Some(24_576), Some(1_073_741_824), Some(8_589_934_592));
        let snapshot = UiSnapshot::from_core(&core);
        assert_eq!(snapshot.rss_kb, Some(24_576));
        assert_eq!(snapshot.vram_used_bytes, Some(1_073_741_824));
        assert_eq!(snapshot.vram_total_bytes, Some(8_589_934_592));
        let memory = telemetry_memory_line(&snapshot);
        assert!(memory.contains("RSS 24MB"), "{memory}");
        assert!(memory.contains("VRAM 1024/8192MB"), "{memory}");
        let empty = telemetry_memory_line(&UiSnapshot::from_core(&UiCore::default()));
        assert!(empty.contains("RSS --"), "{empty}");
        assert!(empty.contains("VRAM --"), "{empty}");
    }

    #[test]
    fn telemetry_line_uses_live_local_metrics_while_recording() {
        use liucast_ui_core::RecordingMetrics;
        let mut core = UiCore::default();
        // Idle: FPS and BITRATE are `--`/0, never invented.
        let idle = telemetry_line(&UiSnapshot::from_core(&core));
        assert!(idle.contains("FPS --"), "{idle}");
        assert!(idle.contains("BITRATE 0 KBPS"), "{idle}");
        core.apply(UiCoreEvent::StartRecording).unwrap();
        core.set_recording_metrics(RecordingMetrics {
            fps: 30.0,
            bytes_written: 3_000_000,
            packets_dropped: 4,
            bitrate_bps: 6_100_000,
            encoder: "VAAPI",
        });
        let live = telemetry_line(&UiSnapshot::from_core(&core));
        assert!(live.contains("ENC VAAPI"), "{live}");
        assert!(live.contains("FPS 30"), "{live}");
        assert!(live.contains("DROPS 4"), "{live}");
        assert!(live.contains("BITRATE 6100 KBPS"), "{live}");
        // Stopping recording clears the live sample so a stale FPS never stays.
        core.apply(UiCoreEvent::StopRecording).unwrap();
        let stopped = telemetry_line(&UiSnapshot::from_core(&core));
        assert!(stopped.contains("FPS --"), "{stopped}");
        assert!(stopped.contains("DROPS 0"), "{stopped}");
    }

    #[test]
    fn module_detail_wraps_at_word_boundaries_without_cutting_words() {
        let lines = wrap_words("emision real no validada", 10, 3);
        assert_eq!(
            lines,
            vec![
                "emision".to_string(),
                "real no".to_string(),
                "validada".to_string()
            ]
        );
        let long = wrap_words(
            "OAuth + RTMP/RTMPS + chat IRC (WSS/TLS 1.3; solo pruebas simuladas); emision real no validada",
            20,
            3,
        );
        assert_eq!(long.len(), 3);
        assert!(long.iter().all(|line| line.chars().count() <= 20));
        assert!(long.last().is_some_and(|line| line.ends_with('.')));
        let short = wrap_words("TWITCH", 20, 3);
        assert_eq!(short, vec!["TWITCH".to_string()]);
    }

    /// Re-renders the compact telemetry string the right half of the bottom bar
    /// draws so tests can assert on text instead of decoding glyph pixels.
    fn rendered_status_line(snapshot: &UiSnapshot) -> String {
        telemetry_line(snapshot)
    }

    #[test]
    fn config_modal_blocks_base_hits_and_exposes_actions() {
        let mut core = UiCore::default();
        let id = core.add_widget(WidgetKind::Text).unwrap();
        core.apply(UiCoreEvent::OpenConfigWidget(id)).unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        // Inside the modal, clicking the title bar/background exposes no
        // underlying UI hit; only explicit config actions are reachable.
        assert_eq!(
            rendered.hitmap.hit(MODAL_RECT.0 + 20, MODAL_RECT.1 + 4),
            None
        );
        assert_eq!(
            hit_at(&rendered, UiHit::ConfigClose),
            Some(UiHit::ConfigClose)
        );
        // The last pushed regions are the modal ones (drawn on top).
        assert!(rendered
            .hitmap
            .regions
            .last()
            .is_some_and(|region| region.hit == UiHit::ConfigClose));

        core.apply(UiCoreEvent::Config(ConfigAction::Close))
            .unwrap();
        core.apply(UiCoreEvent::OpenConfigModule(UiModuleKind::Twitch))
            .unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        let format_region = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::ConfigOutputFormat)
            .expect("format toggle in module modal");
        assert_eq!(
            rendered.hitmap.hit(
                (format_region.rect.x + format_region.rect.width / 2.0) as i32,
                (format_region.rect.y + format_region.rect.height / 2.0) as i32
            ),
            Some(UiHit::ConfigOutputFormat)
        );
    }

    #[test]
    fn view_mode_buttons_switch_and_graph_view_exposes_typed_ports() {
        let core = UiCore::default();
        assert_eq!(core.snapshot().view_mode, ViewMode::Nodos);
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        assert!(rendered.hitmap.graph_panel.width > 0.0);
        assert!(!rendered
            .hitmap
            .regions
            .iter()
            .any(|r| matches!(r.hit, UiHit::ViewMode(_))));
        for hit in [
            UiHit::StudioCut,
            UiHit::GraphPreset,
            UiHit::GraphNode(1),
            UiHit::GraphPortOut { node: 1, port: 0 },
            UiHit::GraphPortIn { node: 4, port: 0 },
        ] {
            assert_eq!(hit_at(&rendered, hit), Some(hit));
        }
    }

    #[test]
    fn graph_drag_moves_nodes_within_the_panel_clamp() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        let snapshot = UiSnapshot::from_core(&core);
        let rendered = render_ui(&snapshot);
        let region = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::GraphNode(1))
            .expect("node 1");
        let (nx, ny) = ((region.rect.x + 10.0) as i32, (region.rect.y + 10.0) as i32);
        let mut interaction = super::interaction::Interaction::new();
        let mut events = std::collections::VecDeque::new();
        interaction.pointer_down(&rendered.hitmap, nx, ny, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::SelectNode(1)));
        events.clear();
        interaction.pointer_move(&rendered.hitmap, nx + 30, ny + 12, &mut events);
        let moved = events
            .iter()
            .find_map(|event| match event {
                UiEvent::MoveNode { node, x, y } if *node == 1 => Some((*x, *y)),
                _ => None,
            })
            .expect("node move event");
        assert!(moved.0 > 8 && moved.1 > 24, "moved was {moved:?}");
        events.clear();
        interaction.pointer_up(&mut events);
        assert!(events.is_empty(), "drag-node release emits nothing");
    }

    #[test]
    fn graph_node_bypass_mute_solo_buttons_emit_toggles_and_keep_ports_free() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        let center = |hit: UiHit| {
            rendered
                .hitmap
                .regions
                .iter()
                .find(|region| region.hit == hit)
                .map(|region| {
                    (
                        (region.rect.x + region.rect.width / 2.0) as i32,
                        (region.rect.y + region.rect.height / 2.0) as i32,
                    )
                })
        };
        let mut interaction = super::interaction::Interaction::new();
        let mut events = std::collections::VecDeque::new();
        for (hit, event) in [
            (UiHit::NodeBypass(1), UiEvent::ToggleNodeBypass(1)),
            (UiHit::NodeMute(1), UiEvent::ToggleNodeMute(1)),
            (UiHit::NodeSolo(1), UiEvent::ToggleNodeSolo(1)),
        ] {
            let (bx, by) = center(hit).expect("flag button hit");
            assert_eq!(rendered.hitmap.hit(bx, by), Some(hit));
            interaction.pointer_down(&rendered.hitmap, bx, by, &mut events);
            // Only the flag event fires (no SelectNode/drag on the same click).
            assert_eq!(events.pop_front(), Some(event));
            assert!(events.is_empty(), "{hit:?} emitted extra events");
        }
        // The output port of node 1 must remain hittable next to the buttons.
        assert_eq!(
            hit_at(&rendered, UiHit::GraphPortOut { node: 1, port: 0 }),
            Some(UiHit::GraphPortOut { node: 1, port: 0 })
        );
        // Active flags paint with NAVY/RED/GREEN, inactive ones stay FACE.
        let mut toggled = UiCore::default();
        toggled
            .apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        for event in [
            UiCoreEvent::ToggleNodeBypass(1),
            UiCoreEvent::ToggleNodeMute(1),
            UiCoreEvent::ToggleNodeSolo(1),
        ] {
            toggled.apply(event).unwrap();
        }
        let rendered = render_ui(&UiSnapshot::from_core(&toggled));
        let counts = |hit: UiHit, color: u32| -> usize {
            let region = rendered
                .hitmap
                .regions
                .iter()
                .find(|region| region.hit == hit)
                .expect("button region");
            let x0 = region.rect.x as usize;
            let y0 = region.rect.y as usize;
            let x1 = (region.rect.x + region.rect.width) as usize;
            let y1 = (region.rect.y + region.rect.height) as usize;
            (y0..y1)
                .flat_map(|y| (x0..x1).map(move |x| y * NATIVE_WIDTH + x))
                .filter(|offset| rendered.pixels[*offset] == color)
                .count()
        };
        assert!(counts(UiHit::NodeBypass(1), NAVY) > 10);
        assert!(counts(UiHit::NodeMute(1), RED) > 10);
        assert!(counts(UiHit::NodeSolo(1), GREEN) > 10);
    }

    #[test]
    fn graph_links_toggle_subgraphs_and_preset_are_hittable() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        let snapshot = UiSnapshot::from_core(&core);
        let rendered = render_ui(&snapshot);
        let region = |hit: UiHit| {
            rendered
                .hitmap
                .regions
                .iter()
                .find(|region| region.hit == hit)
                .map(|region| {
                    (
                        (region.rect.x + region.rect.width / 2.0) as i32,
                        (region.rect.y + region.rect.height / 2.0) as i32,
                    )
                })
        };
        let mut interaction = super::interaction::Interaction::new();
        let mut events = std::collections::VecDeque::new();
        let (ox, oy) = region(UiHit::GraphPortOut { node: 5, port: 0 }).expect("output port");
        interaction.pointer_down(&rendered.hitmap, ox, oy, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::BeginLink {
                node: 5,
                port: 0,
                out: true
            })
        );
        let (ix, iy) = region(UiHit::GraphPortIn { node: 4, port: 2 }).expect("input port");
        interaction.pointer_down(&rendered.hitmap, ix, iy, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::CompleteLink {
                node: 4,
                port: 2,
                out: false
            })
        );
        let (sx, sy) = region(UiHit::GraphSubgraph(2)).expect("subgraph button");
        interaction.pointer_down(&rendered.hitmap, sx, sy, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::ToggleSubgraph(2)));
        let (px, py) = region(UiHit::GraphPreset).expect("preset button");
        interaction.pointer_down(&rendered.hitmap, px, py, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::ApplyGraphPreset));
    }

    #[test]
    fn graph_view_paints_typed_ports_wires_and_subgraph_frames() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        let panel = rendered.hitmap.graph_panel;
        assert!(panel.width > 0.0 && panel.height > 0.0);
        let count_color = |color: u32| -> usize {
            let x0 = panel.x as usize;
            let y0 = panel.y as usize;
            let x1 = (panel.x + panel.width) as usize;
            let y1 = (panel.y + panel.height) as usize;
            (y0..y1)
                .flat_map(|y| (x0..x1).map(move |x| y * NATIVE_WIDTH + x))
                .filter(|offset| rendered.pixels[*offset] == color)
                .count()
        };
        // Graph canvas background, node faces, wire colors and port squares.
        assert!(count_color(CANVAS_BG) > 5000, "graph canvas not painted");
        assert!(count_color(FACE) > 500, "node boxes not painted");
        assert!(
            count_color(PORT_VIDEO_COLOR) > 20,
            "video ports/wires missing"
        );
        assert!(
            count_color(PORT_AUDIO_COLOR) > 10,
            "audio ports/wires missing"
        );
        assert!(
            count_color(PORT_WIDGET_COLOR) > 5,
            "widget ports/wires missing"
        );
        assert!(
            count_color(PORT_CONTROL_COLOR) > 5,
            "control ports/wires missing"
        );
    }

    #[test]
    fn emit_start_is_disabled_until_av_bridge_exists_but_stop_is_available() {
        let mut core = UiCore::default();
        let plain = render_ui(&UiSnapshot::from_core(&core));
        assert!(!plain
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Emit));
        assert_eq!(UiSnapshot::from_core(&UiCore::default()).active_outputs, 0);
        core.apply(UiCoreEvent::ToggleModule(UiModuleKind::Twitch))
            .unwrap();
        let configured = render_ui(&UiSnapshot::from_core(&core));
        assert!(!configured
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Emit));
        assert_eq!(
            UiSnapshot::from_core(&core).active_outputs,
            0,
            "configured output is not an active network session"
        );
        let mut active = UiSnapshot::from_core(&core);
        active.streaming = true;
        assert_eq!(hit_at(&render_ui(&active), UiHit::Emit), Some(UiHit::Emit));
    }

    fn graph_snapshot() -> UiSnapshot {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        UiSnapshot::from_core(&core)
    }

    #[test]
    fn graph_palette_category_search_overlay_and_snap_are_hittable() {
        let snapshot = graph_snapshot();
        let rendered = render_ui(&snapshot);

        // Four category filters and the search box live in the graph header.
        for (category, _) in GRAPH_CAT_BUTTONS {
            assert_eq!(
                hit_at(&rendered, UiHit::GraphPaletteCategory(category)),
                Some(UiHit::GraphPaletteCategory(category))
            );
        }
        assert_eq!(
            hit_at(&rendered, UiHit::GraphSearch),
            Some(UiHit::GraphSearch)
        );
        assert_eq!(hit_at(&rendered, UiHit::GraphSnap), Some(UiHit::GraphSnap));
        // Palette closed: no result rows are exposed.
        assert!(!rendered
            .hitmap
            .regions
            .iter()
            .any(|region| matches!(region.hit, UiHit::GraphPaletteAdd(_))));

        // Open the palette with a Widget query: result rows overlay the canvas
        // and the CHAT result becomes a clickable add target.
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        core.apply(UiCoreEvent::SetPaletteCategory(PaletteCategory::Widget))
            .unwrap();
        for ch in "chat".chars() {
            core.apply(UiCoreEvent::PaletteChar(ch)).unwrap();
        }
        let snap = UiSnapshot::from_core(&core);
        assert!(snap.palette_open);
        let rendered = render_ui(&snap);
        let chat = NodeKind::Widget(WidgetNodeKind::Chat);
        assert_eq!(
            hit_at(&rendered, UiHit::GraphPaletteAdd(chat)),
            Some(UiHit::GraphPaletteAdd(chat))
        );
    }

    #[test]
    fn graph_marquee_selection_renders_high_contrast_outlines() {
        let mut snapshot = graph_snapshot();
        let panel = render_ui(&snapshot).hitmap.graph_panel;
        let start_y = 110.min(panel.height as i32 - 70);
        snapshot.marquee = Some((150, start_y, 190, start_y + 60));
        let rendered = render_ui(&snapshot);
        // Dotted rectangle perimeter starts at the origin and bottom-left.
        let x = rendered.hitmap.graph_panel.x as i32 + 150;
        let y = rendered.hitmap.graph_panel.y as i32 + start_y;
        assert_eq!(
            rendered.pixels[y as usize * NATIVE_WIDTH + x as usize],
            LIGHT
        );
        assert_eq!(
            rendered.pixels[(y + 59) as usize * NATIVE_WIDTH + x as usize],
            LIGHT
        );
        // The marquee never creates a hit region that swallows canvas clicks.
        assert!(rendered
            .hitmap
            .regions
            .iter()
            .all(|region| !matches!(region.hit, UiHit::GraphPaletteAdd(_))));

        // Multi-selected nodes paint a LIGHT outline around their box.
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        core.apply(UiCoreEvent::ToggleNodeSelection(1)).unwrap();
        core.apply(UiCoreEvent::ToggleNodeSelection(3)).unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        for id in [1u64, 3u64] {
            let region = rendered
                .hitmap
                .regions
                .iter()
                .find(|region| region.hit == UiHit::GraphNode(id))
                .expect("node region");
            let x0 = region.rect.x as usize - 1;
            let y0 = region.rect.y as usize - 1;
            assert_eq!(rendered.pixels[y0 * NATIVE_WIDTH + x0], LIGHT);
        }
    }

    #[test]
    fn graph_nodes_paint_bitmap_thumbnails() {
        let snapshot = graph_snapshot();
        let rendered = render_ui(&snapshot);
        // Node 1 (PANTALLA) thumbnail: 12x10 box at the top-right corner.
        let region = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::GraphNode(1))
            .expect("node 1");
        let tx0 = (region.rect.x + region.rect.width - 22.0) as usize;
        let ty0 = (region.rect.y + 2.0) as usize;
        let thumb_pixels = || {
            (ty0..ty0 + 10)
                .flat_map(|y| (tx0..tx0 + 12).map(move |x| y * NATIVE_WIDTH + x))
                .map(|offset| rendered.pixels[offset])
        };
        // Capture thumbnail: dark canvas, LIGHT frame and SHADOW detail.
        assert!(thumb_pixels().filter(|pixel| *pixel == CANVAS_BG).count() > 40);
        assert!(thumb_pixels().filter(|pixel| *pixel == LIGHT).count() > 20);
        // Node 2 (MIC ALSA) thumbnail paints green audio bars.
        let region = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::GraphNode(2))
            .expect("node 2");
        let ax0 = (region.rect.x + region.rect.width - 22.0) as usize;
        let ay0 = (region.rect.y + 2.0) as usize;
        let green = (ay0..ay0 + 10)
            .flat_map(|y| (ax0..ax0 + 12).map(move |x| y * NATIVE_WIDTH + x))
            .filter(|offset| rendered.pixels[*offset] == GREEN)
            .count();
        assert!(green > 15, "audio bars missing ({green})");
    }

    #[test]
    fn inspector_shows_only_relevant_controls_for_the_selected_node() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        let inspector_hits = |rendered: &RenderedUi| -> Vec<UiHit> {
            rendered
                .hitmap
                .regions
                .iter()
                .filter(|region| {
                    matches!(
                        region.hit,
                        UiHit::InspectorDec(_)
                            | UiHit::InspectorInc(_)
                            | UiHit::InspectorToggle(_)
                            | UiHit::InspectorFocus(_)
                    )
                })
                .map(|region| region.hit)
                .collect()
        };
        // No selection -> modules panel, no inspector regions.
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        assert!(inspector_hits(&rendered).is_empty());
        assert_eq!(
            hit_at(&rendered, UiHit::ModuleConfig(UiModuleKind::Twitch)),
            Some(UiHit::ModuleConfig(UiModuleKind::Twitch))
        );

        // MIC ALSA (2): gain +/- and mute only.
        core.apply(UiCoreEvent::SelectNode(2)).unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        let hits = inspector_hits(&rendered);
        assert!(hits.contains(&UiHit::InspectorDec(InspectorControl::Gain)));
        assert!(hits.contains(&UiHit::InspectorInc(InspectorControl::Gain)));
        assert!(hits.contains(&UiHit::InspectorToggle(InspectorControl::Mute)));
        assert!(!hits.contains(&UiHit::InspectorToggle(InspectorControl::Mock)));
        assert!(!hits
            .iter()
            .any(|hit| matches!(hit, UiHit::InspectorFocus(_))));
        // The inspector replaces the module cards in the right panel.
        assert!(!rendered
            .hitmap
            .regions
            .iter()
            .any(|r| r.hit == UiHit::ModuleConfig(UiModuleKind::Twitch)));

        // GRABAR MKV (4): ingest field plus a GREEN local state row.
        core.apply(UiCoreEvent::SelectNode(4)).unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        let hits = inspector_hits(&rendered);
        assert_eq!(hits, vec![UiHit::InspectorFocus(InspectorControl::Ingest)]);
        let inspector = UiSnapshot::from_core(&core).node_inspector.unwrap();
        assert_eq!(inspector.state_label.as_deref(), Some("LOCAL (LISTO)"));
        core.apply(UiCoreEvent::SelectNode(6)).unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        assert_eq!(
            hit_at(&rendered, UiHit::InspectorFocus(InspectorControl::Ingest)),
            Some(UiHit::InspectorFocus(InspectorControl::Ingest))
        );
        assert_eq!(
            UiSnapshot::from_core(&core)
                .node_inspector
                .unwrap()
                .state_label
                .as_deref(),
            Some("CONTRATO")
        );

        // TEXTO (5): mock toggle and text field.
        core.apply(UiCoreEvent::SelectNode(5)).unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        let hits = inspector_hits(&rendered);
        assert!(hits.contains(&UiHit::InspectorToggle(InspectorControl::Mock)));
        assert!(hits.contains(&UiHit::InspectorFocus(InspectorControl::Text)));

        // PANTALLA (1): no controls, but the panel still renders its header.
        core.apply(UiCoreEvent::SelectNode(1)).unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        assert!(inspector_hits(&rendered).is_empty());
        let inspector = UiSnapshot::from_core(&core).node_inspector.unwrap();
        assert_eq!(inspector.node, 1);
        assert!(!inspector.rows.is_empty());
    }

    #[test]
    fn inspector_focus_draws_light_outline_around_the_edit_field() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SelectNode(4)).unwrap();
        let plain = render_ui(&UiSnapshot::from_core(&core));
        let region = plain
            .hitmap
            .regions
            .iter()
            .find(|r| r.hit == UiHit::InspectorFocus(InspectorControl::Ingest))
            .expect("ingest field");
        let x = region.rect.x as usize - 1;
        let y = region.rect.y as usize - 1;
        let width = region.rect.width as usize + 2;
        let light = |rendered: &RenderedUi| {
            (x..x + width)
                .filter(|x| rendered.pixels[y * NATIVE_WIDTH + x] == LIGHT)
                .count()
        };
        assert_eq!(light(&plain), 0);
        core.apply(UiCoreEvent::ToggleNodeIngestFocus(4)).unwrap();
        let focused = render_ui(&UiSnapshot::from_core(&core));
        assert!(light(&focused) > width / 2);
    }

    #[test]
    fn wide_layout_1280x720_paints_hits_and_monitors() {
        let mut core = UiCore::default();
        let rendered = render_ui_sized(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT);
        assert_eq!(rendered.pixels.len(), WIDE_WIDTH * WIDE_HEIGHT);
        assert_eq!(rendered.hitmap.window, (1280, 720));
        let hit = |event: UiHit| -> bool {
            rendered.hitmap.regions.iter().any(|region| {
                region.hit == event && {
                    let cx = (region.rect.x + region.rect.width / 2.0) as i32;
                    let cy = (region.rect.y + region.rect.height / 2.0) as i32;
                    rendered.hitmap.hit(cx, cy) == Some(event)
                }
            })
        };
        assert!(hit(UiHit::Record));
        assert!(!hit(UiHit::Emit), "unconfigured output must be disabled");
        assert!(hit(UiHit::Canvas(1)));
        assert!(hit(UiHit::Canvas(2)));
        assert!(hit(UiHit::AddWidget(WidgetKind::Chat)));
        assert!(hit(UiHit::SelectModule(UiModuleKind::Twitch)));

        // Dual monitors: the central panel holds two CANVAS_BG areas (16:9
        // wide monitor plus the narrow 9:16 auxiliary view).
        let center = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::Record)
            .expect("record region");
        assert!(center.rect.x > 0.0);
        let bg_count = rendered
            .pixels
            .iter()
            .filter(|pixel| **pixel == CANVAS_BG)
            .count();
        assert!(bg_count > 20_000, "dual monitors missing ({bg_count})");
        assert!(rendered.hitmap.canvas_screen.width > rendered.hitmap.canvas_screen.height);

        // Node view paints the graph panel on wide windows too.
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        let rendered = render_ui_sized(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT);
        assert!(rendered.hitmap.graph_panel.width > 0.0);
        assert!(rendered.hitmap.graph_panel.height > 0.0);
    }

    #[test]
    fn preview_monitor_blits_real_frame_and_labels_mock() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetDither(false)).unwrap();
        core.apply(UiCoreEvent::SetNoise(false)).unwrap();
        core.set_preview_frame(CANVAS_LANDSCAPE, 1, 2, 2, vec![0x00ff_0000; 4])
            .unwrap();
        let rendered = render_ui_sized(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT);
        let red = rendered
            .pixels
            .iter()
            .filter(|pixel| **pixel == 0x00ff_0000)
            .count();
        assert!(red > 10_000, "real preview frame not blitted ({red})");

        core.apply(UiCoreEvent::SetDither(true)).unwrap();
        core.apply(UiCoreEvent::SetNoise(true)).unwrap();
        let effects = render_ui_sized(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT);
        for (index, pixel) in rendered.pixels.iter().enumerate() {
            if *pixel == 0x00ff_0000 {
                assert_eq!(effects.pixels[index], *pixel, "chrome changed video pixels");
            }
        }

        // Mock and empty states never panic and still paint the monitors.
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetMock(true)).unwrap();
        let rendered = render_ui_sized(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT);
        assert!(rendered.pixels.contains(&0x0010_1e32));
        let empty = UiCore::default();
        let rendered = render_ui_sized(&UiSnapshot::from_core(&empty), WIDE_WIDTH, WIDE_HEIGHT);
        assert_eq!(rendered.pixels.len(), WIDE_WIDTH * WIDE_HEIGHT);
    }

    #[test]
    fn node_thumbnails_override_static_bitmap() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        let thumb = NodeThumbnail::new(3, 12, 10, vec![0x0012_3456; 120]).unwrap();
        assert!(core.set_node_thumbnail(1, thumb));
        let rendered = render_ui_sized(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT);
        let panel = rendered.hitmap.graph_panel;
        let gx = panel.x.round() as i32;
        let gy = panel.y.round() as i32;
        // Node 1 (PANTALLA) sits at graph-local (8, 24).
        let x0 = gx + 8 + NODE_WIDTH - 22;
        let y0 = gy + 24 + 2;
        let mut matched = 0usize;
        for row in 0..10 {
            for column in 0..12 {
                let offset = (y0 + row) as usize * WIDE_WIDTH + (x0 + column) as usize;
                if rendered.pixels[offset] == 0x0012_3456 {
                    matched += 1;
                }
            }
        }
        assert_eq!(matched, 120, "cached thumbnail was not blitted");
    }

    #[test]
    fn canvas_switch_16_9_and_9_16_updates_editable_monitor() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SelectCanvas(CANVAS_PORTRAIT))
            .unwrap();
        let rendered = render_ui_sized(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT);
        assert!(rendered.hitmap.canvas_screen.height > rendered.hitmap.canvas_screen.width);
        assert!((rendered.hitmap.canvas_width - 1080.0).abs() < 1.0);
        assert!((rendered.hitmap.canvas_height - 1920.0).abs() < 1.0);
        core.apply(UiCoreEvent::SelectCanvas(CANVAS_LANDSCAPE))
            .unwrap();
        let rendered = render_ui_sized(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT);
        assert!(rendered.hitmap.canvas_screen.width > rendered.hitmap.canvas_screen.height);
    }

    #[test]
    fn resize_keeps_hitmap_coherent() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetDither(false)).unwrap();
        core.apply(UiCoreEvent::SetNoise(false)).unwrap();
        let plain = UiSnapshot::from_core(&core);
        for (width, height) in [
            (MIN_WIDTH, MIN_HEIGHT),
            (WIDE_WIDTH, WIDE_HEIGHT),
            (1600, 900),
            (1920, 1080),
        ] {
            let rendered = render_ui_sized(&plain, width, height);
            assert_eq!(rendered.pixels.len(), width * height);
            assert_eq!(rendered.hitmap.window, (width as i32, height as i32));
            assert_eq!(hit_at(&rendered, UiHit::Record), Some(UiHit::Record));
        }
        let mut dither = UiCore::default();
        dither.apply(UiCoreEvent::SetDither(true)).unwrap();
        dither.apply(UiCoreEvent::SetNoise(false)).unwrap();
        let one = render_ui_sized(&UiSnapshot::from_core(&dither), WIDE_WIDTH, WIDE_HEIGHT);
        dither.apply(UiCoreEvent::SetNoise(true)).unwrap();
        let two = render_ui_sized(&UiSnapshot::from_core(&dither), WIDE_WIDTH, WIDE_HEIGHT);
        assert_ne!(one.pixels, two.pixels, "noise toggle did not repaint");
    }

    /// Writes 24-bit BMP dumps of the main studio states to `docs/capturas` for manual
    /// visual review (`cargo test -p liucast-ui -- --ignored dump_ui_bmps`).
    #[test]
    #[ignore]
    fn dump_ui_bmps_for_visual_review() {
        fn write_bmp(path: &std::path::Path, width: usize, height: usize, pixels: &[u32]) {
            let row_bytes = width * 3;
            let pad = (4 - row_bytes % 4) % 4;
            let data_size = (row_bytes + pad) * height;
            let mut out = Vec::with_capacity(54 + data_size);
            out.extend_from_slice(b"BM");
            out.extend_from_slice(&((54 + data_size) as u32).to_le_bytes());
            out.extend_from_slice(&[0u8; 4]);
            out.extend_from_slice(&54u32.to_le_bytes());
            out.extend_from_slice(&40u32.to_le_bytes());
            out.extend_from_slice(&(width as i32).to_le_bytes());
            out.extend_from_slice(&(height as i32).to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&24u16.to_le_bytes());
            out.extend_from_slice(&[0u8; 24]);
            for y in (0..height).rev() {
                for x in 0..width {
                    let p = pixels[y * width + x];
                    out.push((p & 0xff) as u8);
                    out.push(((p >> 8) & 0xff) as u8);
                    out.push(((p >> 16) & 0xff) as u8);
                }
                out.extend(std::iter::repeat_n(0u8, pad));
            }
            std::fs::write(path, out).unwrap();
        }
        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/capturas");
        std::fs::create_dir_all(&directory).expect("create requested capture directory");
        let mut core = UiCore::default();
        core.add_widget(WidgetKind::Chat).unwrap();
        core.add_widget(WidgetKind::Text).unwrap();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        for (width, height) in [(1280, 720), (1600, 900), (1920, 1080)] {
            let rendered = render_ui_sized(&UiSnapshot::from_core(&core), width, height);
            write_bmp(
                &directory.join(format!("estudio-{width}x{height}.bmp")),
                width,
                height,
                &rendered.pixels,
            );
        }
        core.apply(UiCoreEvent::SelectNode(1)).unwrap();
        let rendered = render_ui_sized(&UiSnapshot::from_core(&core), 1280, 720);
        write_bmp(
            &directory.join("estudio-inspector-1280x720.bmp"),
            1280,
            720,
            &rendered.pixels,
        );
        core.apply(UiCoreEvent::CreateScene).unwrap();
        core.apply(UiCoreEvent::BeginRenameScene(2)).unwrap();
        let rendered = render_ui_sized(&UiSnapshot::from_core(&core), 1280, 720);
        write_bmp(
            &directory.join("estudio-renombrar-1280x720.bmp"),
            1280,
            720,
            &rendered.pixels,
        );
    }

    fn center_of_hit(rendered: &RenderedUi, hit: UiHit) -> Option<(i32, i32)> {
        rendered
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == hit)
            .map(|region| {
                (
                    (region.rect.x + region.rect.width / 2.0) as i32,
                    (region.rect.y + region.rect.height / 2.0) as i32,
                )
            })
    }

    #[test]
    fn scene_crud_controls_are_hittable_and_rename_shows_text() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SelectLeftTab(LeftTab::Scenes))
            .unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        // `[+]`, `[D]` and `[R]` are exposed besides the scene row.
        for hit in [UiHit::SceneAdd, UiHit::SceneDup(1), UiHit::SceneRename(1)] {
            let (x, y) = center_of_hit(&rendered, hit).unwrap_or_else(|| panic!("missing {hit:?}"));
            assert_eq!(rendered.hitmap.hit(x, y), Some(hit));
        }
        assert_eq!(hit_at(&rendered, UiHit::Scene(1)), Some(UiHit::Scene(1)));
        // Adding and renaming a scene updates the snapshot and paints the edit
        // field in place of the label.
        core.apply(UiCoreEvent::CreateScene).unwrap();
        core.apply(UiCoreEvent::BeginRenameScene(2)).unwrap();
        for ch in "solo".chars() {
            core.apply(UiCoreEvent::SceneRenameChar(ch)).unwrap();
        }
        let snapshot = UiSnapshot::from_core(&core);
        assert_eq!(snapshot.scene_rename.as_ref().map(|(id, _)| *id), Some(2));
        let rendered = render_ui(&snapshot);
        // The rename button of scene 2 is highlighted while renaming.
        let rename = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::SceneRename(2))
            .expect("rename button");
        let inner = (
            (rename.rect.x + 2.0) as usize,
            (rename.rect.y + 2.0) as usize,
        );
        assert_eq!(rendered.pixels[inner.1 * NATIVE_WIDTH + inner.0], GREEN);
        core.apply(UiCoreEvent::SceneRenameCommit).unwrap();
        assert!(core.snapshot().scene_rename.is_none());
    }

    #[test]
    fn add_node_grid_after_palette_emits_palette_add() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SelectLeftTab(LeftTab::Add))
            .unwrap();
        let rendered = render_ui_sized(&UiSnapshot::from_core(&core), 1600, 900);
        for (kind, _) in NODE_PALETTE {
            let hit = UiHit::AddNode(kind);
            assert_eq!(hit_at(&rendered, hit), Some(hit));
        }
        for kind in PALETTE {
            let hit = UiHit::AddWidget(kind);
            assert_eq!(hit_at(&rendered, hit), Some(hit));
        }
    }

    #[test]
    fn layer_row_shows_linked_node_and_link_button_is_hittable() {
        let mut core = UiCore::default();
        let widget = core.add_widget(WidgetKind::Camera).unwrap();
        core.apply(UiCoreEvent::SelectLeftTab(LeftTab::Layers))
            .unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        let hit = UiHit::LayerLink(widget);
        let (x, y) = center_of_hit(&rendered, hit).expect("layer link button");
        assert_eq!(rendered.hitmap.hit(x, y), Some(hit));
        // Layer controls remain reachable after panel resizing.
        assert_eq!(
            hit_at(&rendered, UiHit::LayerUp(widget)),
            Some(UiHit::LayerUp(widget))
        );
        assert_eq!(
            hit_at(&rendered, UiHit::LayerDown(widget)),
            Some(UiHit::LayerDown(widget))
        );
        assert_eq!(
            hit_at(&rendered, UiHit::LayerVisible(widget)),
            Some(UiHit::LayerVisible(widget))
        );
        assert_eq!(
            hit_at(&rendered, UiHit::LayerLock(widget)),
            Some(UiHit::LayerLock(widget))
        );
        // Linking reflects the stored node id.
        core.apply(UiCoreEvent::LinkLayerNode { widget, node: 4 })
            .unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        assert!(center_of_hit(&rendered, UiHit::LayerLink(widget)).is_some());
        let linked = UiSnapshot::from_core(&core)
            .layout
            .widgets
            .iter()
            .find(|w| w.id == widget)
            .and_then(|w| w.config.settings.get("node").cloned());
        assert_eq!(linked.as_deref(), Some("4"));
        assert_eq!(
            hit_at(&rendered, UiHit::Widget { id: widget }),
            Some(UiHit::Widget { id: widget })
        );
    }

    #[test]
    fn inspector_rows_render_real_controls_outside_the_legacy_set() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        core.apply(UiCoreEvent::SelectNode(1)).unwrap();
        let rendered = render_ui_sized(&UiSnapshot::from_core(&core), 1600, 900);
        // PANTALLA (1): full video capture inspector (source, size, fps,
        // format, crop, scale and rotation).
        for control in [
            InspectorControl::VideoSource,
            InspectorControl::Width,
            InspectorControl::Height,
            InspectorControl::Fps,
            InspectorControl::Format,
            InspectorControl::CropLeft,
            InspectorControl::ScaleMode,
            InspectorControl::Rotation,
        ] {
            let any = rendered
                .hitmap
                .regions
                .iter()
                .any(|region| matches!(region.hit, UiHit::InspectorRow(c, _) if c == control));
            assert!(any, "missing video inspector row {control:?}");
        }
        // No extended row spills outside the right panel.
        let right = (0, 0, 1600, 900);
        for region in &rendered.hitmap.regions {
            if matches!(region.hit, UiHit::InspectorRow(_, _)) {
                assert!(region.rect.x >= f64::from(right.0));
                assert!(region.rect.x + region.rect.width <= f64::from(right.0 + right.2));
                assert!(region.rect.y >= f64::from(right.1));
                assert!(region.rect.y + region.rect.height <= f64::from(right.1 + right.3));
            }
        }
        // Every node kind exposes at least its own extended rows.
        for node in 2u64..=6 {
            core.apply(UiCoreEvent::SelectNode(node)).unwrap();
            let snapshot = UiSnapshot::from_core(&core);
            let inspector = snapshot.node_inspector.as_ref().expect("inspector");
            assert!(!inspector.rows.is_empty(), "node {node} has no rows");
        }
    }

    #[test]
    fn inspector_row_actions_map_to_node_param_events() {
        use super::interaction::{Interaction, Key};
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        core.apply(UiCoreEvent::SelectNode(1)).unwrap();
        let rendered = render_ui_sized(&UiSnapshot::from_core(&core), 1600, 900);
        let hitmap = rendered.hitmap.clone();
        let mut interaction = Interaction::new();
        let mut events = std::collections::VecDeque::new();
        // Width `-` steps by the control step (160).
        let hit = UiHit::InspectorRow(InspectorControl::Width, InspectorRowAction::Dec);
        let (x, y) = center_of_hit(&rendered, hit).expect("width dec");
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::NodeParamStep {
                node: 1,
                control: InspectorControl::Width,
                delta: -160,
            })
        );
        // Rotation cycle maps to NodeParamCycle.
        let hit = UiHit::InspectorRow(InspectorControl::Rotation, InspectorRowAction::Cycle);
        let (x, y) = center_of_hit(&rendered, hit).expect("rotation cycle");
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::NodeParamCycle {
                node: 1,
                control: InspectorControl::Rotation,
            })
        );
        // Device text row focuses through NodeParamTextFocus and Enter is a
        // no-op outside rename fields.
        core.apply(UiCoreEvent::SelectNode(2)).unwrap();
        let rendered = render_ui_sized(&UiSnapshot::from_core(&core), 1600, 900);
        let hitmap = rendered.hitmap.clone();
        let hit = UiHit::InspectorRow(InspectorControl::Device, InspectorRowAction::Focus);
        let (x, y) = center_of_hit(&rendered, hit).expect("device focus");
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::NodeParamTextFocus {
                node: 2,
                control: InspectorControl::Device,
            })
        );
        interaction.key(Key::Enter, &mut events);
        assert!(events.is_empty());
    }
}
