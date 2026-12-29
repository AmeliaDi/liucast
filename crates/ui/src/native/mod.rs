use liucast_core::{Point, Rect};
use liucast_graph::{
    CaptureNodeKind, FilterKind, GraphNode, NodeAvailability, NodeKind, PortKind, WidgetNodeKind,
    NODE_HEIGHT, NODE_WIDTH,
};
use liucast_ui_core::{
    ChromeState, ConfigState, ConfigTarget, InspectorControl, LeftTab, NodeInspector,
    PaletteCategory, RecentTopic, UiModuleKind, UiModuleState, ViewMode,
};
use liucast_widget::{CanvasSpec, Widget, WidgetKind};

use super::{HeadlessBackend, UiBackend, UiError, UiEvent, UiSnapshot};

#[cfg(target_os = "windows")]
mod win32;
#[cfg(target_os = "linux")]
mod x11;

mod font;
mod interaction;

pub const NATIVE_WIDTH: usize = 960;
pub const NATIVE_HEIGHT: usize = 540;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeBackendKind {
    X11,
    Win32,
    Headless,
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
                "native windows are implemented for Linux and Windows",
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
        match &mut self.inner {
            #[cfg(target_os = "linux")]
            NativeInner::X11(backend) => backend.present(snapshot),
            #[cfg(target_os = "windows")]
            NativeInner::Win32(backend) => backend.present(snapshot),
            NativeInner::Headless(backend) => backend.present(snapshot),
        }
    }
}

const DESKTOP: u32 = 0x0000_8080;
const FACE: u32 = 0x00c0_c0c0;
const SOFT: u32 = 0x00df_dfdf;
const LIGHT: u32 = 0x00ff_ffff;
const SHADOW: u32 = 0x0080_8080;
const DARK: u32 = 0x0000_0000;
const NAVY: u32 = 0x0000_0080;
const RED: u32 = 0x00a0_0000;
const GREEN: u32 = 0x0000_6000;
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
const MIXER_LABEL_X: i32 = 34;
const MIXER_BARS_X: i32 = 82;
const MIXER_MUTE_X: i32 = 158;
const MIXER_MUTE_W: i32 = 62;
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
const MODULE_H: i32 = 56;
const MODULE_STEP: i32 = 61;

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

/// Semantic actions attached to screen rectangles of the last rendered
/// frame. Native backends hit-test pointer events against this map, so the
/// renderer and the input handling share one geometry definition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UiHit {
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
    LeftTab(LeftTab),
    Scene(u64),
    LayerUp(u64),
    LayerDown(u64),
    LayerVisible(u64),
    LayerLock(u64),
    Widget { id: u64 },
    Grip { id: u64 },
    MuteMic,
    MuteSystem,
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
    GraphPortOut { node: u64, port: u8 },
    GraphPortIn { node: u64, port: u8 },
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

#[derive(Clone, Debug, Default)]
pub(crate) struct HitMap {
    pub regions: Vec<HotRegion>,
    pub canvas_screen: Rect,
    pub canvas_width: f64,
    pub canvas_height: f64,
    /// Screen origin and clamp bounds of the node-graph canvas; empty when
    /// the graph view is not active.
    pub graph_panel: Rect,
    /// Multi-selection set of the node view (Ctrl/Shift+click and marquee).
    pub selected_nodes: Vec<u64>,
    /// Graph-local `(id, x, y)` of every rendered node, used to drag a
    /// multi-selection by a shared delta.
    pub graph_nodes: Vec<(u64, i32, i32)>,
    /// Node whose contextual inspector is drawn in the right panel.
    pub inspector_node: Option<u64>,
}

impl HitMap {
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
    let x0 = x.max(0) as usize;
    let y0 = y.max(0) as usize;
    let x1 = (x + w).clamp(0, width as i32) as usize;
    let y1 = (y + h).clamp(0, height as i32) as usize;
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

#[cfg(test)]
pub(crate) fn render_snapshot(snapshot: &UiSnapshot) -> Vec<u32> {
    render_ui(snapshot).pixels
}

pub(crate) fn render_ui(snapshot: &UiSnapshot) -> RenderedUi {
    let width = NATIVE_WIDTH;
    let height = NATIVE_HEIGHT;
    let mut pixels = vec![0_u32; width * height];
    let mut regions: Vec<HotRegion> = Vec::new();
    fill(&mut pixels, DESKTOP);

    // Outer window frame and title bar.
    bevel(&mut pixels, width, height, 8, 8, 944, 524, FACE);
    rectangle(
        &mut pixels,
        width,
        height,
        TITLE_BAR.0,
        TITLE_BAR.1,
        TITLE_BAR.2,
        TITLE_BAR.3,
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
    let title_right_end = 944 - 10 - text_width(&title_right, 1);
    draw_text(
        &mut pixels,
        width,
        height,
        title_right_end.max(300),
        21,
        1,
        0x00c8_d8ff,
        &title_right,
        944,
    );

    // Menu bar: record, canvas selection, chrome toggles, save, shortcuts.
    bevel(
        &mut pixels,
        width,
        height,
        MENU_BAR.0,
        MENU_BAR.1,
        MENU_BAR.2,
        MENU_BAR.3,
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
        DITHER_BUTTON,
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
        NOISE_BUTTON,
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
        MOCK_BUTTON,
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
    let emit_enabled = snapshot.streaming || (!snapshot.recording && has_live_output);
    button(
        &mut pixels,
        width,
        height,
        EMIT_BUTTON,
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
        (
            ViewMode::Rapido,
            (
                MODE_RAPIDO_BUTTON.0,
                MODE_RAPIDO_BUTTON.1,
                MODE_RAPIDO_BUTTON.2,
                MODE_RAPIDO_BUTTON.3,
            ),
        ),
        (
            ViewMode::Nodos,
            (
                MODE_NODOS_BUTTON.0,
                MODE_NODOS_BUTTON.1,
                MODE_NODOS_BUTTON.2,
                MODE_NODOS_BUTTON.3,
            ),
        ),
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
        SAVE_BUTTON,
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
        LEFT_PANEL.0,
        LEFT_PANEL.1,
        LEFT_PANEL.2,
        LEFT_PANEL.3,
        FACE,
    );
    draw_text(&mut pixels, width, height, 24, 96, 1, NAVY, "PANEL", 160);
    let tab_rects: [(LeftTab, (i32, i32, i32, i32)); 3] = [
        (LeftTab::Scenes, (20, 106, 46, 12)),
        (LeftTab::Layers, (67, 106, 46, 12)),
        (LeftTab::Add, (114, 106, 46, 12)),
    ];
    for (tab, rect) in tab_rects {
        let active = snapshot.left_tab == tab;
        small_button(
            &mut pixels,
            width,
            height,
            rect,
            match tab {
                LeftTab::Scenes => "ESC.",
                LeftTab::Layers => "CAPAS",
                LeftTab::Add => "AGREG.",
            },
            active,
            if active { SOFT } else { FACE },
            if active { NAVY } else { DARK },
            &mut regions,
            UiHit::LeftTab(tab),
        );
    }
    match snapshot.left_tab {
        LeftTab::Add => {
            for (index, kind) in PALETTE.iter().enumerate() {
                let rect = (
                    PALETTE_X,
                    PALETTE_Y + index as i32 * PALETTE_STEP,
                    PALETTE_W,
                    PALETTE_H,
                );
                button(
                    &mut pixels,
                    width,
                    height,
                    rect,
                    widget_label(*kind),
                    false,
                    SOFT,
                    DARK,
                    &mut regions,
                    UiHit::AddWidget(*kind),
                );
            }
        }
        LeftTab::Layers => {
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
                    24,
                    124,
                    1,
                    SHADOW,
                    "sin capas",
                    156,
                );
            }
            for (row, (_, id, widget)) in layers.iter().rev().enumerate() {
                let y = 122 + row as i32 * 30;
                if y + 28 > LEFT_PANEL.1 + LEFT_PANEL.3 - 4 {
                    break;
                }
                let Some(placement) = widget.placement(snapshot.active_canvas) else {
                    continue;
                };
                bevel(&mut pixels, width, height, 20, y, 140, 28, SOFT);
                let label = format!("{} {}", widget_label(widget.kind), id);
                let selected = snapshot.selected_widget == Some(*id);
                draw_text(
                    &mut pixels,
                    width,
                    height,
                    24,
                    y + 4,
                    1,
                    if selected { NAVY } else { DARK },
                    &label,
                    78,
                );
                // Row-level region first so the z/visibility/lock buttons
                // pushed afterwards take priority on hit testing.
                regions.push(HotRegion {
                    rect: Rect::new(20.0, f64::from(y), 140.0, 28.0),
                    hit: UiHit::Widget { id: *id },
                });
                small_button(
                    &mut pixels,
                    width,
                    height,
                    (80, y + 14, 16, 12),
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
                    (98, y + 14, 16, 12),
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
                    (118, y + 14, 16, 12),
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
                    (136, y + 14, 16, 12),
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
            if snapshot.scenes.is_empty() {
                draw_text(
                    &mut pixels,
                    width,
                    height,
                    24,
                    124,
                    1,
                    SHADOW,
                    "sin escenas",
                    156,
                );
            }
            for (index, scene) in snapshot.scenes.iter().enumerate() {
                let y = 122 + index as i32 * 26;
                if y + 22 > LEFT_PANEL.1 + LEFT_PANEL.3 - 4 {
                    break;
                }
                let active = scene.id == snapshot.active_scene;
                let label = scene_label(&scene.name);
                bevel(
                    &mut pixels,
                    width,
                    height,
                    20,
                    y,
                    140,
                    22,
                    if active { SOFT } else { FACE },
                );
                if active {
                    outline(&mut pixels, width, height, 19, y - 1, 142, 24, NAVY);
                }
                draw_text(
                    &mut pixels,
                    width,
                    height,
                    26,
                    y + 7,
                    1,
                    if active { NAVY } else { DARK },
                    &label,
                    154,
                );
                regions.push(HotRegion {
                    rect: Rect::new(20.0, f64::from(y), 140.0, 22.0),
                    hit: UiHit::Scene(scene.id),
                });
            }
        }
    }

    // Right panel: node inspector in Nodos with a selected node, compact
    // platform/protocol cards otherwise.
    match (&snapshot.node_inspector, snapshot.view_mode) {
        (Some(inspector), ViewMode::Nodos) => {
            draw_node_inspector(
                &mut pixels,
                width,
                height,
                snapshot,
                inspector,
                &mut regions,
            );
        }
        _ => draw_modules_panel(&mut pixels, width, height, snapshot, &mut regions),
    }

    // Center panel: preview canvas (Rapido) or node graph (Nodos).
    let spec = snapshot
        .canvases
        .iter()
        .find(|canvas| canvas.id == snapshot.active_canvas)
        .cloned()
        .unwrap_or_else(|| CanvasSpec::landscape_1080p(snapshot.active_canvas));
    let canvas_screen;
    let mut graph_nodes: Vec<(u64, i32, i32)> = Vec::new();
    if snapshot.view_mode == ViewMode::Nodos {
        draw_graph_panel(
            &mut pixels,
            width,
            height,
            snapshot,
            &mut regions,
            &mut graph_nodes,
        );
        canvas_screen = Rect::default();
    } else {
        bevel(
            &mut pixels,
            width,
            height,
            CENTER_PANEL.0,
            CENTER_PANEL.1,
            CENTER_PANEL.2,
            CENTER_PANEL.3,
            DARK,
        );
        let available = Rect::new(180.0, 100.0, 600.0, 320.0);
        canvas_screen = fit_canvas(spec.width, spec.height, available);
        let cx = canvas_screen.x.round() as i32;
        let cy = canvas_screen.y.round() as i32;
        let cw = canvas_screen.width.round() as i32;
        let ch = canvas_screen.height.round() as i32;
        rectangle(&mut pixels, width, height, cx, cy, cw, ch, CANVAS_BG);
        outline(&mut pixels, width, height, cx, cy, cw, ch, SHADOW);

        let scale_x = canvas_screen.width / f64::from(spec.width.max(1));
        let scale_y = canvas_screen.height / f64::from(spec.height.max(1));
        let safe = spec.safe_rect();
        let safe_x = cx + (safe.x * scale_x).round() as i32;
        let safe_y = cy + (safe.y * scale_y).round() as i32;
        let safe_w = (safe.width * scale_x).round() as i32;
        let safe_h = (safe.height * scale_y).round() as i32;
        for (x, y) in dotted_rect(safe_x, safe_y, safe_w, safe_h) {
            rectangle(&mut pixels, width, height, x, y, 1, 1, SHADOW);
        }

        let mut ordered: Vec<(i32, u64, &Widget)> = snapshot
            .layout
            .widgets
            .iter()
            .filter(|widget| widget.enabled)
            .filter_map(|widget| {
                widget
                    .placement(snapshot.active_canvas)
                    .map(|placement| (placement.z_index, widget.id, widget))
            })
            .collect();
        ordered.sort_by_key(|(z_index, id, _)| (*z_index, *id));
        let mut drawn_widgets = 0usize;
        for (_, _, widget) in &ordered {
            let Some(placement) = widget.placement(snapshot.active_canvas) else {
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
            bevel(&mut pixels, width, height, wx, wy, ww, wh, face);
            if !snapshot.recent_events.is_empty()
                && matches!(
                    widget.kind,
                    WidgetKind::Chat | WidgetKind::Alert | WidgetKind::Donation
                )
                && draw_live_preview(
                    &mut pixels,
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
                draw_mock_preview(&mut pixels, width, height, widget, wx, wy, ww, wh);
            }
            let label = format!("{} {}", widget_label(widget.kind), widget.id);
            draw_text(
                &mut pixels,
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
                rectangle(&mut pixels, width, height, wx + ww - 10, wy + 4, 6, 8, RED);
                rectangle(&mut pixels, width, height, wx + ww - 9, wy + 5, 4, 2, LIGHT);
            } else if !placement.visible {
                outline(&mut pixels, width, height, wx, wy, ww, wh, SHADOW);
            }
            regions.push(HotRegion {
                rect: Rect::new(f64::from(wx), f64::from(wy), f64::from(ww), f64::from(wh)),
                hit: UiHit::Widget { id: widget.id },
            });
            if snapshot.selected_widget == Some(widget.id) {
                outline(&mut pixels, width, height, wx, wy, ww, wh, NAVY);
                if ww >= 22 && wh >= 22 {
                    let gx = wx + ww - 12;
                    let gy = wy + wh - 12;
                    rectangle(&mut pixels, width, height, gx, gy, 10, 10, NAVY);
                    rectangle(&mut pixels, width, height, gx, gy, 10, 1, LIGHT);
                    rectangle(&mut pixels, width, height, gx, gy, 1, 10, LIGHT);
                    rectangle(&mut pixels, width, height, gx, gy + 9, 10, 1, DARK);
                    rectangle(&mut pixels, width, height, gx + 9, gy, 1, 10, DARK);
                    regions.push(HotRegion {
                        rect: Rect::new(f64::from(gx - 2), f64::from(gy - 2), 14.0, 14.0),
                        hit: UiHit::Grip { id: widget.id },
                    });
                }
            }
        }
        if snapshot.layout.widgets.is_empty() {
            draw_text(
                &mut pixels,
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
                &mut pixels,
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

    // Bottom bar: recorder LED, split audio mixer (left) and compact
    // telemetry (right).
    bevel(
        &mut pixels,
        width,
        height,
        BOTTOM_PANEL.0,
        BOTTOM_PANEL.1,
        BOTTOM_PANEL.2,
        BOTTOM_PANEL.3,
        FACE,
    );
    rectangle(
        &mut pixels,
        width,
        height,
        20,
        444,
        8,
        56,
        if snapshot.recording { RED } else { GREEN },
    );

    // Audio mixer (left): mic + system bit bars and mute toggles.
    draw_text(
        &mut pixels,
        width,
        height,
        MIXER_LABEL_X,
        444,
        1,
        NAVY,
        "MEZCLADOR",
        MIXER_MUTE_X + MIXER_MUTE_W,
    );
    for (row, (name, muted, hit)) in [
        ("MIC", snapshot.mic_muted, UiHit::MuteMic),
        ("SISTEMA", snapshot.system_muted, UiHit::MuteSystem),
    ]
    .into_iter()
    .enumerate()
    {
        let y = 456 + row as i32 * 20;
        draw_text(
            &mut pixels,
            width,
            height,
            MIXER_LABEL_X,
            y + 3,
            1,
            DARK,
            name,
            MIXER_BARS_X,
        );
        let seed = if muted { 0 } else { row as u32 + 1 };
        for segment in 0..8u32 {
            let level = if muted {
                0
            } else {
                (7 - ((segment * 2 + seed * 3) % 5)).min(7)
            };
            let color = if muted {
                SHADOW
            } else if segment >= level {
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
                MIXER_BARS_X + segment as i32 * 9,
                y + 1,
                6,
                11,
                color,
            );
        }
        small_button(
            &mut pixels,
            width,
            height,
            (MIXER_MUTE_X, y, MIXER_MUTE_W, 14),
            if muted { "MUTE SI" } else { "MUTE NO" },
            muted,
            if muted { RED } else { FACE },
            if muted { LIGHT } else { DARK },
            &mut regions,
            hit,
        );
    }
    rectangle(&mut pixels, width, height, 226, 444, 1, 58, SHADOW);

    // Telemetry (right): status, live metrics, hardware, canvas and shortcuts.
    let status: String = snapshot.status.chars().take(110).collect();
    draw_text(
        &mut pixels,
        width,
        height,
        TELEMETRY_X,
        444,
        1,
        DARK,
        &status,
        TELEMETRY_RIGHT,
    );
    let telemetry = telemetry_line(snapshot);
    draw_text(
        &mut pixels,
        width,
        height,
        TELEMETRY_X,
        457,
        1,
        DARK,
        &telemetry,
        TELEMETRY_RIGHT,
    );
    let hw_text: String = snapshot.hardware_status.chars().take(110).collect();
    draw_text(
        &mut pixels,
        width,
        height,
        TELEMETRY_X,
        470,
        1,
        NAVY,
        &hw_text,
        TELEMETRY_RIGHT,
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
        TELEMETRY_X,
        483,
        1,
        DARK,
        &canvas_info,
        TELEMETRY_RIGHT,
    );
    draw_text(
        &mut pixels,
        width,
        height,
        TELEMETRY_X,
        496,
        1,
        SHADOW,
        "F1 GUARDAR F2 TRAMA F3 RUIDO F4 MOCK F5 GRABAR TAB/F6 VISTA 1/2 LIENZO ESC SALIR",
        TELEMETRY_RIGHT,
    );

    // Classic Bayer 4x4 dither and noise pass over flat panel faces. The
    // pattern is evaluated on a 4px lattice using the local cell within the
    // matrix so both toggles stay visible independently.
    if snapshot.chrome.dither_enabled || snapshot.chrome.noise_enabled {
        let chrome: ChromeState = snapshot.chrome;
        for (x, y) in (16..944)
            .step_by(4)
            .flat_map(|x| (88..508).step_by(4).map(move |y| (x, y)))
        {
            let offset = y * width + x;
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
        draw_config_modal(&mut pixels, width, height, snapshot, &config, &mut regions);
    }

    let graph_panel = if snapshot.view_mode == ViewMode::Nodos {
        Rect::new(
            f64::from(GRAPH_ORIGIN.0),
            f64::from(GRAPH_ORIGIN.1),
            f64::from(GRAPH_PANEL_W),
            f64::from(GRAPH_PANEL_H),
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
        selected_nodes: snapshot.selected_nodes.clone(),
        graph_nodes,
        inspector_node: snapshot
            .node_inspector
            .as_ref()
            .map(|inspector| inspector.node),
    };
    RenderedUi { pixels, hitmap }
}

/// Compact telemetry string drawn on the right half of the bottom bar. Built
/// from live snapshot fields only, so the UI never invents a connection or
/// a raw boolean.
fn telemetry_line(snapshot: &UiSnapshot) -> String {
    let cpu = snapshot
        .cpu_load_percent
        .map(|value| format!("{value:.0}%"))
        .unwrap_or_else(|| "--".into());
    let gpu = gpu_label(snapshot);
    let enc = snapshot
        .encoder_backend
        .as_deref()
        .map(|name| name.to_uppercase())
        .unwrap_or_else(|| "--".into());
    let fps = if snapshot.recording && snapshot.target_fps > 0 {
        snapshot.target_fps.to_string()
    } else {
        "--".into()
    };
    format!(
        "CPU {} | GPU {} | ENC {} | FPS {} | DROPS {} | BITRATE {} KBPS | SALIDAS {} ACTIVAS",
        cpu,
        gpu,
        enc,
        fps,
        snapshot.packets_dropped,
        snapshot.bitrate_bps / 1000,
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
fn subgraph_bounds(graph: &liucast_graph::Graph, id: u32) -> Option<(i32, i32, i32, i32)> {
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
    let right = (max_x + pad).min(GRAPH_PANEL_W);
    let bottom = (max_y + pad).min(GRAPH_PANEL_H);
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
    snapshot: &UiSnapshot,
    regions: &mut Vec<HotRegion>,
) {
    bevel(
        pixels,
        width,
        height,
        RIGHT_PANEL.0,
        RIGHT_PANEL.1,
        RIGHT_PANEL.2,
        RIGHT_PANEL.3,
        FACE,
    );
    draw_text(pixels, width, height, 804, 97, 1, NAVY, "SALIDAS", 944);
    for (index, module) in snapshot.modules.iter().enumerate() {
        let x = MODULE_X;
        let y = MODULE_Y + index as i32 * MODULE_STEP;
        bevel(pixels, width, height, x, y, MODULE_W, MODULE_H, SOFT);
        // Card-wide region first: the CFG/toggle buttons pushed afterwards win
        // hit testing because `HitMap::hit` scans regions in reverse.
        regions.push(HotRegion {
            rect: Rect::new(
                f64::from(x),
                f64::from(y),
                f64::from(MODULE_W),
                f64::from(MODULE_H),
            ),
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
            x + MODULE_W - 34,
        );
        small_button(
            pixels,
            width,
            height,
            (x + MODULE_W - 30, y + 4, 26, 14),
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
                (x + 5, y + 35, 60, 16),
                if enabled { "ON" } else { "OFF" },
                enabled,
                if enabled { GREEN } else { FACE },
                if enabled { LIGHT } else { DARK },
                regions,
                UiHit::ModuleToggle(module.kind),
            );
        } else {
            let detail = clip_line(&module.detail, 19);
            draw_text(
                pixels,
                width,
                height,
                x + 5,
                y + 38,
                1,
                SHADOW,
                &detail,
                x + MODULE_W - 6,
            );
        }
    }
    if snapshot.modules.is_empty() {
        draw_text(
            pixels,
            width,
            height,
            808,
            116,
            1,
            SHADOW,
            "sin modulos",
            940,
        );
    }
}

/// Contextual inspector shown in the right panel of the node view: only the
/// controls relevant to the selected node kind are drawn.
fn draw_node_inspector(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    snapshot: &UiSnapshot,
    inspector: &NodeInspector,
    regions: &mut Vec<HotRegion>,
) {
    bevel(
        pixels,
        width,
        height,
        RIGHT_PANEL.0,
        RIGHT_PANEL.1,
        RIGHT_PANEL.2,
        RIGHT_PANEL.3,
        FACE,
    );
    draw_text(pixels, width, height, 804, 97, 1, NAVY, "INSPECTOR", 940);
    let title = format!("{} {}", inspector.node, inspector.title);
    draw_text(
        pixels,
        width,
        height,
        804,
        109,
        1,
        DARK,
        &clip_line(&title, 21),
        936,
    );
    let (availability_text, availability_color) = match inspector.availability {
        NodeAvailability::Live => (inspector.availability.label_es(), GREEN),
        NodeAvailability::Contract => (inspector.availability.label_es(), NAVY),
        NodeAvailability::Unavailable => (inspector.availability.label_es(), RED),
    };
    let kind_line = format!("{} {}", inspector.kind_label, availability_text);
    draw_text(
        pixels,
        width,
        height,
        804,
        120,
        1,
        availability_color,
        &clip_line(&kind_line, 21),
        936,
    );
    if let Some(state) = &inspector.state_label {
        let color = if state.contains("EN VIVO") || state.contains("LOCAL") {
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
            804,
            131,
            1,
            color,
            &clip_line(&line, 21),
            936,
        );
    }
    let params = &inspector.params;
    let mut y = 150;
    for control in &inspector.controls {
        match control {
            InspectorControl::Crop | InspectorControl::Scale | InspectorControl::Gain => {
                if y + 16 > RIGHT_PANEL.1 + RIGHT_PANEL.3 - 4 {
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
                draw_text(pixels, width, height, 804, y + 3, 1, DARK, &label, 882);
                small_button(
                    pixels,
                    width,
                    height,
                    (886, y, 20, 14),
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
                    (910, y, 20, 14),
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
                if y + 16 > RIGHT_PANEL.1 + RIGHT_PANEL.3 - 4 {
                    break;
                }
                draw_text(pixels, width, height, 804, y + 3, 1, DARK, "SONIDO", 882);
                small_button(
                    pixels,
                    width,
                    height,
                    (886, y, 44, 14),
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
                if y + 16 > RIGHT_PANEL.1 + RIGHT_PANEL.3 - 4 {
                    break;
                }
                small_button(
                    pixels,
                    width,
                    height,
                    (804, y, 84, 14),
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
                if y + 28 > RIGHT_PANEL.1 + RIGHT_PANEL.3 - 4 {
                    break;
                }
                let (caption, value) = if *control == InspectorControl::Text {
                    ("TEXTO:", params.text.as_str())
                } else {
                    ("DESTINO:", params.ingest.as_str())
                };
                draw_text(pixels, width, height, 804, y, 1, DARK, caption, 936);
                let field = (804, y + 10, 132, 14);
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
                    clip_line(value, 21)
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
        }
    }
}

/// Node-graph view (mode Nodos): dark canvas with typed ports, orthogonal
/// wires, collapsible subgraph frames, palette/search header, grid snap and
/// bitmap thumbnails on each node.
fn draw_graph_panel(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    snapshot: &UiSnapshot,
    regions: &mut Vec<HotRegion>,
    graph_nodes: &mut Vec<(u64, i32, i32)>,
) {
    let graph = &snapshot.graph;
    bevel(
        pixels,
        width,
        height,
        CENTER_PANEL.0,
        CENTER_PANEL.1,
        CENTER_PANEL.2,
        CENTER_PANEL.3,
        FACE,
    );
    small_button(
        pixels,
        width,
        height,
        GRAPH_PRESET_BUTTON,
        "PRESET 1 MIN",
        false,
        FACE,
        DARK,
        regions,
        UiHit::GraphPreset,
    );
    // Palette category filters and search field occupy the header row.
    for (category, rect) in GRAPH_CAT_BUTTONS {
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
    let search = GRAPH_SEARCH_RECT;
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
    draw_text(
        pixels,
        width,
        height,
        search.0 + 4,
        search.1 + 4,
        1,
        search_color,
        &clip_line(&search_text, 43),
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

    rectangle(
        pixels,
        width,
        height,
        GRAPH_ORIGIN.0,
        GRAPH_ORIGIN.1,
        GRAPH_PANEL_W,
        GRAPH_PANEL_H,
        CANVAS_BG,
    );
    outline(
        pixels,
        width,
        height,
        GRAPH_ORIGIN.0,
        GRAPH_ORIGIN.1,
        GRAPH_PANEL_W,
        GRAPH_PANEL_H,
        SHADOW,
    );
    // Faint 24px grid so node dragging has a visible reference.
    for grid_y in (GRAPH_ORIGIN.1 + 12..GRAPH_ORIGIN.1 + GRAPH_PANEL_H - 2).step_by(24) {
        for grid_x in (GRAPH_ORIGIN.0 + 12..GRAPH_ORIGIN.0 + GRAPH_PANEL_W - 2).step_by(24) {
            rectangle(pixels, width, height, grid_x, grid_y, 1, 1, 0x002a_343e);
        }
    }
    // Grid snap toggle in the top-right corner of the canvas; pushed before
    // nodes so a node dragged over it keeps priority.
    small_button(
        pixels,
        width,
        height,
        GRAPH_SNAP_BUTTON,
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
            GRAPH_ORIGIN.0 + 10,
            GRAPH_ORIGIN.1 + 10,
            1,
            MOCK_TEXT,
            "GRAFO VACIO - PULSA PRESET 1 MIN",
            GRAPH_ORIGIN.0 + GRAPH_PANEL_W - 10,
        );
    } else {
        // Subgraph frames and titles (drawn under wires and nodes).
        for subgraph in &graph.subgraphs {
            let Some((bx, by, bw, bh)) = subgraph_bounds(graph, subgraph.id) else {
                continue;
            };
            let sx = GRAPH_ORIGIN.0 + bx;
            let sy = GRAPH_ORIGIN.1 + by;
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
                GRAPH_ORIGIN.0 + ox + 2,
                GRAPH_ORIGIN.1 + oy + 2,
                GRAPH_ORIGIN.0 + ix + 2,
                GRAPH_ORIGIN.1 + iy + 2,
                port_kind_color(kind),
            );
        }

        // Nodes with typed port squares; body hit is pushed before ports so the
        // smaller port targets win the reverse-order hit test.
        for node in &graph.nodes {
            if !node_visible(node, graph) {
                continue;
            }
            let nx = GRAPH_ORIGIN.0 + node.x;
            let ny = GRAPH_ORIGIN.1 + node.y;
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
            draw_node_thumbnail(
                pixels,
                width,
                height,
                node.kind,
                nx + NODE_WIDTH - 22,
                ny + 2,
                availability,
            );
            let (label, color) = match availability {
                NodeAvailability::Live => (availability.label_es(), GREEN),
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
                let sx = GRAPH_ORIGIN.0 + px;
                let sy = GRAPH_ORIGIN.1 + py;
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
                let sx = GRAPH_ORIGIN.0 + px;
                let sy = GRAPH_ORIGIN.1 + py;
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
            let Some((bx, by, bw, _)) = subgraph_bounds(graph, subgraph.id) else {
                continue;
            };
            let bx = bx + bw - 20;
            let rect = (GRAPH_ORIGIN.0 + bx, GRAPH_ORIGIN.1 + by + 2, 18, 10);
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
            GRAPH_ORIGIN.0 + min_x,
            GRAPH_ORIGIN.1 + min_y,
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
        GRAPH_ORIGIN.0 + 6,
        GRAPH_ORIGIN.1 + GRAPH_PANEL_H - 10,
        1,
        status_color,
        &clip_line(&snapshot.graph_status, 78),
        GRAPH_ORIGIN.0 + GRAPH_PANEL_W - 6,
    );

    // Palette results overlay, drawn last so its rows win hit testing.
    if snapshot.palette_open {
        let rows = snapshot.palette_results.len().min(8);
        let overlay_x = GRAPH_SEARCH_RECT.0;
        let overlay_y = GRAPH_SEARCH_RECT.1 + GRAPH_SEARCH_RECT.3 + 2;
        let overlay_w = GRAPH_SEARCH_RECT.2;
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
        for (index, kind) in snapshot.palette_results.iter().take(rows).enumerate() {
            let row_y = overlay_y + 2 + index as i32 * 13;
            let line = format!("{} {}", kind.label_es(), kind.type_name());
            draw_text(
                pixels,
                width,
                height,
                overlay_x + 5,
                row_y + 2,
                1,
                DARK,
                &clip_line(&line, 43),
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
) {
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
    snapshot: &UiSnapshot,
    config: &ConfigState,
    regions: &mut Vec<HotRegion>,
) {
    let (mx, my, mw, mh) = MODAL_RECT;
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
        // Title bar is navy and contains light glyph pixels.
        let title_offset = 12 * NATIVE_WIDTH + 12;
        assert_eq!(rendered.pixels[title_offset], NAVY);
        let light_in_title = (22..300)
            .flat_map(|x| (17..31).map(move |y| y * NATIVE_WIDTH + x))
            .filter(|offset| rendered.pixels[*offset] == LIGHT)
            .count();
        assert!(light_in_title > 40, "title text was not drawn");

        // Buttons and widgets expose hit regions.
        let hit = |x: i32, y: i32| rendered.hitmap.hit(x, y);
        assert_eq!(hit(60, 64), Some(UiHit::Record));
        assert_eq!(hit(150, 64), Some(UiHit::Canvas(1)));
        assert_eq!(hit(215, 64), Some(UiHit::Canvas(2)));
        assert_eq!(hit(300, 64), Some(UiHit::ToggleDither));
        assert_eq!(hit(420, 64), Some(UiHit::ToggleNoise));
        assert_eq!(hit(540, 64), Some(UiHit::ToggleMock));
        assert_eq!(hit(880, 64), Some(UiHit::SaveLayout));
        assert_eq!(hit(60, 120), Some(UiHit::AddWidget(WidgetKind::Chat)));
        assert_eq!(
            hit(850, 120),
            Some(UiHit::SelectModule(UiModuleKind::Twitch))
        );
        assert_eq!(hit(640, 64), Some(UiHit::Emit));
        let widget = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| matches!(region.hit, UiHit::Widget { .. }))
            .expect("widget region was not rendered");
        let center_x = (widget.rect.x + widget.rect.width / 2.0) as i32;
        let center_y = (widget.rect.y + widget.rect.height / 2.0) as i32;
        assert!(matches!(
            hit(center_x, center_y),
            Some(UiHit::Widget { .. })
        ));
    }

    #[test]
    fn canvas_mapping_scales_window_pixels_to_canvas_pixels() {
        let snapshot = snapshot_with_widget();
        let rendered = render_ui(&snapshot);
        let canvas = rendered.hitmap.canvas_screen;
        assert!((canvas.width - 568.0).abs() <= 1.5, "w={}", canvas.width);
        assert!((canvas.height - 320.0).abs() <= 1.0);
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
        assert!((canvas.width - 180.0).abs() <= 1.5, "w={}", canvas.width);
        assert!((canvas.height - 320.0).abs() <= 1.0);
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
        let hit = |x: i32, y: i32| rendered.hitmap.hit(x, y);
        // Twitch card (first) sits at MODULE_X,MODULE_Y: the compact CFG button
        // lives at its top-right corner, the ON/OFF toggle only on Live modules
        // and the card body selects the module.
        assert_eq!(
            hit(MODULE_X + MODULE_W - 17, MODULE_Y + 11),
            Some(UiHit::ModuleConfig(UiModuleKind::Twitch))
        );
        assert_eq!(
            hit(MODULE_X + 35, MODULE_Y + 43),
            Some(UiHit::ModuleToggle(UiModuleKind::Twitch))
        );
        assert_eq!(
            hit(MODULE_X + 40, MODULE_Y + 26),
            Some(UiHit::SelectModule(UiModuleKind::Twitch))
        );
        // SRT card (fifth) is Contract: no toggle (its body selects instead)
        // and CFG is still reachable.
        let srt_y = MODULE_Y + 4 * MODULE_STEP;
        assert_eq!(
            hit(MODULE_X + 30, srt_y + 42),
            Some(UiHit::SelectModule(UiModuleKind::Srt))
        );
        assert_eq!(
            hit(MODULE_X + MODULE_W - 17, srt_y + 11),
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
    fn left_tabs_switch_panel_content_and_layers_actions_are_hittable() {
        let mut core = UiCore::default();
        let first = core.add_widget(WidgetKind::Chat).unwrap();
        let second = core.add_widget(WidgetKind::Alert).unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        let hit = |x: i32, y: i32| rendered.hitmap.hit(x, y);
        // Default tab is AGREGAR: palette buttons.
        assert_eq!(hit(60, 120), Some(UiHit::AddWidget(WidgetKind::Chat)));
        assert_eq!(hit(30, 112), Some(UiHit::LeftTab(LeftTab::Scenes)));
        assert_eq!(hit(77, 112), Some(UiHit::LeftTab(LeftTab::Layers)));
        assert_eq!(hit(124, 112), Some(UiHit::LeftTab(LeftTab::Add)));

        core.apply(UiCoreEvent::SelectLeftTab(LeftTab::Layers))
            .unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        let hit = |x: i32, y: i32| rendered.hitmap.hit(x, y);
        // Top row shows the highest z widget (the last added, `second`).
        assert_eq!(hit(88, 140), Some(UiHit::LayerUp(second)));
        assert_eq!(hit(106, 140), Some(UiHit::LayerDown(second)));
        assert_eq!(hit(126, 140), Some(UiHit::LayerVisible(second)));
        assert_eq!(hit(144, 140), Some(UiHit::LayerLock(second)));
        assert_eq!(hit(40, 130), Some(UiHit::Widget { id: second }));

        core.apply(UiCoreEvent::SelectLeftTab(LeftTab::Scenes))
            .unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        assert_eq!(
            rendered.hitmap.hit(40, 130),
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
            2,
            "canvas widgets remain; scene tab adds a Scene hit"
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
            .find(|region| region.hit == UiHit::Widget { id })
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
        let snapshot = UiSnapshot::from_core(&core);
        assert_eq!(snapshot.active_outputs, 0);
        assert!(snapshot.mic_muted);
        assert!(!snapshot.system_muted);
        let rendered = render_ui(&snapshot);
        let hit = |x: i32, y: i32| rendered.hitmap.hit(x, y);
        // Mixer lives on the left half of the bottom bar.
        assert_eq!(hit(189, 463), Some(UiHit::MuteMic));
        assert_eq!(hit(189, 483), Some(UiHit::MuteSystem));
        // The status text must carry the numeric count, never a raw `false`.
        let status = rendered_status_line(&snapshot);
        assert!(status.contains("ACTIVAS"), "status was {status:?}");
        assert!(!status.contains("false"), "raw boolean leaked: {status}");
        assert!(status.contains("CPU "), "status was {status:?}");
        assert!(status.contains("GPU "), "status was {status:?}");
        assert!(status.contains("BITRATE "), "status was {status:?}");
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
        let hit = |x: i32, y: i32| rendered.hitmap.hit(x, y);
        // Inside the modal, clicking the title bar/background exposes no
        // underlying UI hit; only explicit config actions are reachable.
        assert_eq!(hit(MODAL_RECT.0 + 20, MODAL_RECT.1 + 4), None);
        let close_x = MODAL_RECT.0 + MODAL_RECT.2 - 12 - 48;
        let close_y = MODAL_RECT.1 + MODAL_RECT.3 - 26 + 9;
        assert_eq!(hit(close_x, close_y), Some(UiHit::ConfigClose));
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
        let mut core = UiCore::default();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        let hit = |x: i32, y: i32| rendered.hitmap.hit(x, y);
        assert_eq!(
            hit(MODE_RAPIDO_BUTTON.0 + 10, MODE_RAPIDO_BUTTON.1 + 10),
            Some(UiHit::ViewMode(ViewMode::Rapido))
        );
        assert_eq!(
            hit(MODE_NODOS_BUTTON.0 + 10, MODE_NODOS_BUTTON.1 + 10),
            Some(UiHit::ViewMode(ViewMode::Nodos))
        );
        // Rapido has no graph panel.
        assert_eq!(rendered.hitmap.graph_panel.width, 0.0);

        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        assert!(rendered.hitmap.graph_panel.width > 0.0);
        let hit = |x: i32, y: i32| rendered.hitmap.hit(x, y);
        assert_eq!(
            hit(GRAPH_PRESET_BUTTON.0 + 10, GRAPH_PRESET_BUTTON.1 + 6),
            Some(UiHit::GraphPreset)
        );
        let region = |pred: &dyn Fn(UiHit) -> bool| {
            rendered
                .hitmap
                .regions
                .iter()
                .find(|region| pred(region.hit))
                .map(|region| {
                    (
                        (region.rect.x + region.rect.width / 2.0) as i32,
                        (region.rect.y + region.rect.height / 2.0) as i32,
                    )
                })
        };
        // Node body and an output port (node 1 = PANTALLA, video out).
        let (nx, ny) = region(&|hit| hit == UiHit::GraphNode(1)).expect("node 1 hit");
        assert_eq!(hit(nx, ny), Some(UiHit::GraphNode(1)));
        let (ox, oy) = region(&|hit| hit == UiHit::GraphPortOut { node: 1, port: 0 })
            .expect("output port hit");
        assert_eq!(hit(ox, oy), Some(UiHit::GraphPortOut { node: 1, port: 0 }));
        let (ix, iy) =
            region(&|hit| hit == UiHit::GraphPortIn { node: 4, port: 0 }).expect("input port hit");
        assert_eq!(hit(ix, iy), Some(UiHit::GraphPortIn { node: 4, port: 0 }));
        // Subgraph collapse button exists for both subgraphs.
        assert!(region(&|hit| hit == UiHit::GraphSubgraph(1)).is_some());
        assert!(region(&|hit| hit == UiHit::GraphSubgraph(2)).is_some());

        // Collapsing subgraph 2 hides its node (TikTok) from the canvas hits.
        core.apply(UiCoreEvent::ToggleSubgraph(2)).unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        assert!(!rendered
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::GraphNode(6)));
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
        let (ox, oy) = center(UiHit::GraphPortOut { node: 1, port: 0 }).expect("output port");
        assert_eq!(
            rendered.hitmap.hit(ox, oy),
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
    fn emit_button_is_enabled_only_with_a_live_output_selected() {
        let mut core = UiCore::default();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        // Disabled EMITIR still exposes the hit; the host answers honestly,
        // and its face is greyed out (SOFT) until a Live output is enabled.
        assert_eq!(rendered.hitmap.hit(640, 64), Some(UiHit::Emit));
        let interior = 58 * NATIVE_WIDTH + 605;
        assert_eq!(rendered.pixels[interior], SOFT);
        core.apply(UiCoreEvent::ToggleModule(UiModuleKind::Twitch))
            .unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        assert_eq!(
            rendered.pixels[interior], FACE,
            "enabled EMITIR uses the face bevel"
        );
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
        let hit = |x: i32, y: i32| rendered.hitmap.hit(x, y);
        let center = |rect: (i32, i32, i32, i32)| (rect.0 + rect.2 / 2, rect.1 + rect.3 / 2);
        // Four category filters and the search box live in the graph header.
        for (category, rect) in GRAPH_CAT_BUTTONS {
            let (x, y) = center(rect);
            assert_eq!(hit(x, y), Some(UiHit::GraphPaletteCategory(category)));
        }
        let (sx, sy) = center(GRAPH_SEARCH_RECT);
        assert_eq!(hit(sx, sy), Some(UiHit::GraphSearch));
        let (nx, ny) = center(GRAPH_SNAP_BUTTON);
        assert_eq!(hit(nx, ny), Some(UiHit::GraphSnap));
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
        let region = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::GraphPaletteAdd(chat))
            .expect("chat palette row");
        let (rx, ry) = (
            (region.rect.x + region.rect.width / 2.0) as i32,
            (region.rect.y + region.rect.height / 2.0) as i32,
        );
        assert_eq!(
            rendered.hitmap.hit(rx, ry),
            Some(UiHit::GraphPaletteAdd(chat))
        );
    }

    #[test]
    fn graph_marquee_selection_renders_high_contrast_outlines() {
        let mut snapshot = graph_snapshot();
        snapshot.marquee = Some((150, 110, 190, 170));
        let rendered = render_ui(&snapshot);
        // Dotted rectangle perimeter starts at the origin and bottom-left.
        let x = GRAPH_ORIGIN.0 + 150;
        let y = GRAPH_ORIGIN.1 + 110;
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
            rendered.hitmap.hit(MODULE_X + MODULE_W - 17, MODULE_Y + 11),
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
        assert_eq!(
            rendered.hitmap.hit(MODULE_X + MODULE_W - 17, MODULE_Y + 11),
            None
        );

        // GRABAR MKV (4): ingest field plus a GREEN local state row.
        core.apply(UiCoreEvent::SelectNode(4)).unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        let hits = inspector_hits(&rendered);
        assert_eq!(hits, vec![UiHit::InspectorFocus(InspectorControl::Ingest)]);
        let state_green = (131..139)
            .flat_map(|y| (804..936).map(move |x| y * NATIVE_WIDTH + x))
            .filter(|offset| rendered.pixels[*offset] == GREEN)
            .count();
        assert!(state_green > 10, "missing local state row ({state_green})");

        // TIKTOK (6): ingest field plus a NAVY contract state row.
        core.apply(UiCoreEvent::SelectNode(6)).unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        let state_navy = (131..139)
            .flat_map(|y| (804..936).map(move |x| y * NATIVE_WIDTH + x))
            .filter(|offset| rendered.pixels[*offset] == NAVY)
            .count();
        assert!(state_navy > 10, "missing contract state row ({state_navy})");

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
        let header_navy = (97..104)
            .flat_map(|y| (804..900).map(move |x| y * NATIVE_WIDTH + x))
            .filter(|offset| rendered.pixels[*offset] == NAVY)
            .count();
        assert!(header_navy > 10, "inspector header was not painted");
    }

    #[test]
    fn inspector_focus_draws_light_outline_around_the_edit_field() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        core.apply(UiCoreEvent::SelectNode(4)).unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        // The focus outline sits one pixel outside the ingest field box.
        let top_edge_light = |rendered: &RenderedUi| -> usize {
            (803..=936)
                .filter(|x| rendered.pixels[159 * NATIVE_WIDTH + *x as usize] == LIGHT)
                .count()
        };
        assert_eq!(top_edge_light(&rendered), 0);
        core.apply(UiCoreEvent::ToggleNodeIngestFocus(4)).unwrap();
        let rendered = render_ui(&UiSnapshot::from_core(&core));
        assert!(top_edge_light(&rendered) > 100);
        let left_edge_light = (159..=174)
            .filter(|y| rendered.pixels[*y as usize * NATIVE_WIDTH + 803] == LIGHT)
            .count();
        assert!(left_edge_light > 10);
    }
}
