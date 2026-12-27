use liucast_core::{Point, Rect};
use liucast_ui_core::{UiModuleKind, UiModuleState};
use liucast_widget::{CanvasSpec, WidgetKind};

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
    Win32(win32::Win32Backend),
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
                inner: NativeInner::Win32(backend),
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
const SAVE_BUTTON: (i32, i32, i32, i32) = (836, 51, 104, 26);

const PALETTE_X: i32 = 24;
const PALETTE_Y: i32 = 116;
const PALETTE_W: i32 = 132;
const PALETTE_H: i32 = 34;
const PALETTE_STEP: i32 = 44;

const MODULE_X: i32 = 804;
const MODULE_Y: i32 = 116;
const MODULE_W: i32 = 132;
const MODULE_H: i32 = 56;
const MODULE_STEP: i32 = 61;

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
    Canvas(u64),
    ToggleDither,
    ToggleNoise,
    ToggleMock,
    SaveLayout,
    AddWidget(WidgetKind),
    Module(UiModuleKind),
    Widget { id: u64 },
    Grip { id: u64 },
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

fn module_state_label(state: UiModuleState) -> (&'static str, u32) {
    match state {
        UiModuleState::Live => ("LIVE", GREEN),
        UiModuleState::Contract => ("CONTRACT", NAVY),
        UiModuleState::Unavailable => ("UNAVAIL", RED),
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

    // Left panel: widget palette.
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
    draw_text(&mut pixels, width, height, 24, 99, 2, NAVY, "WIDGETS", 160);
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

    // Right panel: platform/protocol modules with explicit states.
    bevel(
        &mut pixels,
        width,
        height,
        RIGHT_PANEL.0,
        RIGHT_PANEL.1,
        RIGHT_PANEL.2,
        RIGHT_PANEL.3,
        FACE,
    );
    draw_text(&mut pixels, width, height, 804, 99, 2, NAVY, "SALIDAS", 944);
    for (index, module) in snapshot.modules.iter().enumerate() {
        let rect = (
            MODULE_X,
            MODULE_Y + index as i32 * MODULE_STEP,
            MODULE_W,
            MODULE_H,
        );
        bevel(
            &mut pixels,
            width,
            height,
            rect.0,
            rect.1,
            rect.2,
            rect.3,
            SOFT,
        );
        let name = module.kind.name().to_uppercase();
        draw_text(
            &mut pixels,
            width,
            height,
            rect.0 + 6,
            rect.1 + 5,
            2,
            DARK,
            &name,
            rect.0 + rect.2 - 4,
        );
        let (state_text, state_color) = module_state_label(module.state);
        draw_text(
            &mut pixels,
            width,
            height,
            rect.0 + 6,
            rect.1 + 22,
            1,
            state_color,
            state_text,
            rect.0 + rect.2 - 4,
        );
        let (line_one, line_two) = wrap_two_lines(&module.detail, 20);
        draw_text(
            &mut pixels,
            width,
            height,
            rect.0 + 6,
            rect.1 + 33,
            1,
            SHADOW,
            &line_one,
            rect.0 + rect.2 - 4,
        );
        if !line_two.is_empty() {
            draw_text(
                &mut pixels,
                width,
                height,
                rect.0 + 6,
                rect.1 + 42,
                1,
                SHADOW,
                &line_two,
                rect.0 + rect.2 - 4,
            );
        }
        regions.push(HotRegion {
            rect: Rect::new(
                f64::from(rect.0),
                f64::from(rect.1),
                f64::from(rect.2),
                f64::from(rect.3),
            ),
            hit: UiHit::Module(module.kind),
        });
    }
    if snapshot.modules.is_empty() {
        draw_text(
            &mut pixels,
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

    // Center panel: preview canvas with widgets.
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
    let spec = snapshot
        .canvases
        .iter()
        .find(|canvas| canvas.id == snapshot.active_canvas)
        .cloned()
        .unwrap_or_else(|| CanvasSpec::landscape_1080p(snapshot.active_canvas));
    let canvas_screen = fit_canvas(spec.width, spec.height, available);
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

    for widget in &snapshot.layout.widgets {
        if !widget.enabled {
            continue;
        }
        let Some(placement) = widget.placement(snapshot.active_canvas) else {
            continue;
        };
        if !placement.visible {
            continue;
        }
        let wx = cx as f64 + placement.rect.x * f64::from(spec.width) * scale_x;
        let wy = cy as f64 + placement.rect.y * f64::from(spec.height) * scale_y;
        let ww = (placement.rect.width * f64::from(spec.width) * scale_x).round() as i32;
        let wh = (placement.rect.height * f64::from(spec.height) * scale_y).round() as i32;
        let wx = wx.round() as i32;
        let wy = wy.round() as i32;
        let ww = ww.max(10);
        let wh = wh.max(10);
        bevel(&mut pixels, width, height, wx, wy, ww, wh, FACE);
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
    }

    // Bottom bar: recording indicator, status, telemetry, shortcut help.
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
        24,
        444,
        8,
        56,
        if snapshot.recording { RED } else { GREEN },
    );
    let status: String = snapshot.status.chars().take(140).collect();
    draw_text(&mut pixels, width, height, 42, 448, 1, DARK, &status, 936);
    let live_modules = snapshot
        .modules
        .iter()
        .filter(|module| module.state == UiModuleState::Live)
        .count();
    let telemetry = format!(
        "{} {} | SALIDAS {} LIVE, {} ACTIVAS | DROPS {} | BYTES {}",
        snapshot.target_os,
        snapshot.target_arch,
        live_modules,
        snapshot.outputs_streaming,
        snapshot.packets_dropped,
        snapshot.bytes_written
    );
    draw_text(
        &mut pixels,
        width,
        height,
        42,
        464,
        1,
        DARK,
        &telemetry,
        936,
    );
    let canvas_info = format!(
        "LIENZO {} {}x{} | WIDGETS {} | {}",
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
    );
    draw_text(
        &mut pixels,
        width,
        height,
        42,
        478,
        1,
        DARK,
        &canvas_info,
        936,
    );
    draw_text(
        &mut pixels,
        width,
        height,
        42,
        492,
        1,
        SHADOW,
        "CLIC: BOTON | ARRASTRA: MOVER | ESQUINA: REDIMIR | F1 GUARDAR F2 TRAMA F3 RUIDO F4 MOCK F5 GRABAR ESC SALIR",
        936,
    );

    // Classic dither/noise pass over flat panel faces.
    if snapshot.chrome.dither_enabled || snapshot.chrome.noise_enabled {
        for (x, y) in (16..944)
            .step_by(4)
            .flat_map(|x| (88..508).step_by(4).map(move |y| (x, y)))
        {
            let offset = y * width + x;
            if pixels[offset] == FACE && snapshot.chrome.dither_at(x as u32, y as u32) {
                pixels[offset] = SOFT;
            } else if pixels[offset] == FACE && snapshot.chrome.noise_at(x as u32, y as u32) {
                pixels[offset] = 0x00bc_bcbc;
            }
        }
    }

    let hitmap = HitMap {
        regions,
        canvas_screen,
        canvas_width: f64::from(spec.width),
        canvas_height: f64::from(spec.height),
    };
    RenderedUi { pixels, hitmap }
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
    use liucast_ui_core::{UiCore, UiCoreEvent};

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
        assert_eq!(hit(850, 120), Some(UiHit::Module(UiModuleKind::Twitch)));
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
}
