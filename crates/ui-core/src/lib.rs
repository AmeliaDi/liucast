//! Platform-independent studio UI state built on `StudioController` and
//! `liucast-widget`. Native backends consume snapshots and never own media,
//! credentials, or network sessions. Graph snap and the typed palette catalog
//! are Blood rules; this crate only maps the returned indices onto `NodeKind`.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use liucast_control::{ControlError, StudioController, StudioProfile, TelemetrySnapshot};
use liucast_core::{Rect, SceneId, Source, SourceKind};
use liucast_encoding::{parse_json, to_json, JsonValue};
use liucast_graph::{
    CaptureNodeKind, FilterKind, Graph, GraphEdge, NodeAvailability, NodeKind, NodeThumbnail,
    OutputNodeKind, WidgetNodeKind, GRAPH_MAX_X, GRAPH_MAX_Y, NODE_HEIGHT, NODE_WIDTH,
};
use liucast_platform::{PlatformKind, PlatformRegistry};
use liucast_widget::{
    CanvasId, CanvasSpec, EventBus, EventOrigin, EventSource, EventTopic, MockConnector,
    NormalizedRect, SnapResult, Widget, WidgetCanvas, WidgetError, WidgetEvent, WidgetKind,
    WidgetLayout, WidgetPayload, WidgetPlacement,
};

mod modules;
pub use liucast_graph as graph;
pub use modules::{UiModuleKind, UiModuleState, UiModuleStatus};

pub const CANVAS_LANDSCAPE: CanvasId = 1;
pub const CANVAS_PORTRAIT: CanvasId = 2;

/// Origin of the bitmap painted in a preview monitor.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PreviewSource {
    /// No capture running: the renderer paints an explicit "SIN SENAL".
    #[default]
    None,
    /// Synthetic pattern drawn by the renderer (clearly labelled `MOCK`).
    Mock,
    /// Last real frame published by the pipeline (`CAPTURA REAL`).
    Real,
}

impl PreviewSource {
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::None => "SIN SENAL",
            Self::Mock => "PREVIA MOCK",
            Self::Real => "CAPTURA REAL",
        }
    }
}

/// Downscaled frame buffer for one monitor, packed `0x00RRGGBB` row-major.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PreviewSlot {
    pub source: PreviewSource,
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<Vec<u32>>,
}

impl PreviewSlot {
    pub fn is_real(&self) -> bool {
        self.source == PreviewSource::Real && !self.pixels.is_empty()
    }

    pub fn pixel_at(&self, x: u32, y: u32) -> Option<u32> {
        if x >= self.width || y >= self.height {
            return None;
        }
        self.pixels.get((y * self.width + x) as usize).copied()
    }

    /// Releases this frame; snapshots may still share its immutable storage.
    pub fn clear(&mut self) {
        self.source = PreviewSource::None;
        self.seq = 0;
        self.width = 0;
        self.height = 0;
        self.pixels = Arc::default();
    }
}

/// Two independent canvas frames (16:9 and 9:16) for one studio bus.
/// PREVIEW and PROGRAM each own a separate instance.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PreviewState {
    pub landscape: PreviewSlot,
    pub portrait: PreviewSlot,
}

impl PreviewState {
    pub fn slot(&self, canvas: CanvasId) -> &PreviewSlot {
        match canvas {
            CANVAS_LANDSCAPE => &self.landscape,
            CANVAS_PORTRAIT => &self.portrait,
            _ => &self.landscape,
        }
    }

    pub fn slot_mut(&mut self, canvas: CanvasId) -> &mut PreviewSlot {
        match canvas {
            CANVAS_PORTRAIT => &mut self.portrait,
            _ => &mut self.landscape,
        }
    }
}

/// Studio state shared by native shells. `graph` and `preview` on the main
/// snapshot are the editable PREVIEW; these committed values belong to PROGRAM.
/// Panel dimensions and graph viewport are expressed in logical UI pixels.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StudioMonitor {
    #[default]
    Final,
    Widget,
    Node,
    Cable(GraphEdge),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PreviewHealth {
    pub saturated: bool,
    pub stalled: bool,
    pub filters_bypassed: bool,
    pub widgets_degraded: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StudioControl {
    Monitor(StudioMonitor),
    PinInput { node: u64, port: u8 },
    ToggleGuides,
    ToggleDensity,
    CycleScale,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StudioWorkspace {
    pub monitor: StudioMonitor,
    pub guides: bool,
    pub compact: bool,
    pub scale_percent: u16,
    pub preview_health: PreviewHealth,
    pub program_health: PreviewHealth,
    pub graph_zoom_percent: u16,
    pub graph_pan_x: i32,
    pub graph_pan_y: i32,
    pub left_panel_width: u16,
    pub right_panel_width: u16,
    pub monitor_height: u16,
    pub sidebar_offsets: [u16; 2],
    pub setup_open: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub preview_dirty: bool,
    /// False until the output pipeline supports a real timed video blend.
    pub fade_available: bool,
    pub program_graph: Graph,
    pub program_node_params: BTreeMap<u64, NodeParams>,
    pub program_preview: PreviewState,
}

impl Default for StudioWorkspace {
    fn default() -> Self {
        Self {
            monitor: StudioMonitor::Final,
            guides: false,
            compact: false,
            scale_percent: 100,
            preview_health: PreviewHealth::default(),
            program_health: PreviewHealth::default(),
            graph_zoom_percent: 100,
            graph_pan_x: 0,
            graph_pan_y: 0,
            left_panel_width: 180,
            right_panel_width: 220,
            monitor_height: 160,
            sidebar_offsets: [0, 0],
            setup_open: false,
            can_undo: false,
            can_redo: false,
            preview_dirty: false,
            fade_available: false,
            program_graph: Graph::preset_local_mkv_1min(),
            program_node_params: BTreeMap::new(),
            program_preview: PreviewState::default(),
        }
    }
}

/// Maximum number of reversible graph/inspector edits, excluding current state.
pub const GRAPH_HISTORY_LIMIT: usize = 64;

#[derive(Clone, Debug, Eq, PartialEq)]
struct GraphHistoryEntry {
    graph: Graph,
    node_params: BTreeMap<u64, NodeParams>,
}

struct NodeDrag {
    origin: (i32, i32),
    nodes: Vec<(u64, i32, i32)>,
    x_limits: (i32, i32),
    y_limits: (i32, i32),
    offset: (i32, i32),
}

impl NodeDrag {
    fn apply(&self, graph: &mut Graph) {
        // Both lists follow the same stable graph order during the gesture.
        let mut origins = self.nodes.iter().peekable();
        for node in &mut graph.nodes {
            if let Some(&(_, x, y)) = origins.peek().copied().filter(|origin| origin.0 == node.id) {
                node.x = x + self.offset.0;
                node.y = y + self.offset.1;
                origins.next();
            }
        }
    }
}

/// Upper bound on the preview bitmap side to keep snapshots cheap to clone.
/// Landscape preview is 640×360 and portrait is 360×640, so both sides fit in 640.
pub const PREVIEW_MAX_WIDTH: u32 = 640;
pub const PREVIEW_MAX_HEIGHT: u32 = 640;

/// Legacy view-mode identifiers retained for API compatibility.
/// `UiCore` always selects `Nodos`; hosts must not offer a mode selector.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ViewMode {
    Rapido,
    Nodos,
}

impl ViewMode {
    pub const ALL: [Self; 2] = [Self::Rapido, Self::Nodos];

    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Rapido => "RAPIDO",
            Self::Nodos => "NODOS",
        }
    }

    pub const fn toggled(self) -> Self {
        match self {
            Self::Rapido => Self::Nodos,
            Self::Nodos => Self::Rapido,
        }
    }
}

/// Snap step of the node graph grid, in graph-local pixels. The renderer draws
/// its visible lattice on the same 24px cadence.
pub const GRAPH_GRID: i32 = 24;

/// Compact node palette category used to filter the graph search list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaletteCategory {
    Entrada,
    Filtro,
    Widget,
    Salida,
}

impl PaletteCategory {
    pub const ALL: [Self; 4] = [Self::Entrada, Self::Filtro, Self::Widget, Self::Salida];

    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Entrada => "ENTRADA",
            Self::Filtro => "FILTRO",
            Self::Widget => "WIDGET",
            Self::Salida => "SALIDA",
        }
    }

    /// Node kinds offered by this category in deterministic order.
    pub fn kinds(self) -> Vec<NodeKind> {
        let category = match self {
            Self::Entrada => 0,
            Self::Filtro => 1,
            Self::Widget => 2,
            Self::Salida => 3,
        };
        if let Ok(indices) = liucast_blood::studio_palette_catalog(category) {
            // The reference C catalog lists the original sources as a sequential
            // prefix [0..n) into `kinds_local`. Kinds added on the Rust side
            // after that prefix (e.g. the V4L2 webcam) are unknown to the
            // catalog, so append them to keep new palette entries reachable
            // without shadowing the originals the catalog already reports.
            let local = self.kinds_local();
            let known = indices.len().min(local.len());
            let mut mapped: Vec<NodeKind> = indices
                .into_iter()
                .filter_map(|index| local.get(index as usize).copied())
                .collect();
            mapped.extend(local.into_iter().skip(known));
            if !mapped.is_empty() {
                return mapped;
            }
        }
        self.kinds_local()
    }

    fn kinds_local(self) -> Vec<NodeKind> {
        match self {
            Self::Entrada => vec![
                NodeKind::Capture(CaptureNodeKind::WaylandPortal),
                NodeKind::Capture(CaptureNodeKind::PipeWire),
                NodeKind::Capture(CaptureNodeKind::DrmKms),
                NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
                NodeKind::Capture(CaptureNodeKind::AlsaAudio),
                NodeKind::Capture(CaptureNodeKind::V4l2Webcam),
            ],
            Self::Filtro => vec![
                NodeKind::Filter(FilterKind::ColorDitherNoise),
                NodeKind::Filter(FilterKind::AudioMix),
                NodeKind::Filter(FilterKind::Lut),
                NodeKind::Filter(FilterKind::ChromaKey),
            ],
            Self::Widget => WidgetNodeKind::ALL
                .iter()
                .map(|kind| NodeKind::Widget(*kind))
                .collect(),
            Self::Salida => OutputNodeKind::ALL
                .iter()
                .map(|kind| NodeKind::Output(*kind))
                .collect(),
        }
    }
}

/// Editable per-node parameters driven by the contextual inspector. Values are
/// kept in integer units so snapshots stay deterministic and `Eq`-friendly.
/// Every field maps 1:1 to a key persisted on the node through
/// [`crate::UiCore::apply`] (`GraphNode::params`), so designs round-trip
/// through `.lcg`/JSON without losing inspector edits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NodeParams {
    /// `CAMARA` crop percentage (`0..=100`).
    pub crop_percent: u8,
    /// `CAMARA` scale in tenths (`10` = `1.0x`, range `10..=40`).
    pub scale_tenths: u8,
    /// `MEZCLADOR`/`MIC` gain in dB (`-60..=12`).
    pub gain_db: i8,
    /// `MEZCLADOR`/`MIC` channel mute.
    pub mute: bool,
    /// Widget offline/mock rendering toggle.
    pub mock: bool,
    /// `TEXTO` widget body.
    pub text: String,
    /// `SALIDA` destination URL or local file name.
    pub ingest: String,
    // --- Video capture -------------------------------------------------
    /// Capture source/node selector (portal, pipewire node, DRM connector...).
    pub source: String,
    /// Requested capture width in pixels (`640..=3840`).
    pub width: u32,
    /// Requested capture height in pixels (`360..=2160`).
    pub height: u32,
    /// Requested capture frame rate (`1..=120`).
    pub fps: u32,
    /// Pixel format: `0=BGRA8`, `1=NV12`, `2=YUYV`.
    pub format: u8,
    /// Per-edge crop percentages (`0..=100`).
    pub crop_left: u8,
    pub crop_right: u8,
    pub crop_top: u8,
    pub crop_bottom: u8,
    /// Scaler: `0=nearest`, `1=bilinear`, `2=bicubic`.
    pub scale_mode: u8,
    /// Rotation in degrees: `0`, `90`, `180` or `270`.
    pub rotation: u16,
    // --- Audio ---------------------------------------------------------
    /// ALSA/PipeWire device selector.
    pub device: String,
    /// Noise gate toggle.
    pub noise_gate: bool,
    /// Noise gate threshold in dB (`-60..=0`).
    pub gate_threshold_db: i8,
    /// Soft limiter (anti-clipping) toggle.
    pub soft_limiter: bool,
    /// Sidechain ducking toggle (music drops while the mic speaks).
    pub ducking: bool,
    /// Ducking attenuation in dB (`0..=30`).
    pub duck_db: u8,
    // --- Color filter --------------------------------------------------
    /// `0=BT.709`, `1=BT.2020`.
    pub colorspace: u8,
    /// `0=limitado`, `1=completo`.
    pub range: u8,
    /// Ordered dither matrix: `0=4x4`, `1=8x8`.
    pub bayer: u8,
    /// Subtle noise toggle.
    pub noise: bool,
    /// Noise intensity percentage (`0..=100`).
    pub noise_intensity: u8,
    /// Transfer function: `0=SDR`, `1=PQ`, `2=HLG`.
    pub transfer: u8,
    // --- LUT ------------------------------------------------------------
    /// `.cube` LUT file path.
    pub lut_file: String,
    /// LUT intensity percentage (`0..=100`).
    pub lut_intensity: u8,
    /// LUT input space: `0=LOG`, `1=REC709`.
    pub lut_space_in: u8,
    /// LUT output space: `0=LOG`, `1=REC709`.
    pub lut_space_out: u8,
    /// Order relative to TRAMA/RUIDO: `0=antes`, `1=despues`.
    pub lut_order: u8,
    /// Tetrahedral interpolation (vs. trilinear).
    pub lut_tetrahedral: bool,
    /// A/B comparison toggle in the preview monitor.
    pub lut_compare: bool,
    // --- Chroma/Luma key ------------------------------------------------
    /// Key color in `#RRGGBB` form.
    pub key_color: String,
    /// Key tolerance percentage (`0..=100`).
    pub key_similarity: u8,
    /// Key feather percentage (`0..=100`).
    pub key_smoothness: u8,
    /// Spill suppression percentage (`0..=100`).
    pub key_spill: u8,
    /// Luma preserve percentage for spill (`0..=100`).
    pub key_luma_preserve: u8,
    /// Black clip level (`0..=255`).
    pub key_clip_black: u8,
    /// White clip level (`0..=255`).
    pub key_clip_white: u8,
    /// Show the matte as an opaque greyscale mask.
    pub key_mask_view: bool,
    /// Additional luma key stage.
    pub luma_key: bool,
    /// Luma key threshold percentage (`0..=100`).
    pub luma_threshold: u8,
    // --- Widget --------------------------------------------------------
    /// Widget position X in canvas percent (`0..=100`).
    pub pos_x: u16,
    /// Widget position Y in canvas percent (`0..=100`).
    pub pos_y: u16,
    /// Widget width in canvas percent (`5..=100`).
    pub size_w: u16,
    /// Widget height in canvas percent (`5..=100`).
    pub size_h: u16,
    /// Widget opacity (`10..=100`).
    pub opacity: u8,
    /// Retro palette slot: `0=blanco`, `1=negro`, `2=cian`, `3=verde`,
    /// `4=amarillo`, `5=rojo`, `6=navy`.
    pub color: u8,
    /// Retro 1px border toggle.
    pub border: bool,
    /// Snap to the 16:9 / 9:16 safe areas toggle.
    pub safe_snap: bool,
    /// Number of times the offline `PROBAR` trigger fired for this widget.
    pub mock_trigger: u32,
    // --- Output --------------------------------------------------------
    /// Encoder: `0=H264`, `1=HEVC`, `2=AV1`, `3=AAC`, `4=OPUS`.
    pub codec: u8,
    /// Video bitrate in kbps (`500..=50000`, default `6000`).
    pub bitrate_kbps: u16,
    /// Output frame rate (`1..=120`, default `60`).
    pub out_fps: u8,
    /// Keyframe interval in frames (`1..=600`, default `120`).
    pub idr_interval: u16,
    /// Last offline preflight result (`true` = destination and state OK).
    pub preflight: bool,
}

fn parse_clamped(value: &str, min: i64, max: i64) -> Option<i64> {
    value
        .trim()
        .parse::<i64>()
        .ok()
        .map(|parsed| parsed.clamp(min, max))
}

fn parse_bool(value: &str) -> bool {
    matches!(value.trim(), "true" | "1" | "ON" | "on")
}

impl NodeParams {
    /// Serialized value of the parameter backing `key`, using the same keys as
    /// [`InspectorControl::param_key`]. Returns `None` for unknown keys.
    pub fn value_for(&self, key: &str) -> Option<String> {
        Some(match key {
            "crop_percent" => self.crop_percent.to_string(),
            "scale_tenths" => self.scale_tenths.to_string(),
            "gain_db" => self.gain_db.to_string(),
            "mute" => self.mute.to_string(),
            "mock" => self.mock.to_string(),
            "text" => self.text.clone(),
            "ingest" => self.ingest.clone(),
            "source" => self.source.clone(),
            "width" => self.width.to_string(),
            "height" => self.height.to_string(),
            "fps" => self.fps.to_string(),
            "format" => self.format.to_string(),
            "crop_left" => self.crop_left.to_string(),
            "crop_right" => self.crop_right.to_string(),
            "crop_top" => self.crop_top.to_string(),
            "crop_bottom" => self.crop_bottom.to_string(),
            "scale_mode" => self.scale_mode.to_string(),
            "rotation" => self.rotation.to_string(),
            "device" => self.device.clone(),
            "noise_gate" => self.noise_gate.to_string(),
            "gate_threshold_db" => self.gate_threshold_db.to_string(),
            "soft_limiter" => self.soft_limiter.to_string(),
            "ducking" => self.ducking.to_string(),
            "duck_db" => self.duck_db.to_string(),
            "colorspace" => self.colorspace.to_string(),
            "range" => self.range.to_string(),
            "bayer" => self.bayer.to_string(),
            "noise" => self.noise.to_string(),
            "noise_intensity" => self.noise_intensity.to_string(),
            "transfer" => self.transfer.to_string(),
            "lut_file" => self.lut_file.clone(),
            "lut_intensity" => self.lut_intensity.to_string(),
            "lut_space_in" => self.lut_space_in.to_string(),
            "lut_space_out" => self.lut_space_out.to_string(),
            "lut_order" => self.lut_order.to_string(),
            "lut_tetrahedral" => self.lut_tetrahedral.to_string(),
            "lut_compare" => self.lut_compare.to_string(),
            "key_color" => self.key_color.clone(),
            "key_similarity" => self.key_similarity.to_string(),
            "key_smoothness" => self.key_smoothness.to_string(),
            "key_spill" => self.key_spill.to_string(),
            "key_luma_preserve" => self.key_luma_preserve.to_string(),
            "key_clip_black" => self.key_clip_black.to_string(),
            "key_clip_white" => self.key_clip_white.to_string(),
            "key_mask_view" => self.key_mask_view.to_string(),
            "luma_key" => self.luma_key.to_string(),
            "luma_threshold" => self.luma_threshold.to_string(),
            "pos_x" => self.pos_x.to_string(),
            "pos_y" => self.pos_y.to_string(),
            "size_w" => self.size_w.to_string(),
            "size_h" => self.size_h.to_string(),
            "opacity" => self.opacity.to_string(),
            "color" => self.color.to_string(),
            "border" => self.border.to_string(),
            "safe_snap" => self.safe_snap.to_string(),
            "mock_trigger" => self.mock_trigger.to_string(),
            "codec" => self.codec.to_string(),
            "bitrate_kbps" => self.bitrate_kbps.to_string(),
            "out_fps" => self.out_fps.to_string(),
            "idr_interval" => self.idr_interval.to_string(),
            "preflight" => self.preflight.to_string(),
            _ => return None,
        })
    }

    /// Seeds one field from a serialized graph parameter, clamped to its valid
    /// range. Unknown keys and malformed values are ignored without mutating.
    pub fn set_value(&mut self, key: &str, value: &str) -> bool {
        match key {
            "crop_percent" => {
                if let Some(v) = parse_clamped(value, 0, 100) {
                    self.crop_percent = v as u8;
                }
            }
            "scale_tenths" => {
                if let Some(v) = parse_clamped(value, 10, 40) {
                    self.scale_tenths = v as u8;
                }
            }
            "gain_db" => {
                if let Some(v) = parse_clamped(value, -60, 12) {
                    self.gain_db = v as i8;
                }
            }
            "mute" => self.mute = parse_bool(value),
            "mock" => self.mock = parse_bool(value),
            "text" => self.text = value.to_string(),
            "ingest" => self.ingest = value.to_string(),
            "source" => self.source = value.to_string(),
            "width" => {
                if let Some(v) = parse_clamped(value, 640, 3840) {
                    self.width = v as u32;
                }
            }
            "height" => {
                if let Some(v) = parse_clamped(value, 360, 2160) {
                    self.height = v as u32;
                }
            }
            "fps" => {
                if let Some(v) = parse_clamped(value, 1, 120) {
                    self.fps = v as u32;
                }
            }
            "format" => {
                if let Some(v) = parse_clamped(value, 0, 2) {
                    self.format = v as u8;
                }
            }
            "crop_left" => {
                if let Some(v) = parse_clamped(value, 0, 100) {
                    self.crop_left = v as u8;
                }
            }
            "crop_right" => {
                if let Some(v) = parse_clamped(value, 0, 100) {
                    self.crop_right = v as u8;
                }
            }
            "crop_top" => {
                if let Some(v) = parse_clamped(value, 0, 100) {
                    self.crop_top = v as u8;
                }
            }
            "crop_bottom" => {
                if let Some(v) = parse_clamped(value, 0, 100) {
                    self.crop_bottom = v as u8;
                }
            }
            "scale_mode" => {
                if let Some(v) = parse_clamped(value, 0, 2) {
                    self.scale_mode = v as u8;
                }
            }
            "rotation" => {
                if let Some(v) = parse_clamped(value, 0, 270) {
                    self.rotation = v as u16;
                }
            }
            "device" => self.device = value.to_string(),
            "noise_gate" => self.noise_gate = parse_bool(value),
            "gate_threshold_db" => {
                if let Some(v) = parse_clamped(value, -60, 0) {
                    self.gate_threshold_db = v as i8;
                }
            }
            "soft_limiter" => self.soft_limiter = parse_bool(value),
            "ducking" => self.ducking = parse_bool(value),
            "duck_db" => {
                if let Some(v) = parse_clamped(value, 0, 30) {
                    self.duck_db = v as u8;
                }
            }
            "colorspace" => {
                if let Some(v) = parse_clamped(value, 0, 1) {
                    self.colorspace = v as u8;
                }
            }
            "range" => {
                if let Some(v) = parse_clamped(value, 0, 1) {
                    self.range = v as u8;
                }
            }
            "bayer" => {
                if let Some(v) = parse_clamped(value, 0, 1) {
                    self.bayer = v as u8;
                }
            }
            "noise" => self.noise = parse_bool(value),
            "noise_intensity" => {
                if let Some(v) = parse_clamped(value, 0, 100) {
                    self.noise_intensity = v as u8;
                }
            }
            "transfer" => {
                if let Some(v) = parse_clamped(value, 0, 2) {
                    self.transfer = v as u8;
                }
            }
            "lut_file" => self.lut_file = value.to_string(),
            "lut_intensity" => {
                if let Some(v) = parse_clamped(value, 0, 100) {
                    self.lut_intensity = v as u8;
                }
            }
            "lut_space_in" => {
                if let Some(v) = parse_clamped(value, 0, 1) {
                    self.lut_space_in = v as u8;
                }
            }
            "lut_space_out" => {
                if let Some(v) = parse_clamped(value, 0, 1) {
                    self.lut_space_out = v as u8;
                }
            }
            "lut_order" => {
                if let Some(v) = parse_clamped(value, 0, 1) {
                    self.lut_order = v as u8;
                }
            }
            "lut_tetrahedral" => self.lut_tetrahedral = parse_bool(value),
            "lut_compare" => self.lut_compare = parse_bool(value),
            "key_color" => self.key_color = value.to_string(),
            "key_similarity" => {
                if let Some(v) = parse_clamped(value, 0, 100) {
                    self.key_similarity = v as u8;
                }
            }
            "key_smoothness" => {
                if let Some(v) = parse_clamped(value, 0, 100) {
                    self.key_smoothness = v as u8;
                }
            }
            "key_spill" => {
                if let Some(v) = parse_clamped(value, 0, 100) {
                    self.key_spill = v as u8;
                }
            }
            "key_luma_preserve" => {
                if let Some(v) = parse_clamped(value, 0, 100) {
                    self.key_luma_preserve = v as u8;
                }
            }
            "key_clip_black" => {
                if let Some(v) = parse_clamped(value, 0, 255) {
                    self.key_clip_black = v as u8;
                }
            }
            "key_clip_white" => {
                if let Some(v) = parse_clamped(value, 0, 255) {
                    self.key_clip_white = v as u8;
                }
            }
            "key_mask_view" => self.key_mask_view = parse_bool(value),
            "luma_key" => self.luma_key = parse_bool(value),
            "luma_threshold" => {
                if let Some(v) = parse_clamped(value, 0, 100) {
                    self.luma_threshold = v as u8;
                }
            }
            "pos_x" => {
                if let Some(v) = parse_clamped(value, 0, 100) {
                    self.pos_x = v as u16;
                }
            }
            "pos_y" => {
                if let Some(v) = parse_clamped(value, 0, 100) {
                    self.pos_y = v as u16;
                }
            }
            "size_w" => {
                if let Some(v) = parse_clamped(value, 5, 100) {
                    self.size_w = v as u16;
                }
            }
            "size_h" => {
                if let Some(v) = parse_clamped(value, 5, 100) {
                    self.size_h = v as u16;
                }
            }
            "opacity" => {
                if let Some(v) = parse_clamped(value, 10, 100) {
                    self.opacity = v as u8;
                }
            }
            "color" => {
                if let Some(v) = parse_clamped(value, 0, 6) {
                    self.color = v as u8;
                }
            }
            "border" => self.border = parse_bool(value),
            "safe_snap" => self.safe_snap = parse_bool(value),
            "mock_trigger" => {
                if let Some(v) = parse_clamped(value, 0, u32::MAX as i64) {
                    self.mock_trigger = v as u32;
                }
            }
            "codec" => {
                if let Some(v) = parse_clamped(value, 0, 4) {
                    self.codec = v as u8;
                }
            }
            "bitrate_kbps" => {
                if let Some(v) = parse_clamped(value, 500, 50_000) {
                    self.bitrate_kbps = v as u16;
                }
            }
            "out_fps" => {
                if let Some(v) = parse_clamped(value, 1, 120) {
                    self.out_fps = v as u8;
                }
            }
            "idr_interval" => {
                if let Some(v) = parse_clamped(value, 1, 600) {
                    self.idr_interval = v as u16;
                }
            }
            "preflight" => self.preflight = parse_bool(value),
            _ => return false,
        }
        true
    }

    /// Applies one `-`/`+` step to the numeric control with its clamp; returns
    /// the short Spanish status detail.
    pub fn step_control(&mut self, control: InspectorControl, delta: i32) -> String {
        use InspectorControl as C;
        let clamp = |value: i64, min: i64, max: i64| value.clamp(min, max);
        match control {
            C::Crop => {
                self.crop_percent =
                    clamp(i64::from(self.crop_percent) + i64::from(delta), 0, 100) as u8;
                format!("crop {}%", self.crop_percent)
            }
            C::Scale => {
                self.scale_tenths =
                    clamp(i64::from(self.scale_tenths) + i64::from(delta), 10, 40) as u8;
                format!(
                    "escala {}.{}x",
                    self.scale_tenths / 10,
                    self.scale_tenths % 10
                )
            }
            C::Gain => {
                self.gain_db = clamp(i64::from(self.gain_db) + i64::from(delta), -60, 12) as i8;
                format!("ganancia {} dB", self.gain_db)
            }
            C::Width => {
                self.width = clamp(i64::from(self.width) + i64::from(delta), 640, 3840) as u32;
                format!("{}x{}", self.width, self.height)
            }
            C::Height => {
                self.height = clamp(i64::from(self.height) + i64::from(delta), 360, 2160) as u32;
                format!("{}x{}", self.width, self.height)
            }
            C::Fps => {
                self.fps = clamp(i64::from(self.fps) + i64::from(delta), 1, 120) as u32;
                format!("{} fps", self.fps)
            }
            C::CropLeft => {
                self.crop_left = clamp(i64::from(self.crop_left) + i64::from(delta), 0, 100) as u8;
                format!("crop izq {}%", self.crop_left)
            }
            C::CropRight => {
                self.crop_right =
                    clamp(i64::from(self.crop_right) + i64::from(delta), 0, 100) as u8;
                format!("crop der {}%", self.crop_right)
            }
            C::CropTop => {
                self.crop_top = clamp(i64::from(self.crop_top) + i64::from(delta), 0, 100) as u8;
                format!("crop arr {}%", self.crop_top)
            }
            C::CropBottom => {
                self.crop_bottom =
                    clamp(i64::from(self.crop_bottom) + i64::from(delta), 0, 100) as u8;
                format!("crop aba {}%", self.crop_bottom)
            }
            C::GateThreshold => {
                self.gate_threshold_db =
                    clamp(i64::from(self.gate_threshold_db) + i64::from(delta), -60, 0) as i8;
                format!("umbral {} dB", self.gate_threshold_db)
            }
            C::DuckAmount => {
                self.duck_db = clamp(i64::from(self.duck_db) + i64::from(delta), 0, 30) as u8;
                format!("duck {} dB", self.duck_db)
            }
            C::NoiseIntensity => {
                self.noise_intensity =
                    clamp(i64::from(self.noise_intensity) + i64::from(delta), 0, 100) as u8;
                format!("ruido {}%", self.noise_intensity)
            }
            C::LutIntensity => {
                self.lut_intensity =
                    clamp(i64::from(self.lut_intensity) + i64::from(delta), 0, 100) as u8;
                format!("lut {}%", self.lut_intensity)
            }
            C::KeySimilarity => {
                self.key_similarity =
                    clamp(i64::from(self.key_similarity) + i64::from(delta), 0, 100) as u8;
                format!("tolerancia {}%", self.key_similarity)
            }
            C::KeySmoothness => {
                self.key_smoothness =
                    clamp(i64::from(self.key_smoothness) + i64::from(delta), 0, 100) as u8;
                format!("suavizado {}%", self.key_smoothness)
            }
            C::KeySpill => {
                self.key_spill = clamp(i64::from(self.key_spill) + i64::from(delta), 0, 100) as u8;
                format!("anti-spill {}%", self.key_spill)
            }
            C::KeyLumaPreserve => {
                self.key_luma_preserve =
                    clamp(i64::from(self.key_luma_preserve) + i64::from(delta), 0, 100) as u8;
                format!("luma {}%", self.key_luma_preserve)
            }
            C::KeyClipBlack => {
                self.key_clip_black =
                    clamp(i64::from(self.key_clip_black) + i64::from(delta), 0, 255) as u8;
                format!("negro {}", self.key_clip_black)
            }
            C::KeyClipWhite => {
                self.key_clip_white =
                    clamp(i64::from(self.key_clip_white) + i64::from(delta), 0, 255) as u8;
                format!("blanco {}", self.key_clip_white)
            }
            C::LumaThreshold => {
                self.luma_threshold =
                    clamp(i64::from(self.luma_threshold) + i64::from(delta), 0, 100) as u8;
                format!("umbral {}", self.luma_threshold)
            }
            C::PosX => {
                self.pos_x = clamp(i64::from(self.pos_x) + i64::from(delta), 0, 100) as u16;
                format!("x {}%", self.pos_x)
            }
            C::PosY => {
                self.pos_y = clamp(i64::from(self.pos_y) + i64::from(delta), 0, 100) as u16;
                format!("y {}%", self.pos_y)
            }
            C::SizeW => {
                self.size_w = clamp(i64::from(self.size_w) + i64::from(delta), 5, 100) as u16;
                format!("ancho {}%", self.size_w)
            }
            C::SizeH => {
                self.size_h = clamp(i64::from(self.size_h) + i64::from(delta), 5, 100) as u16;
                format!("alto {}%", self.size_h)
            }
            C::Opacity => {
                self.opacity = clamp(i64::from(self.opacity) + i64::from(delta), 10, 100) as u8;
                format!("opacidad {}%", self.opacity)
            }
            C::Bitrate => {
                self.bitrate_kbps =
                    clamp(i64::from(self.bitrate_kbps) + i64::from(delta), 500, 50_000) as u16;
                format!("{} kbps", self.bitrate_kbps)
            }
            C::OutputFps => {
                self.out_fps = clamp(i64::from(self.out_fps) + i64::from(delta), 1, 120) as u8;
                format!("{} fps salida", self.out_fps)
            }
            C::Idr => {
                self.idr_interval =
                    clamp(i64::from(self.idr_interval) + i64::from(delta), 1, 600) as u16;
                format!("IDR cada {} frames", self.idr_interval)
            }
            _ => String::new(),
        }
    }

    /// Flips one boolean control; returns the short Spanish status detail.
    pub fn toggle_control(&mut self, control: InspectorControl) -> String {
        use InspectorControl as C;
        match control {
            C::Mute => {
                self.mute = !self.mute;
                format!("mute {}", if self.mute { "ON" } else { "OFF" })
            }
            C::Mock => {
                self.mock = !self.mock;
                format!("mock {}", if self.mock { "ON" } else { "OFF" })
            }
            C::NoiseGate => {
                self.noise_gate = !self.noise_gate;
                format!("puerta {}", if self.noise_gate { "ON" } else { "OFF" })
            }
            C::SoftLimiter => {
                self.soft_limiter = !self.soft_limiter;
                format!("limitador {}", if self.soft_limiter { "ON" } else { "OFF" })
            }
            C::Ducking => {
                self.ducking = !self.ducking;
                format!("ducking {}", if self.ducking { "ON" } else { "OFF" })
            }
            C::Noise => {
                self.noise = !self.noise;
                format!("ruido {}", if self.noise { "ON" } else { "OFF" })
            }
            C::Border => {
                self.border = !self.border;
                format!("borde {}", if self.border { "ON" } else { "OFF" })
            }
            C::SafeSnap => {
                self.safe_snap = !self.safe_snap;
                format!("zona segura {}", if self.safe_snap { "ON" } else { "OFF" })
            }
            C::LutTetra => {
                self.lut_tetrahedral = !self.lut_tetrahedral;
                format!(
                    "interpolacion {}",
                    if self.lut_tetrahedral {
                        "TETRAEDRICA"
                    } else {
                        "TRILINEAL"
                    }
                )
            }
            C::LutCompare => {
                self.lut_compare = !self.lut_compare;
                format!(
                    "comparar A/B {}",
                    if self.lut_compare { "ON" } else { "OFF" }
                )
            }
            C::KeyMaskView => {
                self.key_mask_view = !self.key_mask_view;
                format!("mascara {}", if self.key_mask_view { "ON" } else { "OFF" })
            }
            C::LumaKey => {
                self.luma_key = !self.luma_key;
                format!("luma key {}", if self.luma_key { "ON" } else { "OFF" })
            }
            _ => String::new(),
        }
    }

    /// Advances one wrapping choice control; returns the short status detail.
    pub fn cycle_control(&mut self, control: InspectorControl) -> String {
        use InspectorControl as C;
        match control {
            C::Format => {
                self.format = (self.format + 1) % 3;
                format!("formato {}", format_label(self.format))
            }
            C::ScaleMode => {
                self.scale_mode = (self.scale_mode + 1) % 3;
                format!("escala {}", scale_label(self.scale_mode))
            }
            C::Rotation => {
                self.rotation = match self.rotation {
                    0 => 90,
                    90 => 180,
                    180 => 270,
                    _ => 0,
                };
                format!("rotacion {} deg", self.rotation)
            }
            C::Colorspace => {
                self.colorspace = (self.colorspace + 1) % 2;
                format!("espacio {}", colorspace_label(self.colorspace))
            }
            C::Range => {
                self.range = (self.range + 1) % 2;
                format!("rango {}", range_label(self.range))
            }
            C::Bayer => {
                self.bayer = (self.bayer + 1) % 2;
                format!("bayer {}", bayer_label(self.bayer))
            }
            C::Color => {
                self.color = (self.color + 1) % 7;
                format!("color {}", color_label(self.color))
            }
            C::Codec => {
                self.codec = (self.codec + 1) % 5;
                format!("codec {}", codec_label(self.codec))
            }
            C::Transfer => {
                self.transfer = (self.transfer + 1) % 3;
                format!("transferencia {}", transfer_label(self.transfer))
            }
            C::LutSpaceIn => {
                self.lut_space_in = (self.lut_space_in + 1) % 2;
                format!("espacio entrada {}", lut_space_label(self.lut_space_in))
            }
            C::LutSpaceOut => {
                self.lut_space_out = (self.lut_space_out + 1) % 2;
                format!("espacio salida {}", lut_space_label(self.lut_space_out))
            }
            C::LutOrder => {
                self.lut_order = (self.lut_order + 1) % 2;
                format!("orden {}", lut_order_label(self.lut_order))
            }
            _ => String::new(),
        }
    }
}

/// Short Spanish labels shared by the status bar and the inspector rows.
pub const fn format_label(value: u8) -> &'static str {
    match value {
        0 => "BGRA8",
        1 => "NV12",
        _ => "YUYV",
    }
}

pub const fn scale_label(value: u8) -> &'static str {
    match value {
        0 => "NEAREST",
        1 => "BILINEAL",
        _ => "BICUBIC",
    }
}

pub const fn colorspace_label(value: u8) -> &'static str {
    match value {
        0 => "BT.709",
        _ => "BT.2020",
    }
}

pub const fn range_label(value: u8) -> &'static str {
    match value {
        0 => "LIMITADO",
        _ => "COMPLETO",
    }
}

pub const fn bayer_label(value: u8) -> &'static str {
    match value {
        0 => "4x4",
        _ => "8x8",
    }
}

pub const fn color_label(value: u8) -> &'static str {
    match value {
        0 => "BLANCO",
        1 => "NEGRO",
        2 => "CIAN",
        3 => "VERDE",
        4 => "AMARILLO",
        5 => "ROJO",
        _ => "NAVY",
    }
}

pub const fn codec_label(value: u8) -> &'static str {
    match value {
        0 => "H264",
        1 => "HEVC",
        2 => "AV1",
        3 => "AAC",
        _ => "OPUS",
    }
}

pub const fn transfer_label(value: u8) -> &'static str {
    match value {
        0 => "SDR",
        1 => "PQ",
        _ => "HLG",
    }
}

pub const fn lut_space_label(value: u8) -> &'static str {
    match value {
        0 => "LOG",
        _ => "REC709",
    }
}

pub const fn lut_order_label(value: u8) -> &'static str {
    match value {
        0 => "ANTES",
        _ => "DESPUES",
    }
}

impl Default for NodeParams {
    fn default() -> Self {
        Self {
            crop_percent: 0,
            scale_tenths: 10,
            gain_db: 0,
            mute: false,
            mock: false,
            text: String::new(),
            ingest: String::new(),
            source: String::new(),
            width: 1920,
            height: 1080,
            fps: 60,
            format: 0,
            crop_left: 0,
            crop_right: 0,
            crop_top: 0,
            crop_bottom: 0,
            scale_mode: 1,
            rotation: 0,
            device: String::new(),
            noise_gate: false,
            gate_threshold_db: -45,
            soft_limiter: true,
            ducking: false,
            duck_db: 12,
            colorspace: 0,
            range: 0,
            bayer: 0,
            noise: true,
            noise_intensity: 30,
            transfer: 0,
            lut_file: String::new(),
            lut_intensity: 100,
            lut_space_in: 1,
            lut_space_out: 1,
            lut_order: 0,
            lut_tetrahedral: true,
            lut_compare: false,
            key_color: "#00B140".into(),
            key_similarity: 40,
            key_smoothness: 20,
            key_spill: 80,
            key_luma_preserve: 50,
            key_clip_black: 0,
            key_clip_white: 255,
            key_mask_view: false,
            luma_key: false,
            luma_threshold: 30,
            pos_x: 10,
            pos_y: 10,
            size_w: 40,
            size_h: 30,
            opacity: 80,
            color: 0,
            border: true,
            safe_snap: true,
            mock_trigger: 0,
            codec: 0,
            bitrate_kbps: 6000,
            out_fps: 60,
            idr_interval: 120,
            preflight: false,
        }
    }
}

/// Control shown by the contextual inspector for the selected node.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum InspectorControl {
    // Legacy compact controls (kept first so the compact panel stays usable).
    Crop,
    Scale,
    Gain,
    Mute,
    Mock,
    Text,
    Ingest,
    // Video capture.
    VideoSource,
    Width,
    Height,
    Fps,
    Format,
    CropLeft,
    CropRight,
    CropTop,
    CropBottom,
    ScaleMode,
    Rotation,
    // Audio.
    Device,
    NoiseGate,
    GateThreshold,
    SoftLimiter,
    Ducking,
    DuckAmount,
    // Color filter.
    Colorspace,
    Range,
    Bayer,
    Noise,
    NoiseIntensity,
    Transfer,
    // LUT filter.
    LutFile,
    LutIntensity,
    LutSpaceIn,
    LutSpaceOut,
    LutOrder,
    LutTetra,
    LutCompare,
    // Chroma/Luma key filter.
    KeyColor,
    KeySimilarity,
    KeySmoothness,
    KeySpill,
    KeyLumaPreserve,
    KeyClipBlack,
    KeyClipWhite,
    KeyMaskView,
    LumaKey,
    LumaThreshold,
    // Widget.
    PosX,
    PosY,
    SizeW,
    SizeH,
    Opacity,
    Color,
    Border,
    SafeSnap,
    MockTrigger,
    // Output.
    Codec,
    Bitrate,
    OutputFps,
    Idr,
    Preflight,
    Bypass,
}

/// Widget family drawn for an inspector row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InspectorControlKind {
    /// Numeric value with `-` / `+` buttons.
    Step,
    /// Boolean `SI/NO` button.
    Toggle,
    /// Wrapping choice button (`VALOR >`).
    Cycle,
    /// Free-text field owned by the keyboard while focused.
    Text,
    /// One-shot action button (`PROBAR` / `PREFLIGHT`).
    Trigger,
}

impl InspectorControl {
    /// Compact Spanish label drawn by the right-panel inspector.
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Crop => "CROP",
            Self::Scale => "ESC",
            Self::Gain => "GAN",
            Self::Mute => "SONIDO",
            Self::Mock => "MOCK",
            Self::Text => "TEXTO",
            Self::Ingest => "DESTINO",
            Self::VideoSource => "FUENTE",
            Self::Width => "ANCHO",
            Self::Height => "ALTO",
            Self::Fps => "FPS",
            Self::Format => "FORMATO",
            Self::CropLeft => "CROP IZQ",
            Self::CropRight => "CROP DER",
            Self::CropTop => "CROP ARR",
            Self::CropBottom => "CROP ABA",
            Self::ScaleMode => "ESCALA",
            Self::Rotation => "ROT",
            Self::Device => "DISPOSITIVO",
            Self::NoiseGate => "PUERTA",
            Self::GateThreshold => "UMBRAL",
            Self::SoftLimiter => "LIMITADOR",
            Self::Ducking => "DUCKING",
            Self::DuckAmount => "DUCK dB",
            Self::Colorspace => "ESPACIO",
            Self::Range => "RANGO",
            Self::Bayer => "BAYER",
            Self::Noise => "RUIDO",
            Self::NoiseIntensity => "INTENS",
            Self::Transfer => "TRANSFER",
            Self::LutFile => "ARCH LUT",
            Self::LutIntensity => "INTENS",
            Self::LutSpaceIn => "ESP ENT",
            Self::LutSpaceOut => "ESP SAL",
            Self::LutOrder => "ORDEN",
            Self::LutTetra => "TETRA",
            Self::LutCompare => "A/B",
            Self::KeyColor => "COLOR",
            Self::KeySimilarity => "TOLER",
            Self::KeySmoothness => "SUAVE",
            Self::KeySpill => "ANTI-SP",
            Self::KeyLumaPreserve => "LUMA PR",
            Self::KeyClipBlack => "NEGRO",
            Self::KeyClipWhite => "BLANCO",
            Self::KeyMaskView => "MASCARA",
            Self::LumaKey => "LUMA KEY",
            Self::LumaThreshold => "UMBRAL",
            Self::PosX => "X",
            Self::PosY => "Y",
            Self::SizeW => "ANCHO",
            Self::SizeH => "ALTO",
            Self::Opacity => "OPACIDAD",
            Self::Color => "COLOR",
            Self::Border => "BORDE",
            Self::SafeSnap => "ZONA SEG",
            Self::MockTrigger => "PROBAR",
            Self::Codec => "CODEC",
            Self::Bitrate => "BITRATE",
            Self::OutputFps => "FPS SALIDA",
            Self::Idr => "IDR",
            Self::Preflight => "PREFLIGHT",
            Self::Bypass => "BYPASS",
        }
    }

    /// Row widget family used by the renderer and the input router.
    pub const fn kind(self) -> InspectorControlKind {
        match self {
            Self::Crop
            | Self::Scale
            | Self::Gain
            | Self::Width
            | Self::Height
            | Self::Fps
            | Self::CropLeft
            | Self::CropRight
            | Self::CropTop
            | Self::CropBottom
            | Self::GateThreshold
            | Self::DuckAmount
            | Self::NoiseIntensity
            | Self::LutIntensity
            | Self::KeySimilarity
            | Self::KeySmoothness
            | Self::KeySpill
            | Self::KeyLumaPreserve
            | Self::KeyClipBlack
            | Self::KeyClipWhite
            | Self::LumaThreshold
            | Self::PosX
            | Self::PosY
            | Self::SizeW
            | Self::SizeH
            | Self::Opacity
            | Self::Bitrate
            | Self::OutputFps
            | Self::Idr => InspectorControlKind::Step,
            Self::Mute
            | Self::Mock
            | Self::NoiseGate
            | Self::SoftLimiter
            | Self::Ducking
            | Self::Noise
            | Self::Border
            | Self::SafeSnap
            | Self::LutTetra
            | Self::LutCompare
            | Self::KeyMaskView
            | Self::LumaKey
            | Self::Bypass => InspectorControlKind::Toggle,
            Self::Format
            | Self::ScaleMode
            | Self::Rotation
            | Self::Colorspace
            | Self::Range
            | Self::Bayer
            | Self::Color
            | Self::Codec
            | Self::Transfer
            | Self::LutSpaceIn
            | Self::LutSpaceOut
            | Self::LutOrder => InspectorControlKind::Cycle,
            Self::Text
            | Self::Ingest
            | Self::VideoSource
            | Self::Device
            | Self::LutFile
            | Self::KeyColor => InspectorControlKind::Text,
            Self::MockTrigger | Self::Preflight => InspectorControlKind::Trigger,
        }
    }

    /// Increment applied by one `-`/`+` click (before clamping).
    pub const fn step(self) -> i32 {
        match self {
            Self::Crop
            | Self::CropLeft
            | Self::CropRight
            | Self::CropTop
            | Self::CropBottom
            | Self::PosX
            | Self::PosY
            | Self::SizeW
            | Self::SizeH
            | Self::OutputFps => 5,
            Self::Width => 160,
            Self::Height => 120,
            Self::GateThreshold | Self::DuckAmount => 3,
            Self::NoiseIntensity | Self::Opacity => 10,
            Self::LutIntensity
            | Self::KeySimilarity
            | Self::KeySmoothness
            | Self::KeySpill
            | Self::KeyLumaPreserve
            | Self::LumaThreshold => 5,
            Self::KeyClipBlack | Self::KeyClipWhite => 8,
            Self::Bitrate => 500,
            Self::Idr => 30,
            _ => 1,
        }
    }

    /// Graph parameter key (`GraphNode::params`) backing this control, or
    /// `None` when the value lives on the node flag itself (`Bypass`).
    pub const fn param_key(self) -> Option<&'static str> {
        match self {
            Self::Crop => Some("crop_percent"),
            Self::Scale => Some("scale_tenths"),
            Self::Gain => Some("gain_db"),
            Self::Mute => Some("mute"),
            Self::Mock => Some("mock"),
            Self::Text => Some("text"),
            Self::Ingest => Some("ingest"),
            Self::VideoSource => Some("source"),
            Self::Width => Some("width"),
            Self::Height => Some("height"),
            Self::Fps => Some("fps"),
            Self::Format => Some("format"),
            Self::CropLeft => Some("crop_left"),
            Self::CropRight => Some("crop_right"),
            Self::CropTop => Some("crop_top"),
            Self::CropBottom => Some("crop_bottom"),
            Self::ScaleMode => Some("scale_mode"),
            Self::Rotation => Some("rotation"),
            Self::Device => Some("device"),
            Self::NoiseGate => Some("noise_gate"),
            Self::GateThreshold => Some("gate_threshold_db"),
            Self::SoftLimiter => Some("soft_limiter"),
            Self::Ducking => Some("ducking"),
            Self::DuckAmount => Some("duck_db"),
            Self::Colorspace => Some("colorspace"),
            Self::Range => Some("range"),
            Self::Bayer => Some("bayer"),
            Self::Noise => Some("noise"),
            Self::NoiseIntensity => Some("noise_intensity"),
            Self::Transfer => Some("transfer"),
            Self::LutFile => Some("lut_file"),
            Self::LutIntensity => Some("lut_intensity"),
            Self::LutSpaceIn => Some("lut_space_in"),
            Self::LutSpaceOut => Some("lut_space_out"),
            Self::LutOrder => Some("lut_order"),
            Self::LutTetra => Some("lut_tetrahedral"),
            Self::LutCompare => Some("lut_compare"),
            Self::KeyColor => Some("key_color"),
            Self::KeySimilarity => Some("key_similarity"),
            Self::KeySmoothness => Some("key_smoothness"),
            Self::KeySpill => Some("key_spill"),
            Self::KeyLumaPreserve => Some("key_luma_preserve"),
            Self::KeyClipBlack => Some("key_clip_black"),
            Self::KeyClipWhite => Some("key_clip_white"),
            Self::KeyMaskView => Some("key_mask_view"),
            Self::LumaKey => Some("luma_key"),
            Self::LumaThreshold => Some("luma_threshold"),
            Self::PosX => Some("pos_x"),
            Self::PosY => Some("pos_y"),
            Self::SizeW => Some("size_w"),
            Self::SizeH => Some("size_h"),
            Self::Opacity => Some("opacity"),
            Self::Color => Some("color"),
            Self::Border => Some("border"),
            Self::SafeSnap => Some("safe_snap"),
            Self::MockTrigger => Some("mock_trigger"),
            Self::Codec => Some("codec"),
            Self::Bitrate => Some("bitrate_kbps"),
            Self::OutputFps => Some("out_fps"),
            Self::Idr => Some("idr_interval"),
            Self::Preflight => Some("preflight"),
            Self::Bypass => None,
        }
    }
}

/// Control set a node kind exposes in its compact legacy rows; only these
/// legacy controls are drawn with the classic hit regions.
pub fn inspector_controls(kind: NodeKind) -> Vec<InspectorControl> {
    match kind {
        NodeKind::Widget(WidgetNodeKind::Camera) => {
            vec![InspectorControl::Crop, InspectorControl::Scale]
        }
        NodeKind::Widget(WidgetNodeKind::Text) => {
            vec![InspectorControl::Mock, InspectorControl::Text]
        }
        NodeKind::Widget(_) => vec![InspectorControl::Mock],
        NodeKind::Filter(FilterKind::AudioMix) | NodeKind::Capture(CaptureNodeKind::AlsaAudio) => {
            vec![InspectorControl::Gain, InspectorControl::Mute]
        }
        NodeKind::Output(_) => vec![InspectorControl::Ingest],
        NodeKind::Filter(FilterKind::ColorDitherNoise)
        | NodeKind::Filter(FilterKind::Lut)
        | NodeKind::Filter(FilterKind::ChromaKey)
        | NodeKind::Capture(_) => Vec::new(),
    }
}

/// Complete, real inspector rows for a node kind (legacy controls first, then
/// the extended per-type parameters). Every row is backed by a real parameter:
/// no placeholders.
pub fn inspector_rows(kind: NodeKind) -> Vec<InspectorControl> {
    use InspectorControl as C;
    let mut rows = inspector_controls(kind);
    let extra: &[C] = match kind {
        NodeKind::Capture(CaptureNodeKind::SyntheticVideo)
        | NodeKind::Capture(CaptureNodeKind::WaylandPortal)
        | NodeKind::Capture(CaptureNodeKind::PipeWire)
        | NodeKind::Capture(CaptureNodeKind::DrmKms)
        | NodeKind::Capture(CaptureNodeKind::V4l2Webcam) => &[
            C::VideoSource,
            C::Width,
            C::Height,
            C::Fps,
            C::Format,
            C::CropLeft,
            C::CropRight,
            C::CropTop,
            C::CropBottom,
            C::ScaleMode,
            C::Rotation,
        ],
        NodeKind::Capture(CaptureNodeKind::AlsaAudio) | NodeKind::Filter(FilterKind::AudioMix) => {
            &[
                C::Device,
                C::NoiseGate,
                C::GateThreshold,
                C::SoftLimiter,
                C::Ducking,
                C::DuckAmount,
            ]
        }
        NodeKind::Filter(FilterKind::ColorDitherNoise) => &[
            C::Colorspace,
            C::Range,
            C::Transfer,
            C::Bayer,
            C::Noise,
            C::NoiseIntensity,
            C::Bypass,
        ],
        NodeKind::Filter(FilterKind::Lut) => &[
            C::LutFile,
            C::LutIntensity,
            C::LutSpaceIn,
            C::LutSpaceOut,
            C::LutOrder,
            C::LutTetra,
            C::LutCompare,
            C::Bypass,
        ],
        NodeKind::Filter(FilterKind::ChromaKey) => &[
            C::KeyColor,
            C::KeySimilarity,
            C::KeySmoothness,
            C::KeySpill,
            C::KeyLumaPreserve,
            C::KeyClipBlack,
            C::KeyClipWhite,
            C::KeyMaskView,
            C::LumaKey,
            C::LumaThreshold,
            C::Bypass,
        ],
        NodeKind::Widget(WidgetNodeKind::Camera) => &[
            C::PosX,
            C::PosY,
            C::SizeW,
            C::SizeH,
            C::Opacity,
            C::Color,
            C::Border,
            C::SafeSnap,
            C::Mock,
            C::MockTrigger,
        ],
        NodeKind::Widget(WidgetNodeKind::Text) => &[
            C::PosX,
            C::PosY,
            C::SizeW,
            C::SizeH,
            C::Opacity,
            C::Color,
            C::Border,
            C::SafeSnap,
            C::MockTrigger,
        ],
        NodeKind::Widget(_) => &[
            C::PosX,
            C::PosY,
            C::SizeW,
            C::SizeH,
            C::Opacity,
            C::Color,
            C::Border,
            C::SafeSnap,
            C::MockTrigger,
        ],
        NodeKind::Output(_) => &[C::Codec, C::Bitrate, C::OutputFps, C::Idr, C::Preflight],
    };
    for control in extra {
        if !rows.contains(control) {
            rows.push(*control);
        }
    }
    rows
}

/// Snapshot of the contextual inspector: the selected node, its availability,
/// relevant controls and current parameter values.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NodeInspector {
    pub node: u64,
    pub kind: NodeKind,
    pub title: String,
    pub kind_label: &'static str,
    pub availability: NodeAvailability,
    /// Compact legacy control set (kept for the classic hit regions).
    pub controls: Vec<InspectorControl>,
    /// Complete row list for this node kind (legacy controls first).
    pub rows: Vec<InspectorControl>,
    pub params: NodeParams,
    /// Output capability (`LOCAL`, `LISTO`, `CONTRATO`, `NO DISP.`) for
    /// `SALIDA` nodes; `None` for non-output kinds.
    pub state_label: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeftTab {
    Scenes,
    Layers,
    Add,
}

impl LeftTab {
    pub const ALL: [Self; 3] = [Self::Scenes, Self::Layers, Self::Add];

    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Scenes => "ESCENAS",
            Self::Layers => "CAPAS",
            Self::Add => "AGREGAR",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioChannel {
    Mic,
    System,
    /// Master bus: its level is derived from the audible channels and its
    /// mute silences every channel.
    Master,
}

impl AudioChannel {
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Mic => "MIC",
            Self::System => "SISTEMA",
            Self::Master => "MASTER",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutputFormat {
    Landscape,
    Portrait,
}

impl OutputFormat {
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Landscape => "16:9",
            Self::Portrait => "9:16",
        }
    }

    pub const fn width(self) -> u32 {
        match self {
            Self::Landscape => 1920,
            Self::Portrait => 1080,
        }
    }

    pub const fn height(self) -> u32 {
        match self {
            Self::Landscape => 1080,
            Self::Portrait => 1920,
        }
    }

    pub const fn fps(self) -> u32 {
        match self {
            Self::Landscape => 60,
            Self::Portrait => 30,
        }
    }

    pub const fn toggled(self) -> Self {
        match self {
            Self::Landscape => Self::Portrait,
            Self::Portrait => Self::Landscape,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputDraft {
    pub ingest: String,
    pub format: OutputFormat,
    pub bitrate_kbps: u32,
}

impl OutputDraft {
    pub fn default_for(kind: UiModuleKind) -> Self {
        let platform = match kind {
            UiModuleKind::Twitch => Some(PlatformKind::Twitch),
            UiModuleKind::YouTube => Some(PlatformKind::YouTube),
            UiModuleKind::TikTok => Some(PlatformKind::TikTok),
            UiModuleKind::Rtmp => Some(PlatformKind::Rtmp),
            UiModuleKind::Srt => None,
        };
        let ingest = platform
            .and_then(|kind| {
                PlatformRegistry::new()
                    .connector(kind)
                    .map(|connector| connector.descriptor().default_ingest_url.to_string())
            })
            .unwrap_or_default();
        let format = match kind {
            UiModuleKind::TikTok => OutputFormat::Portrait,
            _ => OutputFormat::Landscape,
        };
        let bitrate_kbps = match format {
            OutputFormat::Landscape => 6_000,
            OutputFormat::Portrait => 4_500,
        };
        Self {
            ingest,
            format,
            bitrate_kbps,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfigTarget {
    Widget(u64),
    Module(UiModuleKind),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConfigState {
    pub target: ConfigTarget,
    pub text_focus: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConfigAction {
    FocusText,
    Char(char),
    Backspace,
    WidgetSizeDelta(i32),
    WidgetOpacityDelta(i32),
    WidgetSafeSnapToggle,
    OutputFormatToggle,
    OutputBitrateDelta(i32),
    Close,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChromeState {
    pub dither_enabled: bool,
    pub noise_enabled: bool,
    pub noise_seed: u32,
}

impl ChromeState {
    /// Ordered Bayer 4x4 threshold matrix; a pixel is dithered when its matrix
    /// value sits below the half-tone threshold.
    pub fn dither_at(self, x: u32, y: u32) -> bool {
        const BAYER_4X4: [u8; 16] = [
            0, 8, 2, 10, //
            12, 4, 14, 6, //
            3, 11, 1, 9, //
            15, 7, 13, 5,
        ];
        let index = ((y & 3) * 4 + (x & 3)) as usize;
        self.dither_enabled && BAYER_4X4[index] < 8
    }

    pub fn noise_at(self, x: u32, y: u32) -> bool {
        if !self.noise_enabled {
            return false;
        }
        let mut value = x.wrapping_mul(0x9e37_79b1) ^ y.rotate_left(13) ^ self.noise_seed;
        value ^= value >> 16;
        value = value.wrapping_mul(0x7feb_352d);
        value ^= value >> 15;
        value & 31 == 0
    }
}

impl Default for ChromeState {
    fn default() -> Self {
        Self {
            dither_enabled: true,
            noise_enabled: true,
            noise_seed: 0x4c49_5543,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiCoreEvent {
    StudioControl(StudioControl),
    StudioCut,
    StudioFade,
    UndoGraph,
    RedoGraph,
    SetGraphViewport {
        zoom_percent: u16,
        pan_x: i32,
        pan_y: i32,
    },
    SetStudioPanels {
        left: u16,
        right: u16,
        monitors: u16,
    },
    SetStudioSidebar {
        scenes: u16,
        sources: u16,
    },
    ShowStudioSetup(bool),
    SelectScene(SceneId),
    SelectCanvas(CanvasId),
    AddWidget(WidgetKind),
    BeginDrag {
        widget: u64,
        x: f64,
        y: f64,
    },
    DragTo {
        x: f64,
        y: f64,
    },
    EndDrag,
    ResizeWidget {
        widget: u64,
        width: f64,
        height: f64,
    },
    SetDither(bool),
    SetNoise(bool),
    SetMock(bool),
    SelectModule(UiModuleKind),
    ToggleModule(UiModuleKind),
    SelectLeftTab(LeftTab),
    OpenConfigWidget(u64),
    OpenConfigModule(UiModuleKind),
    Config(ConfigAction),
    CloseConfig,
    LayerUp(u64),
    LayerDown(u64),
    LayerToggleVisible(u64),
    LayerToggleLock(u64),
    ToggleMute(AudioChannel),
    ToggleSolo(AudioChannel),
    ChannelGainDelta {
        channel: AudioChannel,
        delta: i8,
    },
    SetAudioLevel {
        channel: AudioChannel,
        level: f32,
    },
    Emit,
    StopEmit,
    StartRecording,
    StopRecording,
    SetViewMode(ViewMode),
    ApplyGraphPreset,
    ApplyGraphPresetByName(String),
    SelectNode(u64),
    MoveNode {
        node: u64,
        x: i32,
        y: i32,
    },
    ToggleSubgraph(u32),
    GroupSelectedNodes,
    BeginLink {
        node: u64,
        port: u8,
        out: bool,
    },
    CompleteLink {
        node: u64,
        port: u8,
        out: bool,
    },
    CancelLink,
    ToggleNodeBypass(u64),
    ToggleNodeMute(u64),
    ToggleNodeSolo(u64),
    // Multi-selection, marquee, snapping and quick disconnect.
    ToggleNodeSelection(u64),
    ClearNodeSelection,
    BeginMarquee {
        x: i32,
        y: i32,
    },
    UpdateMarquee {
        x: i32,
        y: i32,
    },
    EndMarquee,
    MoveNodes(Vec<(u64, i32, i32)>),
    BeginNodeDrag(u64),
    UpdateNodeDrag {
        dx: i32,
        dy: i32,
    },
    EndNodeDrag {
        commit: bool,
    },
    DeleteSelectedNodes,
    DisconnectNode(u64),
    DisconnectPort {
        node: u64,
        port: u8,
        out: bool,
    },
    ToggleSnapGrid,
    // Node palette (search by category and name).
    TogglePalette,
    SetPaletteCategory(PaletteCategory),
    PaletteChar(char),
    PaletteBackspace,
    PalettePrev,
    PaletteNext,
    PaletteAddSelected,
    PaletteAdd(NodeKind),
    // Contextual inspector parameters.
    NodeCropDelta {
        node: u64,
        delta: i32,
    },
    NodeScaleDelta {
        node: u64,
        delta: i32,
    },
    NodeGainDelta {
        node: u64,
        delta: i32,
    },
    ToggleNodeParamMute(u64),
    ToggleNodeMock(u64),
    ToggleNodeTextFocus(u64),
    NodeTextChar {
        node: u64,
        ch: char,
    },
    NodeTextBackspace(u64),
    ToggleNodeIngestFocus(u64),
    NodeIngestChar {
        node: u64,
        ch: char,
    },
    NodeIngestBackspace(u64),
    // Keyboard events routed to the focused contextual-inspector field; the
    // selected node's kind decides whether they edit `text` or `ingest`.
    InspectorChar(char),
    InspectorBackspace,
    BlurInspector,
    // Modular left panel: scenes CRUD.
    CreateScene,
    DuplicateScene(SceneId),
    BeginRenameScene(SceneId),
    SceneRenameChar(char),
    SceneRenameBackspace,
    SceneRenameCommit,
    // Extended contextual inspector rows (every control beyond the legacy
    // compact set is routed through these granular events).
    NodeParamStep {
        node: u64,
        control: InspectorControl,
        delta: i32,
    },
    NodeParamToggle {
        node: u64,
        control: InspectorControl,
    },
    NodeParamCycle {
        node: u64,
        control: InspectorControl,
    },
    NodeParamTextFocus {
        node: u64,
        control: InspectorControl,
    },
    NodeParamTrigger {
        node: u64,
        control: InspectorControl,
    },
    // Layer <-> graph node binding (stored on the widget settings).
    LinkLayerNode {
        widget: u64,
        node: u64,
    },
    UnlinkLayerNode(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UiCoreCommand {
    BeginRecording,
    FinishRecording,
    BeginStreaming,
    StopStreaming,
}

/// Category of a live widget event surfaced to the UI.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecentTopic {
    Chat,
    Alert,
    Donation,
}

/// Short, renderable summary of a recent live event.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecentEvent {
    pub topic: RecentTopic,
    pub text: String,
    pub author: Option<String>,
}

pub const MAX_RECENT_EVENTS: usize = 8;

/// Live metrics published by the local recording pipeline so the UI shows
/// real `FPS`, `BITRATE`, `DROPS`, `BYTES` and `ENC` while recording without
/// external outputs. Every field is an honest measured value: zero means the
/// pipeline has not reported that counter yet, never a fabricated sample.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RecordingMetrics {
    /// Frames encoded per second, measured over the last sampling window.
    pub fps: f32,
    /// Bytes written to the local container so far.
    pub bytes_written: u64,
    /// Video/audio packets dropped before reaching the container.
    pub packets_dropped: u64,
    /// Instantaneous bitrate (bits per second) of the local recording.
    pub bitrate_bps: u64,
    /// Video encoder backend label (for example `VAAPI`), already in Spanish
    /// friendly uppercase, or empty when unknown.
    pub encoder: &'static str,
}

impl RecordingMetrics {
    /// Returns `true` when any counter carries a measured value.
    pub fn is_active(&self) -> bool {
        self.fps > 0.0 || self.bytes_written > 0 || self.packets_dropped > 0 || self.bitrate_bps > 0
    }
}

#[derive(Clone, Debug)]
pub struct UiCoreSnapshot {
    pub workspace: StudioWorkspace,
    pub active_canvas: CanvasId,
    pub recording: bool,
    pub recording_metrics: RecordingMetrics,
    pub status: String,
    pub chrome: ChromeState,
    pub mock_enabled: bool,
    pub selected_widget: Option<u64>,
    pub modules: Vec<UiModuleStatus>,
    pub layout: WidgetLayout,
    pub canvases: Vec<CanvasSpec>,
    pub telemetry: TelemetrySnapshot,
    pub left_tab: LeftTab,
    pub config: Option<ConfigState>,
    pub enabled_modules: Vec<UiModuleKind>,
    pub output_drafts: Vec<(UiModuleKind, OutputDraft)>,
    pub hardware_status: String,
    pub mic_muted: bool,
    pub system_muted: bool,
    pub master_muted: bool,
    pub mic_solo: bool,
    pub system_solo: bool,
    pub master_solo: bool,
    pub mic_gain_db: i8,
    pub system_gain_db: i8,
    pub master_gain_db: i8,
    /// Effective meter levels (0..=1) after mute/solo filtering. `system_level`
    /// stays `0.0` while no dedicated system-audio capture exists.
    pub mic_level: f32,
    pub system_level: f32,
    pub master_level: f32,
    pub rss_kb: Option<u64>,
    pub vram_used_bytes: Option<u64>,
    pub vram_total_bytes: Option<u64>,
    pub bytes_written: u64,
    pub view_mode: ViewMode,
    pub graph: Graph,
    pub selected_node: Option<u64>,
    pub graph_valid: bool,
    pub graph_status: String,
    pub link_source: Option<(u64, u8, bool)>,
    pub bitrate_bps: u64,
    pub recent_events: Vec<RecentEvent>,
    pub selected_nodes: Vec<u64>,
    pub marquee: Option<(i32, i32, i32, i32)>,
    pub snap_enabled: bool,
    pub palette_open: bool,
    pub palette_category: PaletteCategory,
    pub palette_query: String,
    pub palette_selected: usize,
    pub palette_results: Vec<NodeKind>,
    pub node_inspector: Option<NodeInspector>,
    pub inspector_text_focus: bool,
    /// Active scene rename field: `(scene id, current text)`.
    pub scene_rename: Option<(SceneId, String)>,
    /// Control owning the keyboard while an extended inspector text field is
    /// focused (`VideoSource` / `Device`); `None` falls back to the legacy
    /// per-kind routing.
    pub inspector_focus_control: Option<InspectorControl>,
    pub graph_presets: Vec<&'static str>,
    pub preview: PreviewState,
    pub node_thumbnails: Vec<(u64, NodeThumbnail)>,
}

#[derive(Debug)]
pub enum UiCoreError {
    InvalidState(String),
    Widget(WidgetError),
    Control(ControlError),
}

impl fmt::Display for UiCoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidState(message) => write!(formatter, "estado UI invalido: {message}"),
            Self::Widget(error) => write!(formatter, "{error}"),
            Self::Control(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for UiCoreError {}

impl From<WidgetError> for UiCoreError {
    fn from(error: WidgetError) -> Self {
        Self::Widget(error)
    }
}

impl From<ControlError> for UiCoreError {
    fn from(error: ControlError) -> Self {
        Self::Control(error)
    }
}

impl From<liucast_graph::GraphError> for UiCoreError {
    fn from(error: liucast_graph::GraphError) -> Self {
        Self::InvalidState(error.to_string())
    }
}

pub struct UiCore {
    controller: StudioController,
    workspace: StudioWorkspace,
    history_current: GraphHistoryEntry,
    undo_graph: Vec<GraphHistoryEntry>,
    redo_graph: Vec<GraphHistoryEntry>,
    node_drag: Option<NodeDrag>,
    canvas: WidgetCanvas,
    canvases: Vec<CanvasSpec>,
    active_canvas: CanvasId,
    selected_widget: Option<u64>,
    next_widget_id: u64,
    chrome: ChromeState,
    mock_enabled: bool,
    mock: MockConnector,
    bus: EventBus,
    subscriber: u64,
    recording: bool,
    status: String,
    modules: Vec<UiModuleStatus>,
    left_tab: LeftTab,
    config: Option<ConfigState>,
    enabled_modules: Vec<UiModuleKind>,
    output_drafts: Vec<(UiModuleKind, OutputDraft)>,
    hardware_status: String,
    mic_muted: bool,
    system_muted: bool,
    master_muted: bool,
    mic_solo: bool,
    system_solo: bool,
    master_solo: bool,
    mic_gain_db: i8,
    system_gain_db: i8,
    master_gain_db: i8,
    mic_level: f32,
    system_level: f32,
    rss_kb: Option<u64>,
    vram_used_bytes: Option<u64>,
    vram_total_bytes: Option<u64>,
    bytes_written: u64,
    recording_metrics: RecordingMetrics,
    view_mode: ViewMode,
    graph: Graph,
    selected_node: Option<u64>,
    graph_valid: bool,
    graph_status: String,
    link_source: Option<(u64, u8, bool)>,
    recent_events: Vec<RecentEvent>,
    selected_nodes: Vec<u64>,
    marquee: Option<(i32, i32, i32, i32)>,
    snap_enabled: bool,
    palette_open: bool,
    palette_category: PaletteCategory,
    palette_query: String,
    palette_selected: usize,
    available_webcams: Vec<(String, String)>,
    node_params: BTreeMap<u64, NodeParams>,
    inspector_text_focus: bool,
    inspector_focus_control: Option<InspectorControl>,
    scene_rename: Option<(SceneId, String)>,
    preview: PreviewState,
    node_thumbnails: BTreeMap<u64, NodeThumbnail>,
}

impl UiCore {
    pub fn new(profile: StudioProfile) -> Result<Self, UiCoreError> {
        Self::with_canvases(profile, default_canvases())
    }

    pub fn offline() -> Self {
        Self::with_controller(
            StudioController::offline(StudioProfile::new("local-ui")),
            default_canvases(),
        )
        .expect("built-in canvases are valid")
    }

    pub fn with_canvases(
        profile: StudioProfile,
        canvases: Vec<CanvasSpec>,
    ) -> Result<Self, UiCoreError> {
        Self::with_controller(StudioController::new(profile), canvases)
    }

    fn with_controller(
        controller: StudioController,
        canvases: Vec<CanvasSpec>,
    ) -> Result<Self, UiCoreError> {
        let active_canvas = canvases
            .first()
            .map(|canvas| canvas.id)
            .ok_or_else(|| UiCoreError::InvalidState("se requiere al menos un lienzo".into()))?;
        let canvas = WidgetCanvas::new(WidgetLayout::new(), canvases.clone())?;
        let mut bus = EventBus::new();
        let subscriber = bus.subscribe(
            vec![
                EventTopic::Chat,
                EventTopic::Alerts,
                EventTopic::Donations,
                EventTopic::Metrics,
                EventTopic::StreamState,
            ],
            256,
        );
        Ok(Self {
            controller,
            workspace: StudioWorkspace::default(),
            history_current: GraphHistoryEntry {
                graph: Graph::preset_local_mkv_1min(),
                node_params: BTreeMap::new(),
            },
            undo_graph: Vec::new(),
            redo_graph: Vec::new(),
            node_drag: None,
            canvas,
            canvases,
            active_canvas,
            selected_widget: None,
            next_widget_id: 1,
            chrome: ChromeState::default(),
            mock_enabled: false,
            mock: MockConnector::demo(),
            bus,
            subscriber,
            recording: false,
            status: "listo: graba a MKV sin iniciar sesion".into(),
            modules: UiModuleStatus::registry(),
            left_tab: LeftTab::Add,
            config: None,
            enabled_modules: Vec::new(),
            output_drafts: UiModuleKind::ALL
                .iter()
                .map(|kind| (*kind, OutputDraft::default_for(*kind)))
                .collect(),
            hardware_status: "HW: sin detectar".into(),
            mic_muted: false,
            system_muted: false,
            master_muted: false,
            mic_solo: false,
            system_solo: false,
            master_solo: false,
            mic_gain_db: 0,
            system_gain_db: 0,
            master_gain_db: 0,
            mic_level: 0.0,
            system_level: 0.0,
            rss_kb: None,
            vram_used_bytes: None,
            vram_total_bytes: None,
            bytes_written: 0,
            recording_metrics: RecordingMetrics::default(),
            view_mode: ViewMode::Nodos,
            graph: Graph::preset_local_mkv_1min(),
            selected_node: None,
            graph_valid: true,
            graph_status: "grafo: preset local-mkv-1min".into(),
            link_source: None,
            recent_events: Vec::new(),
            selected_nodes: Vec::new(),
            marquee: None,
            snap_enabled: false,
            palette_open: false,
            palette_category: PaletteCategory::Entrada,
            palette_query: String::new(),
            palette_selected: 0,
            available_webcams: Vec::new(),
            node_params: BTreeMap::new(),
            inspector_text_focus: false,
            inspector_focus_control: None,
            scene_rename: None,
            preview: PreviewState::default(),
            node_thumbnails: BTreeMap::new(),
        })
    }

    pub fn controller(&self) -> &StudioController {
        &self.controller
    }

    pub fn controller_mut(&mut self) -> &mut StudioController {
        &mut self.controller
    }

    pub fn snapshot(&self) -> UiCoreSnapshot {
        let telemetry = self.controller.telemetry();
        // Solo semantics: a soloed channel is the only one that reaches the
        // master bus; `master_solo` monitors the full mix ignoring channel
        // solos, and `master_muted` silences everything.
        let any_solo = self.mic_solo || self.system_solo;
        let mic_audible = !self.master_muted
            && !self.mic_muted
            && (self.master_solo || !any_solo || self.mic_solo);
        let system_audible = !self.master_muted
            && !self.system_muted
            && (self.master_solo || !any_solo || self.system_solo);
        let mic_level = if mic_audible { self.mic_level } else { 0.0 };
        let system_level = if system_audible {
            self.system_level
        } else {
            0.0
        };
        let master_level = if self.master_muted {
            0.0
        } else {
            mic_level.max(system_level)
        };
        let bitrate_bps: u64 = telemetry
            .outputs
            .iter()
            .map(|output| output.bitrate_bps)
            .sum();
        let bytes_written = self.bytes_written.max(
            telemetry
                .outputs
                .iter()
                .map(|output| output.bytes_sent)
                .sum::<u64>(),
        );
        let mut recording_metrics = self.recording_metrics;
        if !self.recording {
            // Live samples are only meaningful while recording; once stopped
            // the telemetry falls back to `--` instead of a stale FPS.
            recording_metrics = RecordingMetrics::default();
        } else if self.bytes_written > recording_metrics.bytes_written {
            recording_metrics.bytes_written = self.bytes_written;
        }
        let mut workspace = self.workspace.clone();
        workspace.can_undo = !self.undo_graph.is_empty();
        workspace.can_redo = !self.redo_graph.is_empty();
        workspace.preview_dirty = self.graph != workspace.program_graph
            || self.node_params != workspace.program_node_params;
        UiCoreSnapshot {
            workspace,
            active_canvas: self.active_canvas,
            recording: self.recording,
            recording_metrics,
            status: self.status.clone(),
            chrome: self.chrome,
            mock_enabled: self.mock_enabled,
            selected_widget: self.selected_widget,
            modules: self.modules.clone(),
            layout: self.canvas.layout().clone(),
            canvases: self.canvases.clone(),
            telemetry,
            left_tab: self.left_tab,
            config: self.config,
            enabled_modules: self.enabled_modules.clone(),
            output_drafts: self.output_drafts.clone(),
            hardware_status: self.hardware_status.clone(),
            mic_muted: self.mic_muted,
            system_muted: self.system_muted,
            master_muted: self.master_muted,
            mic_solo: self.mic_solo,
            system_solo: self.system_solo,
            master_solo: self.master_solo,
            mic_gain_db: self.mic_gain_db,
            system_gain_db: self.system_gain_db,
            master_gain_db: self.master_gain_db,
            mic_level,
            system_level,
            master_level,
            rss_kb: self.rss_kb,
            vram_used_bytes: self.vram_used_bytes,
            vram_total_bytes: self.vram_total_bytes,
            bytes_written,
            view_mode: self.view_mode,
            graph: self.graph_for_display(),
            selected_node: self.selected_node,
            graph_valid: self.graph_valid,
            graph_status: self.graph_status.clone(),
            link_source: self.link_source,
            bitrate_bps,
            recent_events: self.recent_events.clone(),
            selected_nodes: self.selected_nodes.clone(),
            marquee: self.marquee,
            snap_enabled: self.snap_enabled,
            palette_open: self.palette_open,
            palette_category: self.palette_category,
            palette_query: self.palette_query.clone(),
            palette_selected: self.palette_selected,
            palette_results: self.palette_results(),
            node_inspector: self.build_inspector(),
            inspector_text_focus: self.inspector_text_focus,
            scene_rename: self.scene_rename.clone(),
            inspector_focus_control: self.inspector_focus_control,
            graph_presets: liucast_graph::PRESETS.to_vec(),
            preview: self.preview.clone(),
            node_thumbnails: self
                .node_thumbnails
                .iter()
                .map(|(node, thumbnail)| (*node, thumbnail.clone()))
                .collect(),
        }
    }

    /// Publishes the last real frame for `canvas` (downscaled by the host).
    /// Out-of-order or malformed frames are rejected; the previous good frame
    /// stays visible so a dropped preview never black-flashes the monitor.
    // TODO(opt-hw): snapshots clone the preview Vec on every redraw; the live
    // UI should share it via a seqlock/double-buffer (Arc swap of a fixed
    // buffer) so the render thread never copies pixels.
    pub fn set_preview_frame(
        &mut self,
        canvas: CanvasId,
        seq: u64,
        width: u32,
        height: u32,
        pixels: Vec<u32>,
    ) -> Result<(), UiCoreError> {
        if !self.canvases.iter().any(|spec| spec.id == canvas) {
            return Err(UiCoreError::InvalidState("lienzo no encontrado".into()));
        }
        if width == 0 || height == 0 || width > PREVIEW_MAX_WIDTH || height > PREVIEW_MAX_HEIGHT {
            return Err(UiCoreError::InvalidState(
                "tamano de previa fuera de rango".into(),
            ));
        }
        if pixels.len() != (width as usize) * (height as usize) {
            return Err(UiCoreError::InvalidState(
                "buffer de previa no coincide con el tamano".into(),
            ));
        }
        let slot = self.preview.slot_mut(canvas);
        if slot.is_real() && seq <= slot.seq {
            return Ok(());
        }
        slot.pixels = Arc::new(pixels);
        slot.source = PreviewSource::Real;
        slot.seq = seq;
        slot.width = width;
        slot.height = height;
        Ok(())
    }

    /// Drops the real frame of `canvas`, returning the monitor to `SIN SENAL`
    /// (or the labelled mock pattern when `MOCK` is on).
    pub fn clear_preview(&mut self, canvas: CanvasId) {
        self.preview.slot_mut(canvas).clear();
    }

    pub fn set_preview_health(&mut self, program: bool, health: PreviewHealth) -> bool {
        let current = if program {
            &mut self.workspace.program_health
        } else {
            &mut self.workspace.preview_health
        };
        std::mem::replace(current, health) != health
    }

    pub fn preview(&self) -> &PreviewState {
        &self.preview
    }

    /// Publishes a live PROGRAM frame independently of editable PREVIEW.
    /// Uses the same size, canvas and monotonic-sequence checks as PREVIEW.
    pub fn set_program_preview_frame(
        &mut self,
        canvas: CanvasId,
        seq: u64,
        width: u32,
        height: u32,
        pixels: Vec<u32>,
    ) -> Result<(), UiCoreError> {
        if !self.canvases.iter().any(|spec| spec.id == canvas) {
            return Err(UiCoreError::InvalidState("lienzo no encontrado".into()));
        }
        if width == 0 || height == 0 || width > PREVIEW_MAX_WIDTH || height > PREVIEW_MAX_HEIGHT {
            return Err(UiCoreError::InvalidState(
                "tamano de previa fuera de rango".into(),
            ));
        }
        if pixels.len() != (width as usize) * (height as usize) {
            return Err(UiCoreError::InvalidState(
                "buffer de previa no coincide con el tamano".into(),
            ));
        }
        let slot = self.workspace.program_preview.slot_mut(canvas);
        if slot.is_real() && seq <= slot.seq {
            return Ok(());
        }
        *slot = PreviewSlot {
            source: PreviewSource::Real,
            seq,
            width,
            height,
            pixels: Arc::new(pixels),
        };
        Ok(())
    }

    pub fn clear_program_preview(&mut self, canvas: CanvasId) {
        self.workspace.program_preview.slot_mut(canvas).clear();
    }

    /// Caches the last bitmap produced by a node of the graph. Unknown nodes
    /// and stale sequences are ignored.
    pub fn set_node_thumbnail(&mut self, node: u64, thumbnail: NodeThumbnail) -> bool {
        if self.graph.node(node).is_none() {
            return false;
        }
        if thumbnail.width == 0
            || thumbnail.height == 0
            || thumbnail.width > liucast_graph::THUMBNAIL_WIDTH
            || thumbnail.height > liucast_graph::THUMBNAIL_HEIGHT
            || thumbnail.pixels.len() != (thumbnail.width as usize) * (thumbnail.height as usize)
        {
            return false;
        }
        if let Some(existing) = self.node_thumbnails.get(&node) {
            if thumbnail.seq < existing.seq {
                return false;
            }
        }
        self.node_thumbnails.insert(node, thumbnail);
        true
    }

    pub fn node_thumbnail(&self, node: u64) -> Option<&NodeThumbnail> {
        self.node_thumbnails.get(&node)
    }

    pub fn clear_node_thumbnails(&mut self) {
        self.node_thumbnails.clear();
    }

    pub fn retain_widget_thumbnails(&mut self, active: &BTreeMap<u64, NodeThumbnail>) -> bool {
        let before = self.node_thumbnails.len();
        self.node_thumbnails.retain(|id, _| {
            !self
                .graph
                .node(*id)
                .is_some_and(|node| matches!(node.kind, NodeKind::Widget(_)))
                || active.contains_key(id)
        });
        before != self.node_thumbnails.len()
    }

    pub fn preview_graph(&self) -> &Graph {
        &self.graph
    }

    pub fn mock_enabled(&self) -> bool {
        self.mock_enabled
    }

    /// Records the short hardware summary shown in the status bar.
    pub fn set_hardware_status(&mut self, status: impl Into<String>) {
        self.hardware_status = status.into();
    }

    pub fn left_tab(&self) -> LeftTab {
        self.left_tab
    }

    pub fn select_left_tab(&mut self, tab: LeftTab) {
        self.left_tab = tab;
    }

    /// Compatibility entry point: the studio always uses the node workspace.
    pub fn set_view_mode(&mut self, _mode: ViewMode) {
        self.view_mode = ViewMode::Nodos;
        self.status = "vista: modo NODOS".into();
    }

    /// Restores the one-click `local-mkv-1min` preset and revalidates it.
    pub fn apply_graph_preset(&mut self) {
        self.apply_graph_preset_by_name("local-mkv-1min");
    }

    /// Loads a built-in preset into PREVIEW only (`16:9-twitch`,
    /// `dual-16x9-9x16`, `local-mkv-1min`). Unknown names are rejected without
    /// touching either graph; PROGRAM continues unchanged until CUT.
    pub fn apply_graph_preset_by_name(&mut self, name: &str) {
        let graph = match Graph::preset(name) {
            Ok(graph) => graph,
            Err(error) => {
                self.status = format!("preset rechazado: {error}");
                return;
            }
        };
        self.graph = graph;
        self.selected_node = None;
        self.selected_nodes.clear();
        self.node_params.clear();
        self.inspector_text_focus = false;
        self.inspector_focus_control = None;
        self.palette_query.clear();
        self.link_source = None;
        self.graph_valid = true;
        self.graph_status = format!("grafo: preset {name}");
        self.status = format!("grafo: preset {name} aplicado");
        self.sync_graph_controller();
    }

    pub fn select_node(&mut self, id: u64) -> Result<(), UiCoreError> {
        let node = self
            .graph
            .node(id)
            .ok_or_else(|| UiCoreError::InvalidState("nodo no encontrado".into()))?;
        self.selected_node = Some(id);
        self.selected_nodes = vec![id];
        self.inspector_text_focus = false;
        self.inspector_focus_control = None;
        self.status = format!(
            "nodo {id} {} | {} | {}",
            node.title,
            match self.controller.node_availability(node.kind) {
                NodeAvailability::Live => "LISTO",
                other => other.label_es(),
            },
            node.kind.label_es()
        );
        Ok(())
    }

    /// Rounds a graph coordinate to the 24px lattice when snapping is on.
    fn snap_axis(&self, value: i32, max: i32) -> i32 {
        if let Ok(snapped) = liucast_blood::studio_graph_snap(value, max, self.snap_enabled) {
            return snapped;
        }
        let value = value.clamp(0, max);
        if !self.snap_enabled {
            return value;
        }
        ((value + GRAPH_GRID / 2) / GRAPH_GRID * GRAPH_GRID).clamp(0, max)
    }

    pub fn move_node(&mut self, node: u64, x: i32, y: i32) -> Result<(), UiCoreError> {
        let x = self.snap_axis(x, GRAPH_MAX_X);
        let y = self.snap_axis(y, GRAPH_MAX_Y);
        self.graph.move_node(node, x, y)?;
        if !self.selected_nodes.contains(&node) {
            self.selected_nodes = vec![node];
        }
        self.selected_node = Some(node);
        self.sync_graph_controller();
        Ok(())
    }

    pub fn toggle_subgraph(&mut self, id: u32) -> Result<(), UiCoreError> {
        let collapsed = self.graph.toggle_subgraph(id)?;
        self.status = format!(
            "subgrafo {id} {}",
            if collapsed { "plegado" } else { "desplegado" }
        );
        self.sync_graph_controller();
        Ok(())
    }

    fn group_selected_nodes(&mut self) -> Result<(), UiCoreError> {
        let mut selected = self
            .graph
            .nodes
            .iter()
            .filter(|node| self.selected_nodes.contains(&node.id));
        let Some(first) = selected.next() else {
            return Err(UiCoreError::InvalidState(
                "selecciona al menos dos nodos".into(),
            ));
        };
        let parent = first.subgraph;
        if self.selected_nodes.len() < 2 {
            return Err(UiCoreError::InvalidState(
                "selecciona al menos dos nodos".into(),
            ));
        }
        let group = parent.and_then(|id| self.graph.subgraph(id));
        if selected.any(|node| node.subgraph != parent)
            || group.is_some_and(|group| group.is_compound())
        {
            return Err(UiCoreError::InvalidState(
                "agrupacion requiere un origen comun sin puertos publicados".into(),
            ));
        }
        if self
            .graph
            .subgraphs
            .iter()
            .any(|group| group.id == u32::MAX)
        {
            return Err(UiCoreError::InvalidState(
                "identificadores de grupos agotados".into(),
            ));
        }
        let id = self
            .graph
            .add_subgraph("GRUPO", group.and_then(|group| group.canvas));
        self.graph
            .subgraphs
            .last_mut()
            .expect("grupo recien creado")
            .title = format!("GRUPO {id}");
        for node in &mut self.graph.nodes {
            if self.selected_nodes.contains(&node.id) {
                node.subgraph = Some(id);
            }
        }
        self.sync_graph_controller();
        self.status = format!("grafico: grupo {id} creado");
        Ok(())
    }

    /// Re-runs DAG validation and updates `graph_valid`/`graph_status`.
    pub fn revalidate_graph(&mut self) {
        match self.graph.validate() {
            Ok(plan) => {
                self.graph_valid = true;
                self.graph_status = format!(
                    "GRAFO OK | {} nodos | {} cables | plan {} pasos",
                    self.graph.nodes.len(),
                    self.graph.edges.len(),
                    plan.order.len()
                );
            }
            Err(error) => {
                self.graph_valid = false;
                self.graph_status = format!("GRAFO: {error}");
            }
        }
    }

    /// Starts a typed link from an output port, or disconnects the existing
    /// cable of an input port when `out` is false.
    pub fn begin_link(&mut self, node: u64, port: u8, out: bool) {
        if out {
            self.link_source = Some((node, port, true));
            self.status = format!("cable: origen nodo {node} puerto {port}");
            return;
        }
        if let Some((from_node, from_port)) = self.graph.input_source(node, port) {
            self.graph.disconnect(from_node, from_port, node, port);
            self.link_source = None;
            self.revalidate_graph();
            self.sync_graph_controller();
            self.status = format!("cable quitado en nodo {node} puerto {port}");
        } else {
            self.link_source = None;
        }
    }

    /// Completes a pending link at an input port, or records the source when
    /// an output port is clicked first.
    pub fn complete_link(&mut self, node: u64, port: u8, out: bool) {
        if out {
            if self.link_source.is_none() {
                self.link_source = Some((node, port, true));
                self.status = format!("cable: origen nodo {node} puerto {port}");
            }
            return;
        }
        let Some((from_node, from_port, true)) = self.link_source.take() else {
            // No pending wire: clicking a wired input disconnects it, which is
            // the direct way to free a port from the node view.
            if let Some((from_node, from_port)) = self.graph.input_source(node, port) {
                self.graph.disconnect(from_node, from_port, node, port);
                self.revalidate_graph();
                self.sync_graph_controller();
                self.status = format!("cable quitado en nodo {node} puerto {port}");
            } else {
                self.status = "cable: elige primero un puerto de salida".into();
            }
            return;
        };
        let result = match self.graph.input_source(node, port) {
            Some((old_node, old_port)) => {
                let mut candidate = self.graph.clone();
                candidate.disconnect(old_node, old_port, node, port);
                candidate
                    .connect(from_node, from_port, node, port)
                    .map(|()| self.graph = candidate)
            }
            None => self.graph.connect(from_node, from_port, node, port),
        };
        match result {
            Ok(()) => {
                self.revalidate_graph();
                self.sync_graph_controller();
                self.status = format!("cable {from_node}:{from_port} -> {node}:{port}");
            }
            Err(error) => {
                self.status = format!("cable rechazado: {error}");
            }
        }
    }

    pub fn cancel_link(&mut self) {
        self.link_source = None;
    }

    /// Records PREVIEW edits only. PROGRAM is published exclusively by CUT.
    fn sync_graph_controller(&mut self) {
        self.record_graph_history();
    }

    fn graph_history_entry(&self) -> GraphHistoryEntry {
        GraphHistoryEntry {
            graph: self.graph.clone(),
            node_params: self.node_params.clone(),
        }
    }

    fn record_graph_history(&mut self) {
        self.node_drag = None;
        let current = self.graph_history_entry();
        if current == self.history_current {
            return;
        }
        if self.undo_graph.len() == GRAPH_HISTORY_LIMIT {
            self.undo_graph.remove(0);
        }
        self.undo_graph
            .push(std::mem::replace(&mut self.history_current, current));
        self.redo_graph.clear();
    }

    fn restore_graph_history(&mut self, entry: GraphHistoryEntry) {
        self.node_drag = None;
        self.graph = entry.graph.clone();
        self.node_params = entry.node_params.clone();
        self.history_current = entry;
        self.selected_nodes
            .retain(|id| self.graph.node(*id).is_some());
        self.selected_node = self
            .selected_node
            .filter(|id| self.graph.node(*id).is_some());
        self.link_source = None;
        self.marquee = None;
        self.inspector_text_focus = false;
        self.inspector_focus_control = None;
        self.node_thumbnails.clear();
        self.revalidate_graph();
    }

    pub fn undo_graph(&mut self) {
        if let Some(entry) = self.undo_graph.pop() {
            self.redo_graph.push(self.graph_history_entry());
            self.restore_graph_history(entry);
            self.status = "PREVIEW: deshacer".into();
        }
    }

    pub fn redo_graph(&mut self) {
        if let Some(entry) = self.redo_graph.pop() {
            self.undo_graph.push(self.graph_history_entry());
            self.restore_graph_history(entry);
            self.status = "PREVIEW: rehacer".into();
        }
    }

    /// Atomically compiles and publishes PREVIEW to PROGRAM. A rejected graph
    /// leaves the controller, committed parameters and monitor untouched.
    pub fn studio_cut(&mut self) -> Result<(), UiCoreError> {
        self.commit_studio_cut(true)
    }

    /// A recorder supplies its own PROGRAM monitor after adopting the plan.
    pub fn studio_cut_live(&mut self) -> Result<(), UiCoreError> {
        self.commit_studio_cut(false)
    }

    fn commit_studio_cut(&mut self, copy_preview: bool) -> Result<(), UiCoreError> {
        self.revalidate_graph();
        if !self.graph_valid {
            self.status = "CUT rechazado: PREVIEW invalido".into();
            return Err(UiCoreError::InvalidState(self.graph_status.clone()));
        }
        if let Err(error) = self.controller.set_graph(self.graph.clone()) {
            self.status = format!("CUT rechazado: {error}");
            return Err(error.into());
        }
        self.workspace.program_graph = self.graph.clone();
        self.workspace.program_node_params = self.node_params.clone();
        if copy_preview {
            self.workspace.program_preview = self.preview.clone();
        }
        self.status = "CUT: PREVIEW -> PROGRAM".into();
        Ok(())
    }

    /// `[B]` bypass: skips the node and routes its consumers straight to the
    /// upstream producer. Reports the new state in the status bar.
    pub fn toggle_node_bypass(&mut self, node: u64) -> Result<(), UiCoreError> {
        let flag = self.graph.toggle_node_bypass(node)?;
        self.status = format!("BYPASS nodo {node} {}", if flag { "ON" } else { "OFF" });
        self.revalidate_graph();
        self.sync_graph_controller();
        Ok(())
    }

    /// `[M]` mute: removes the node (and required-input dependants) from the
    /// active plan without stopping unrelated recording lanes.
    pub fn toggle_node_mute(&mut self, node: u64) -> Result<(), UiCoreError> {
        let flag = self.graph.toggle_node_muted(node)?;
        self.status = format!("MUTE nodo {node} {}", if flag { "ON" } else { "OFF" });
        self.revalidate_graph();
        self.sync_graph_controller();
        Ok(())
    }

    /// `[S]` solo: keeps only the solo node plus its ancestors and descendants
    /// active.
    pub fn toggle_node_solo(&mut self, node: u64) -> Result<(), UiCoreError> {
        let flag = self.graph.toggle_node_solo(node)?;
        self.status = format!("SOLO nodo {node} {}", if flag { "ON" } else { "OFF" });
        self.revalidate_graph();
        self.sync_graph_controller();
        Ok(())
    }

    /// Ctrl/Shift+click selection: adds or removes a node from the selection
    /// set without dropping the others. The last toggled node stays primary.
    pub fn toggle_node_selection(&mut self, id: u64) -> Result<(), UiCoreError> {
        if self.graph.node(id).is_none() {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        }
        if let Some(index) = self.selected_nodes.iter().position(|item| *item == id) {
            self.selected_nodes.remove(index);
            self.selected_node = self.selected_nodes.last().copied();
            self.status = format!("seleccion: {} nodos", self.selected_nodes.len());
        } else {
            self.selected_nodes.push(id);
            self.selected_node = Some(id);
            self.status = format!(
                "nodo {id} anadido a seleccion ({} nodos)",
                self.selected_nodes.len()
            );
        }
        self.inspector_text_focus = false;
        self.inspector_focus_control = None;
        Ok(())
    }

    pub fn clear_node_selection(&mut self) {
        self.selected_nodes.clear();
        self.selected_node = None;
        self.inspector_text_focus = false;
        self.inspector_focus_control = None;
    }

    /// Starts a marquee box (graph-local pixels) that selects nodes on release.
    pub fn begin_marquee(&mut self, x: i32, y: i32) {
        let x = x.clamp(0, GRAPH_MAX_X + NODE_WIDTH);
        let y = y.clamp(0, GRAPH_MAX_Y + NODE_HEIGHT);
        self.marquee = Some((x, y, x, y));
        self.inspector_text_focus = false;
        self.inspector_focus_control = None;
    }

    pub fn update_marquee(&mut self, x: i32, y: i32) {
        let x = x.clamp(0, GRAPH_MAX_X + NODE_WIDTH);
        let y = y.clamp(0, GRAPH_MAX_Y + NODE_HEIGHT);
        if let Some((x0, y0, _, _)) = self.marquee {
            self.marquee = Some((x0, y0, x, y));
        }
    }

    /// Ends the marquee box: every visible node whose box intersects it becomes
    /// selected. Tiny boxes (a click) clear the selection instead.
    pub fn end_marquee(&mut self) {
        let Some((x0, y0, x1, y1)) = self.marquee.take() else {
            return;
        };
        let (min_x, max_x) = (x0.min(x1), x0.max(x1));
        let (min_y, max_y) = (y0.min(y1), y0.max(y1));
        if max_x - min_x < 4 && max_y - min_y < 4 {
            self.clear_node_selection();
            self.status = "seleccion vacia".into();
            return;
        }
        let collapsed: Vec<u32> = self
            .graph
            .subgraphs
            .iter()
            .filter(|subgraph| subgraph.collapsed)
            .map(|subgraph| subgraph.id)
            .collect();
        let mut selected: Vec<u64> = Vec::new();
        for node in &self.graph.nodes {
            if node.subgraph.is_some_and(|id| collapsed.contains(&id)) {
                continue;
            }
            let nx1 = node.x + NODE_WIDTH;
            let ny1 = node.y + NODE_HEIGHT;
            if node.x < max_x && nx1 > min_x && node.y < max_y && ny1 > min_y {
                selected.push(node.id);
            }
        }
        selected.sort_unstable();
        self.selected_node = selected.last().copied();
        self.selected_nodes = selected;
        self.status = format!("seleccion: {} nodos", self.selected_nodes.len());
    }

    fn begin_node_drag(&mut self, anchor: u64) -> Result<(), UiCoreError> {
        self.node_drag = None;
        let node = self
            .graph
            .node(anchor)
            .ok_or(liucast_graph::GraphError::UnknownNode(anchor))?;
        let origin = (node.x, node.y);
        let mut nodes = Vec::new();
        let mut x_limits = (-origin.0, GRAPH_MAX_X - origin.0);
        let mut y_limits = (-origin.1, GRAPH_MAX_Y - origin.1);
        let use_selection = self.selected_nodes.contains(&anchor);
        for node in &self.graph.nodes {
            if node.id != anchor
                && (!use_selection
                    || !self.selected_nodes.contains(&node.id)
                    || node
                        .subgraph
                        .and_then(|id| self.graph.subgraph(id))
                        .is_some_and(|group| group.collapsed))
            {
                continue;
            }
            nodes.push((node.id, node.x, node.y));
            x_limits.0 = x_limits.0.max(-node.x);
            x_limits.1 = x_limits.1.min(GRAPH_MAX_X - node.x);
            y_limits.0 = y_limits.0.max(-node.y);
            y_limits.1 = y_limits.1.min(GRAPH_MAX_Y - node.y);
        }
        self.node_drag = Some(NodeDrag {
            origin,
            nodes,
            x_limits,
            y_limits,
            offset: (0, 0),
        });
        Ok(())
    }

    fn update_node_drag(&mut self, dx: i32, dy: i32) {
        let Some(drag) = &self.node_drag else { return };
        let snapped_delta = |delta: i32, origin: i32, max: i32, (low, high): (i32, i32)| {
            if delta == 0 {
                return 0;
            }
            (self.snap_axis(origin.saturating_add(delta), max) - origin).clamp(low, high)
        };
        let offset = (
            snapped_delta(dx, drag.origin.0, GRAPH_MAX_X, drag.x_limits),
            snapped_delta(dy, drag.origin.1, GRAPH_MAX_Y, drag.y_limits),
        );
        if let Some(drag) = &mut self.node_drag {
            drag.offset = offset;
        }
    }

    fn graph_for_display(&self) -> Graph {
        let mut graph = self.graph.clone();
        if let Some(drag) = &self.node_drag {
            drag.apply(&mut graph);
        }
        graph
    }

    fn end_node_drag(&mut self, commit: bool) {
        if let Some(drag) = self
            .node_drag
            .take()
            .filter(|drag| commit && drag.offset != (0, 0))
        {
            drag.apply(&mut self.graph);
            self.record_graph_history();
        }
    }

    /// Group drag: moves every listed node keeping its relative layout, with
    /// optional grid snap.
    pub fn move_nodes(&mut self, positions: Vec<(u64, i32, i32)>) -> Result<(), UiCoreError> {
        let mut changed = false;
        for (node, x, y) in positions {
            let x = self.snap_axis(x, GRAPH_MAX_X);
            let y = self.snap_axis(y, GRAPH_MAX_Y);
            if self.graph.node(node).is_some() {
                self.graph.move_node(node, x, y)?;
                changed = true;
            }
        }
        if changed {
            self.sync_graph_controller();
        }
        Ok(())
    }

    /// Removes every selected node (and its incident cables) from the graph.
    pub fn delete_selected_nodes(&mut self) -> Result<(), UiCoreError> {
        let ids = self.selected_nodes.clone();
        if ids.is_empty() {
            self.status = "sin nodos seleccionados".into();
            return Ok(());
        }
        let mut removed = 0usize;
        for id in ids {
            if self.graph.remove_node(id).is_ok() {
                self.node_params.remove(&id);
                removed += 1;
            }
        }
        self.selected_nodes.clear();
        self.selected_node = None;
        self.inspector_text_focus = false;
        self.inspector_focus_control = None;
        if removed > 0 {
            self.revalidate_graph();
            self.sync_graph_controller();
        }
        self.status = format!("eliminados {removed} nodos");
        Ok(())
    }

    /// Alt+click quick disconnect: drops every cable entering or leaving a node.
    pub fn disconnect_node(&mut self, id: u64) -> Result<(), UiCoreError> {
        if self.graph.node(id).is_none() {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        }
        let before = self.graph.edges.len();
        self.graph
            .edges
            .retain(|edge| edge.from_node != id && edge.to_node != id);
        let removed = before - self.graph.edges.len();
        self.link_source = None;
        self.revalidate_graph();
        self.sync_graph_controller();
        self.status = format!("cables quitados: nodo {id} ({removed})");
        Ok(())
    }

    /// Alt+click on a port: disconnects all wires of one output port or the wire
    /// of one input port.
    pub fn disconnect_port(&mut self, node: u64, port: u8, out: bool) {
        if self.graph.node(node).is_none() {
            return;
        }
        let before = self.graph.edges.len();
        if out {
            self.graph
                .edges
                .retain(|edge| !(edge.from_node == node && edge.from_port == port));
        } else {
            self.graph
                .edges
                .retain(|edge| !(edge.to_node == node && edge.to_port == port));
        }
        let removed = before - self.graph.edges.len();
        self.link_source = None;
        self.revalidate_graph();
        self.sync_graph_controller();
        if removed > 0 {
            self.status = format!("cable quitado: nodo {node} puerto {port}");
        }
    }

    pub fn toggle_snap_grid(&mut self) {
        self.snap_enabled = !self.snap_enabled;
        self.status = format!(
            "snap rejilla {} ({} px)",
            if self.snap_enabled { "ON" } else { "OFF" },
            GRAPH_GRID
        );
    }

    pub fn toggle_palette(&mut self) {
        self.palette_open = !self.palette_open;
        if self.palette_open {
            self.palette_selected = 0;
        }
        self.status = if self.palette_open {
            format!(
                "paleta: {} | escribe para buscar",
                self.palette_category.label_es()
            )
        } else {
            "paleta cerrada".into()
        };
    }

    pub fn set_palette_category(&mut self, category: PaletteCategory) {
        self.palette_category = category;
        self.palette_open = true;
        self.palette_selected = 0;
        let count = self.palette_results().len();
        self.status = format!("paleta: {} | {count} nodos", category.label_es());
    }

    pub fn palette_char(&mut self, ch: char) {
        if self.palette_query.chars().count() < 24 && !ch.is_control() {
            self.palette_query.push(ch);
            self.palette_open = true;
            self.palette_selected = 0;
        }
    }

    pub fn palette_backspace(&mut self) {
        self.palette_query.pop();
        self.palette_selected = 0;
    }

    pub fn set_available_webcams(&mut self, devices: Vec<(String, String)>) {
        self.available_webcams = devices;
    }

    fn palette_scroll(&mut self, delta: isize) {
        let len = self.palette_results().len().max(1);
        self.palette_selected =
            (self.palette_selected as isize + delta).rem_euclid(len as isize) as usize;
    }

    pub fn palette_selected_kind(&self) -> Option<NodeKind> {
        self.palette_results().get(self.palette_selected).cloned()
    }

    fn palette_add_selected(&mut self) -> Result<u64, UiCoreError> {
        let kind = self
            .palette_selected_kind()
            .ok_or_else(|| UiCoreError::InvalidState("palette: no selected item".into()))?;
        self.palette_add(kind)
    }

    /// Node palette results: category kinds whose Spanish label, internal name
    /// or type match the case-insensitive query.
    pub fn palette_results(&self) -> Vec<NodeKind> {
        let query = self.palette_query.trim().to_lowercase();
        self.palette_category
            .kinds()
            .into_iter()
            .filter(|kind| {
                if query.is_empty() {
                    return true;
                }
                kind.label_es().to_lowercase().contains(&query)
                    || kind.name().to_lowercase().contains(&query)
                    || kind.type_name().to_lowercase().contains(&query)
            })
            .collect()
    }

    /// Adds a node from the palette at the next free slot of the graph canvas,
    /// selects it and revalidates the DAG.
    pub fn palette_add(&mut self, kind: NodeKind) -> Result<u64, UiCoreError> {
        let slot = self.graph.nodes.len() as i32 % 6;
        let x = self.snap_axis(200 + (slot % 3) * 32, GRAPH_MAX_X);
        let y = self.snap_axis(190 + (slot / 3) * 40, GRAPH_MAX_Y);
        let subgraph = self.graph.subgraphs.first().map(|subgraph| subgraph.id);
        let id = self.graph.add_node(kind, x, y, subgraph)?;
        self.node_params.remove(&id);
        self.wire_palette_node(id, kind);
        self.selected_nodes = vec![id];
        self.selected_node = Some(id);
        self.inspector_text_focus = false;
        self.inspector_focus_control = None;
        self.palette_open = false;
        self.revalidate_graph();
        self.sync_graph_controller();
        self.status = format!("nodo {id} {} anadido", kind.label_es());
        Ok(id)
    }

    /// Inserts a newly added LUT, chroma or Effect node onto the live video or
    /// overlay path so PREVIEW/PROGRAM execute it without a manual rewire.
    fn wire_palette_node(&mut self, id: u64, kind: NodeKind) {
        match kind {
            NodeKind::Filter(FilterKind::Lut | FilterKind::ChromaKey) => {
                self.insert_rgb_filter(id);
            }
            NodeKind::Widget(WidgetNodeKind::Effect) => {
                let _ = self.graph.set_node_param(id, "shader_language", "liucast");
                let _ = self.graph.set_node_param(id, "shader", "invert");
                self.insert_overlay_effect(id);
            }
            _ => {}
        }
    }

    fn insert_rgb_filter(&mut self, filter: u64) {
        let Some(capture) = self.graph.nodes.iter().find_map(|node| match node.kind {
            NodeKind::Capture(kind) if kind != CaptureNodeKind::AlsaAudio => Some(node.id),
            _ => None,
        }) else {
            return;
        };
        let outgoing: Vec<(u64, u8)> = self
            .graph
            .edges
            .iter()
            .filter(|edge| edge.from_node == capture && edge.from_port == 0 && !edge.is_feedback())
            .map(|edge| (edge.to_node, edge.to_port))
            .collect();
        if outgoing.is_empty() {
            return;
        }
        for (to_node, to_port) in outgoing {
            self.graph.disconnect(capture, 0, to_node, to_port);
            if self.graph.connect(capture, 0, filter, 0).is_err() {
                let _ = self.graph.connect(capture, 0, to_node, to_port);
                return;
            }
            if self.graph.connect(filter, 0, to_node, to_port).is_err() {
                let _ = self.graph.disconnect(capture, 0, filter, 0);
                let _ = self.graph.connect(capture, 0, to_node, to_port);
            }
        }
    }

    fn insert_overlay_effect(&mut self, effect: u64) {
        let outputs: Vec<u64> = self
            .graph
            .nodes
            .iter()
            .filter(|node| matches!(node.kind, NodeKind::Output(_)))
            .map(|node| node.id)
            .collect();
        for output in outputs {
            let incoming =
                self.graph.edges.iter().find(|edge| {
                    edge.to_node == output && edge.to_port == 2 && !edge.is_feedback()
                });
            if let Some(edge) = incoming {
                let from_node = edge.from_node;
                let from_port = edge.from_port;
                self.graph.disconnect(from_node, from_port, output, 2);
                if self.graph.connect(from_node, from_port, effect, 0).is_err()
                    || self.graph.connect(effect, 0, output, 2).is_err()
                {
                    let _ = self.graph.disconnect(from_node, from_port, effect, 0);
                    let _ = self.graph.disconnect(effect, 0, output, 2);
                    let _ = self.graph.connect(from_node, from_port, output, 2);
                }
            } else if self.graph.connect(effect, 0, output, 2).is_err() {
                continue;
            }
        }
    }

    fn refresh_node_status(&mut self, node: u64, detail: &str) {
        self.status = format!("nodo {node}: {detail}");
    }

    /// Persists one inspector parameter in PREVIEW and its bounded history.
    /// Invalid wiring remains editable; no inspector edit reaches PROGRAM.
    fn commit_node_param(
        &mut self,
        node: u64,
        control: InspectorControl,
        value: &str,
    ) -> Result<bool, UiCoreError> {
        let Some(key) = control.param_key() else {
            return Ok(false);
        };
        if self.graph.node(node).is_none() {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        }
        self.graph.set_node_param(node, key, value)?;
        self.revalidate_graph();
        self.record_graph_history();
        Ok(self.graph_valid)
    }

    fn require_node(&mut self, node: u64) -> bool {
        if self.graph.node(node).is_some() {
            return true;
        }
        self.status = "nodo no encontrado".into();
        false
    }

    pub fn node_crop_delta(&mut self, node: u64, delta: i32) -> Result<(), UiCoreError> {
        if self.graph.node(node).is_none() {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        }
        let params = self.node_params.entry(node).or_default();
        let next = i32::from(params.crop_percent) + delta;
        params.crop_percent = u8::try_from(next.clamp(0, 100)).unwrap_or(0);
        let value = params.crop_percent;
        if self.graph.node(node).is_some() {
            let _ = self.commit_node_param(node, InspectorControl::Crop, &value.to_string());
        }
        self.refresh_node_status(node, &format!("crop {value}%"));
        Ok(())
    }

    pub fn node_scale_delta(&mut self, node: u64, delta: i32) -> Result<(), UiCoreError> {
        if self.graph.node(node).is_none() {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        }
        let params = self.node_params.entry(node).or_default();
        let next = i32::from(params.scale_tenths) + delta;
        params.scale_tenths = u8::try_from(next.clamp(10, 40)).unwrap_or(10);
        let tenths = params.scale_tenths;
        if self.graph.node(node).is_some() {
            let _ = self.commit_node_param(node, InspectorControl::Scale, &tenths.to_string());
        }
        self.refresh_node_status(node, &format!("escala {}.{}x", tenths / 10, tenths % 10));
        Ok(())
    }

    pub fn node_gain_delta(&mut self, node: u64, delta: i32) -> Result<(), UiCoreError> {
        if self.graph.node(node).is_none() {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        }
        let params = self.node_params.entry(node).or_default();
        let next = i32::from(params.gain_db) + delta;
        params.gain_db = i8::try_from(next.clamp(-60, 12)).unwrap_or(0);
        let gain = params.gain_db;
        if self.graph.node(node).is_some() {
            let _ = self.commit_node_param(node, InspectorControl::Gain, &gain.to_string());
        }
        self.refresh_node_status(node, &format!("ganancia {gain} dB"));
        Ok(())
    }

    pub fn toggle_node_param_mute(&mut self, node: u64) -> Result<(), UiCoreError> {
        if self.graph.node(node).is_none() {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        }
        let params = self.node_params.entry(node).or_default();
        params.mute = !params.mute;
        let flag = params.mute;
        let _ = self.commit_node_param(node, InspectorControl::Mute, &flag.to_string());
        self.refresh_node_status(node, &format!("mute {}", if flag { "ON" } else { "OFF" }));
        Ok(())
    }

    pub fn toggle_node_mock(&mut self, node: u64) -> Result<(), UiCoreError> {
        if self.graph.node(node).is_none() {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        }
        let params = self.node_params.entry(node).or_default();
        params.mock = !params.mock;
        let flag = params.mock;
        let _ = self.commit_node_param(node, InspectorControl::Mock, &flag.to_string());
        self.refresh_node_status(node, &format!("mock {}", if flag { "ON" } else { "OFF" }));
        Ok(())
    }

    /// Toggles keyboard editing of the contextual inspector text/ingest field.
    pub fn toggle_inspector_text_focus(&mut self, node: u64) -> Result<(), UiCoreError> {
        if self.graph.node(node).is_none() {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        }
        self.inspector_text_focus = !self.inspector_text_focus;
        if !self.inspector_text_focus {
            self.inspector_focus_control = None;
        }
        self.selected_node = Some(node);
        self.status = if self.inspector_text_focus {
            format!("nodo {node}: edita el campo y pulsa ESC")
        } else {
            format!("nodo {node}: edicion terminada")
        };
        Ok(())
    }

    pub fn node_text_char(&mut self, node: u64, ch: char) -> Result<(), UiCoreError> {
        if self.graph.node(node).is_none() {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        }
        let params = self.node_params.entry(node).or_default();
        if params.text.chars().count() < 40 && !ch.is_control() {
            params.text.push(ch);
        }
        let value = params.text.clone();
        let _ = self.commit_node_param(node, InspectorControl::Text, &value);
        Ok(())
    }

    pub fn node_text_backspace(&mut self, node: u64) -> Result<(), UiCoreError> {
        if self.graph.node(node).is_none() {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        }
        if let Some(params) = self.node_params.get_mut(&node) {
            params.text.pop();
        }
        let value = self
            .node_params
            .get(&node)
            .map(|params| params.text.clone())
            .unwrap_or_default();
        let _ = self.commit_node_param(node, InspectorControl::Text, &value);
        Ok(())
    }

    /// Editable parameters of a node, seeded with the node-kind defaults
    /// (e.g. the local output file name) so typing never starts from blank
    /// after the inspector showed the default value.
    fn node_params_entry(&mut self, node: u64) -> Option<&mut NodeParams> {
        let graph_node = self.graph.node(node)?;
        Some(
            self.node_params
                .entry(node)
                .or_insert_with(|| Self::seed_node_params(graph_node)),
        )
    }

    fn seed_node_params(node: &liucast_graph::GraphNode) -> NodeParams {
        let default_ingest = match node.kind {
            NodeKind::Output(kind) => Self::default_ingest_for(kind),
            _ => String::new(),
        };
        let mut params = NodeParams {
            ingest: default_ingest,
            ..NodeParams::default()
        };
        for published in &node.params {
            params.set_value(&published.key, &published.value);
        }
        params
    }

    pub fn node_ingest_char(&mut self, node: u64, ch: char) -> Result<(), UiCoreError> {
        let Some(params) = self.node_params_entry(node) else {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        };
        if params.ingest.chars().count() < 80 && !ch.is_control() {
            params.ingest.push(ch);
        }
        let value = params.ingest.clone();
        let _ = self.commit_node_param(node, InspectorControl::Ingest, &value);
        Ok(())
    }

    pub fn node_ingest_backspace(&mut self, node: u64) -> Result<(), UiCoreError> {
        let Some(params) = self.node_params_entry(node) else {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        };
        params.ingest.pop();
        let value = params.ingest.clone();
        let _ = self.commit_node_param(node, InspectorControl::Ingest, &value);
        Ok(())
    }

    /// Typed character for the focused inspector field (`TEXTO` -> `text`,
    /// `SALIDA` -> `ingest`, `VideoSource` -> `source`, `Device` -> `device`).
    /// Ignored when no field is focused.
    pub fn inspector_char(&mut self, ch: char) -> Result<(), UiCoreError> {
        if !self.inspector_text_focus {
            return Ok(());
        }
        let Some(node) = self.selected_node else {
            return Ok(());
        };
        if let Some(control) = self.inspector_focus_control {
            match control {
                InspectorControl::VideoSource => return self.node_source_char(node, ch),
                InspectorControl::Device => return self.node_device_char(node, ch),
                InspectorControl::LutFile => return self.node_lut_file_char(node, ch),
                InspectorControl::KeyColor => return self.node_key_color_char(node, ch),
                _ => {}
            }
        }
        match self.graph.node(node).map(|item| item.kind) {
            Some(NodeKind::Widget(WidgetNodeKind::Text)) => self.node_text_char(node, ch),
            Some(NodeKind::Output(_)) => self.node_ingest_char(node, ch),
            _ => Ok(()),
        }
    }

    /// Backspace for the focused inspector field.
    pub fn inspector_backspace(&mut self) -> Result<(), UiCoreError> {
        if !self.inspector_text_focus {
            return Ok(());
        }
        let Some(node) = self.selected_node else {
            return Ok(());
        };
        if let Some(control) = self.inspector_focus_control {
            match control {
                InspectorControl::VideoSource => return self.node_source_backspace(node),
                InspectorControl::Device => return self.node_device_backspace(node),
                InspectorControl::LutFile => return self.node_lut_file_backspace(node),
                InspectorControl::KeyColor => return self.node_key_color_backspace(node),
                _ => {}
            }
        }
        match self.graph.node(node).map(|item| item.kind) {
            Some(NodeKind::Widget(WidgetNodeKind::Text)) => self.node_text_backspace(node),
            Some(NodeKind::Output(_)) => self.node_ingest_backspace(node),
            _ => Ok(()),
        }
    }

    /// Leaves keyboard editing of the inspector field (ESC while focused).
    pub fn blur_inspector(&mut self) {
        self.inspector_focus_control = None;
        if self.inspector_text_focus {
            self.inspector_text_focus = false;
            if let Some(node) = self.selected_node {
                self.status = format!("nodo {node}: edicion terminada");
            }
        }
    }

    // --- Extended inspector rows ---------------------------------------

    /// `-`/`+` step on any numeric inspector control (legacy ones keep their
    /// classic handlers so clamp/status behaviour stays identical).
    pub fn node_param_step(
        &mut self,
        node: u64,
        control: InspectorControl,
        delta: i32,
    ) -> Result<(), UiCoreError> {
        if !self.require_node(node) {
            return Ok(());
        }
        match control {
            InspectorControl::Crop => return self.node_crop_delta(node, delta),
            InspectorControl::Scale => return self.node_scale_delta(node, delta),
            InspectorControl::Gain => return self.node_gain_delta(node, delta),
            _ => {}
        }
        if control.kind() != InspectorControlKind::Step {
            return Ok(());
        }
        let detail = self
            .node_params_entry(node)
            .map(|params| params.step_control(control, delta))
            .unwrap_or_default();
        if detail.is_empty() {
            return Ok(());
        }
        let value = self
            .node_params
            .get(&node)
            .and_then(|params| control.param_key().and_then(|k| params.value_for(k)))
            .unwrap_or_default();
        self.commit_node_param(node, control, &value)?;
        self.refresh_node_status(node, &detail);
        Ok(())
    }

    /// `SI/NO` toggle on any boolean inspector control (`BYPASS` toggles the
    /// node flag through the atomic hot-swap path).
    pub fn node_param_toggle(
        &mut self,
        node: u64,
        control: InspectorControl,
    ) -> Result<(), UiCoreError> {
        if !self.require_node(node) {
            return Ok(());
        }
        match control {
            InspectorControl::Mute => return self.toggle_node_param_mute(node),
            InspectorControl::Mock => return self.toggle_node_mock(node),
            InspectorControl::Bypass => return self.toggle_node_bypass(node),
            _ => {}
        }
        if control.kind() != InspectorControlKind::Toggle {
            return Ok(());
        }
        let detail = self
            .node_params_entry(node)
            .map(|params| params.toggle_control(control))
            .unwrap_or_default();
        if detail.is_empty() {
            return Ok(());
        }
        let value = self
            .node_params
            .get(&node)
            .and_then(|params| control.param_key().and_then(|k| params.value_for(k)))
            .unwrap_or_default();
        self.commit_node_param(node, control, &value)?;
        self.refresh_node_status(node, &detail);
        Ok(())
    }

    /// Wrapping choice button (`VALOR >`) on cycle inspector controls.
    pub fn node_param_cycle(
        &mut self,
        node: u64,
        control: InspectorControl,
    ) -> Result<(), UiCoreError> {
        if !self.require_node(node) {
            return Ok(());
        }
        if control.kind() != InspectorControlKind::Cycle {
            return Ok(());
        }
        let detail = self
            .node_params_entry(node)
            .map(|params| params.cycle_control(control))
            .unwrap_or_default();
        if detail.is_empty() {
            return Ok(());
        }
        let value = self
            .node_params
            .get(&node)
            .and_then(|params| control.param_key().and_then(|k| params.value_for(k)))
            .unwrap_or_default();
        self.commit_node_param(node, control, &value)?;
        self.refresh_node_status(node, &detail);
        Ok(())
    }

    /// Focuses a text-bearing inspector row. Legacy `TEXTO`/`ingest` fields keep
    /// their classic toggle; `FUENTE`/`DISPOSITIVO` own the keyboard while
    /// `inspector_focus_control` points at them.
    pub fn node_param_text_focus(
        &mut self,
        node: u64,
        control: InspectorControl,
    ) -> Result<(), UiCoreError> {
        if !self.require_node(node) {
            return Ok(());
        }
        match control {
            InspectorControl::Text | InspectorControl::Ingest => {
                self.inspector_focus_control = None;
                self.toggle_inspector_text_focus(node)
            }
            InspectorControl::VideoSource | InspectorControl::Device => {
                if self.inspector_text_focus
                    && self.inspector_focus_control == Some(control)
                    && self.selected_node == Some(node)
                {
                    self.blur_inspector();
                    return Ok(());
                }
                self.selected_node = Some(node);
                self.inspector_text_focus = true;
                self.inspector_focus_control = Some(control);
                self.status = format!("nodo {node}: edita el campo y pulsa ESC");
                Ok(())
            }
            InspectorControl::LutFile | InspectorControl::KeyColor => {
                if self.inspector_text_focus
                    && self.inspector_focus_control == Some(control)
                    && self.selected_node == Some(node)
                {
                    self.blur_inspector();
                    return Ok(());
                }
                self.selected_node = Some(node);
                self.inspector_text_focus = true;
                self.inspector_focus_control = Some(control);
                self.status = format!("nodo {node}: edita el campo y pulsa ESC");
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub fn node_source_char(&mut self, node: u64, ch: char) -> Result<(), UiCoreError> {
        let Some(params) = self.node_params_entry(node) else {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        };
        if params.source.chars().count() < 80 && !ch.is_control() {
            params.source.push(ch);
        }
        let value = params.source.clone();
        let _ = self.commit_node_param(node, InspectorControl::VideoSource, &value);
        Ok(())
    }

    pub fn node_source_backspace(&mut self, node: u64) -> Result<(), UiCoreError> {
        let Some(params) = self.node_params_entry(node) else {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        };
        params.source.pop();
        let value = params.source.clone();
        let _ = self.commit_node_param(node, InspectorControl::VideoSource, &value);
        Ok(())
    }

    pub fn node_device_char(&mut self, node: u64, ch: char) -> Result<(), UiCoreError> {
        let Some(params) = self.node_params_entry(node) else {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        };
        if params.device.chars().count() < 80 && !ch.is_control() {
            params.device.push(ch);
        }
        let value = params.device.clone();
        let _ = self.commit_node_param(node, InspectorControl::Device, &value);
        Ok(())
    }

    pub fn node_device_backspace(&mut self, node: u64) -> Result<(), UiCoreError> {
        let Some(params) = self.node_params_entry(node) else {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        };
        params.device.pop();
        let value = params.device.clone();
        let _ = self.commit_node_param(node, InspectorControl::Device, &value);
        Ok(())
    }

    /// Commits a previously validated LUT path as one PREVIEW history entry.
    pub fn set_lut_file(&mut self, node: u64, path: &str) -> Result<(), UiCoreError> {
        if !matches!(
            self.graph.node(node).map(|node| node.kind),
            Some(NodeKind::Filter(FilterKind::Lut))
        ) {
            return Err(UiCoreError::InvalidState("selecciona un nodo LUT".into()));
        }
        if path.chars().any(char::is_control) || path.chars().count() > 512 {
            return Err(UiCoreError::InvalidState(
                "ruta LUT invalida o demasiado larga".into(),
            ));
        }
        self.graph.set_node_param(node, "lut_file", path)?;
        self.node_params_entry(node)
            .expect("validated LUT node")
            .lut_file = path.to_string();
        self.revalidate_graph();
        self.record_graph_history();
        self.status =
            format!("LUT nodo {node}: ruta aplicada a PREVIEW; PROGRAM no cambia hasta CUT");
        Ok(())
    }

    /// Typed character for the legacy LUT path field.
    pub fn node_lut_file_char(&mut self, node: u64, ch: char) -> Result<(), UiCoreError> {
        let Some(params) = self.node_params_entry(node) else {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        };
        if params.lut_file.chars().count() < 80 && !ch.is_control() {
            params.lut_file.push(ch);
        }
        let value = params.lut_file.clone();
        let _ = self.commit_node_param(node, InspectorControl::LutFile, &value);
        Ok(())
    }

    pub fn node_lut_file_backspace(&mut self, node: u64) -> Result<(), UiCoreError> {
        let Some(params) = self.node_params_entry(node) else {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        };
        params.lut_file.pop();
        let value = params.lut_file.clone();
        let _ = self.commit_node_param(node, InspectorControl::LutFile, &value);
        Ok(())
    }

    /// Typed character for the chroma key colour (`#RRGGBB` only).
    pub fn node_key_color_char(&mut self, node: u64, ch: char) -> Result<(), UiCoreError> {
        let Some(params) = self.node_params_entry(node) else {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        };
        if params.key_color.chars().count() < 7
            && (ch == '#' || ch.is_ascii_hexdigit())
            && !ch.is_control()
        {
            params.key_color.push(ch);
        }
        let value = params.key_color.clone();
        let _ = self.commit_node_param(node, InspectorControl::KeyColor, &value);
        Ok(())
    }

    pub fn node_key_color_backspace(&mut self, node: u64) -> Result<(), UiCoreError> {
        let Some(params) = self.node_params_entry(node) else {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        };
        params.key_color.pop();
        let value = params.key_color.clone();
        let _ = self.commit_node_param(node, InspectorControl::KeyColor, &value);
        Ok(())
    }

    /// One-shot inspector action: `PROBAR` publishes the next offline mock
    /// event into the widget bus; `PREFLIGHT` reports an honest offline check
    /// of the output node (no network session is ever opened).
    pub fn node_param_trigger(
        &mut self,
        node: u64,
        control: InspectorControl,
    ) -> Result<(), UiCoreError> {
        if !self.require_node(node) {
            return Ok(());
        }
        match control {
            InspectorControl::MockTrigger => {
                if !self.mock_enabled {
                    self.status = "MOCK OFF: activa MOCK para probar".into();
                    return Ok(());
                }
                if self.publish_next_mock_event() {
                    if let Some(params) = self.node_params_entry(node) {
                        params.mock_trigger = params.mock_trigger.saturating_add(1);
                    }
                    let value = self
                        .node_params
                        .get(&node)
                        .map(|params| params.mock_trigger.to_string())
                        .unwrap_or_default();
                    let _ = self.commit_node_param(node, control, &value);
                    self.refresh_node_status(node, "evento mock publicado");
                } else {
                    self.refresh_node_status(node, "sin eventos mock");
                }
            }
            InspectorControl::Preflight => {
                let Some(NodeKind::Output(kind)) = self.graph.node(node).map(|item| item.kind)
                else {
                    return Ok(());
                };
                let availability = self.controller.node_availability(NodeKind::Output(kind));
                let estado = match kind {
                    OutputNodeKind::Mkv | OutputNodeKind::Fmp4 => "LOCAL",
                    _ if availability == NodeAvailability::Live => "LISTO",
                    _ => availability.label_es(),
                };
                let ingest = self
                    .node_params
                    .get(&node)
                    .map(|params| params.ingest.clone())
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| Self::default_ingest_for(kind));
                let dest_ok = !ingest.trim().is_empty();
                let ready = matches!(kind, OutputNodeKind::Mkv | OutputNodeKind::Fmp4)
                    || (availability == NodeAvailability::Live && dest_ok);
                if let Some(params) = self.node_params_entry(node) {
                    params.preflight = ready;
                }
                let value = ready.to_string();
                let _ = self.commit_node_param(node, control, &value);
                self.status = format!(
                    "PREFLIGHT {estado}: {} | destino {}",
                    if ready { "OK" } else { "SIN SESION" },
                    if dest_ok { "OK" } else { "FALTA CLAVE" }
                );
            }
            _ => {}
        }
        Ok(())
    }

    // --- Scene CRUD (modular left panel) -------------------------------

    pub fn create_scene(&mut self) -> Result<SceneId, UiCoreError> {
        let next = self
            .controller
            .profile()
            .scenes
            .iter()
            .map(|scene| scene.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let name = format!("ESCENA {next}");
        let id = self.controller.create_scene(&name)?;
        self.status = format!("escena {id} {name} creada");
        Ok(id)
    }

    pub fn duplicate_scene(&mut self, id: SceneId) -> Result<SceneId, UiCoreError> {
        let new_id = self.controller.duplicate_scene(id)?;
        let name = self
            .controller
            .profile()
            .scenes
            .iter()
            .find(|scene| scene.id == new_id)
            .map(|scene| scene.name.clone())
            .unwrap_or_default();
        self.status = format!("escena {new_id} {name} duplicada");
        Ok(new_id)
    }

    pub fn begin_rename_scene(&mut self, id: SceneId) {
        let Some(scene) = self
            .controller
            .profile()
            .scenes
            .iter()
            .find(|scene| scene.id == id)
        else {
            self.status = format!("escena {id} no encontrada");
            return;
        };
        self.scene_rename = Some((id, scene.name.clone()));
        self.status = format!("escena {id}: edita el nombre y pulsa ENTER");
    }

    pub fn scene_rename_char(&mut self, ch: char) {
        if let Some((_, text)) = &mut self.scene_rename {
            if text.chars().count() < 40 && !ch.is_control() {
                text.push(ch);
            }
        }
    }

    pub fn scene_rename_backspace(&mut self) {
        if let Some((_, text)) = &mut self.scene_rename {
            text.pop();
        }
    }

    pub fn scene_rename_commit(&mut self) {
        let Some((id, text)) = self.scene_rename.take() else {
            return;
        };
        match self.controller.rename_scene(id, &text) {
            Ok(()) => {
                let name = self
                    .controller
                    .profile()
                    .scenes
                    .iter()
                    .find(|scene| scene.id == id)
                    .map(|scene| scene.name.clone())
                    .unwrap_or(text);
                self.status = format!("escena {id}: {name}");
            }
            Err(error) => {
                self.status = format!("escena rechazada: {error}");
            }
        }
    }

    // --- Layer <-> node binding ----------------------------------------

    pub fn link_layer_node(&mut self, widget: u64, node: u64) -> Result<(), UiCoreError> {
        if self.canvas.layout().widget(widget).is_none() {
            return Err(UiCoreError::InvalidState("widget no encontrado".into()));
        }
        if self.graph.node(node).is_none() {
            self.status = "nodo no encontrado".into();
            return Ok(());
        }
        if let Some(target) = self.canvas.layout_mut().widget_mut(widget) {
            target
                .config
                .settings
                .insert("node".into(), node.to_string());
        }
        self.status = format!("capa {widget} -> nodo {node}");
        Ok(())
    }

    pub fn unlink_layer_node(&mut self, widget: u64) -> Result<(), UiCoreError> {
        if self.canvas.layout().widget(widget).is_none() {
            return Err(UiCoreError::InvalidState("widget no encontrado".into()));
        }
        if let Some(target) = self.canvas.layout_mut().widget_mut(widget) {
            target.config.settings.remove("node");
        }
        self.status = format!("capa {widget} sin nodo");
        Ok(())
    }

    fn module_for_output(kind: OutputNodeKind) -> Option<UiModuleKind> {
        match kind {
            OutputNodeKind::Twitch => Some(UiModuleKind::Twitch),
            OutputNodeKind::YouTube => Some(UiModuleKind::YouTube),
            OutputNodeKind::TikTok => Some(UiModuleKind::TikTok),
            OutputNodeKind::Rtmp | OutputNodeKind::Rtmps => Some(UiModuleKind::Rtmp),
            OutputNodeKind::Srt | OutputNodeKind::Whip => Some(UiModuleKind::Srt),
            OutputNodeKind::Mkv | OutputNodeKind::Fmp4 => None,
        }
    }

    fn default_ingest_for(kind: OutputNodeKind) -> String {
        match kind {
            OutputNodeKind::Mkv => "grabacion.mkv".into(),
            OutputNodeKind::Fmp4 => "grabacion.mp4".into(),
            _ => Self::module_for_output(kind)
                .map(|module| OutputDraft::default_for(module).ingest)
                .unwrap_or_default(),
        }
    }

    fn output_state_label(&self, kind: OutputNodeKind) -> String {
        let availability = self.controller.node_availability(NodeKind::Output(kind));
        let node_state = match availability {
            NodeAvailability::Live => "LISTO",
            other => other.label_es(),
        };
        match kind {
            OutputNodeKind::Mkv | OutputNodeKind::Fmp4 => "LOCAL (LISTO)".into(),
            _ => match Self::module_for_output(kind) {
                Some(module) => {
                    let state = self
                        .module_state(module)
                        .map(UiModuleState::label_es)
                        .unwrap_or("NO DISP.");
                    if kind == OutputNodeKind::Whip || kind == OutputNodeKind::Rtmps {
                        format!("{node_state} | {state}")
                    } else {
                        node_state.to_string()
                    }
                }
                None => node_state.into(),
            },
        }
    }

    /// Contextual inspector for the primary selected node, or `None` when no
    /// node is selected.
    fn build_inspector(&self) -> Option<NodeInspector> {
        let node = self.graph.node(self.selected_node?)?;
        let controls = inspector_controls(node.kind);
        let rows = inspector_rows(node.kind);
        let mut params = self
            .node_params
            .get(&node.id)
            .cloned()
            .unwrap_or_else(|| Self::seed_node_params(node));
        if let NodeKind::Output(kind) = node.kind {
            if params.ingest.is_empty() {
                params.ingest = Self::default_ingest_for(kind);
            }
        }
        let state_label = match node.kind {
            NodeKind::Output(kind) => Some(self.output_state_label(kind)),
            _ => None,
        };
        Some(NodeInspector {
            node: node.id,
            kind: node.kind,
            title: node.title.clone(),
            kind_label: node.kind.label_es(),
            availability: self.controller.node_availability(node.kind),
            controls,
            rows,
            params,
            state_label,
        })
    }

    pub fn output_draft(&self, kind: UiModuleKind) -> Option<&OutputDraft> {
        self.output_drafts
            .iter()
            .find(|(module, _)| *module == kind)
            .map(|(_, draft)| draft)
    }

    pub fn module_enabled(&self, kind: UiModuleKind) -> bool {
        self.enabled_modules.contains(&kind)
    }

    /// Only `Live` modules can be enabled as external outputs; `Contract` and
    /// `Unavailable` modules never look connected.
    pub fn toggle_module(&mut self, kind: UiModuleKind) -> bool {
        let state = self
            .modules
            .iter()
            .find(|module| module.kind == kind)
            .map(|module| module.state);
        let state_code = match state {
            Some(UiModuleState::Live) => 2,
            Some(UiModuleState::Contract) => 1,
            Some(UiModuleState::Unavailable) | None => 0,
        };
        let allowed = liucast_blood::module_can_enable(state_code)
            .unwrap_or(state == Some(UiModuleState::Live));
        if !allowed {
            let label = state.map(UiModuleState::label_es).unwrap_or("NO DISP.");
            self.status = format!("{}: {} — no se puede activar", kind.name(), label);
            return false;
        }
        if let Some(index) = self.enabled_modules.iter().position(|item| *item == kind) {
            self.enabled_modules.remove(index);
            self.status = format!("salida {} desactivada", module_label_es(kind));
            false
        } else {
            self.enabled_modules.push(kind);
            self.status = format!("salida {} activada (pulsa EMITIR)", module_label_es(kind));
            true
        }
    }

    /// True when at least one `Live` output is enabled so `[EMITIR]` may act.
    /// Recording locally never blocks emitting: MKV keeps running in parallel.
    pub fn can_emit(&self) -> bool {
        self.enabled_modules.iter().any(|kind| {
            let state = self.module_state(*kind);
            let code = match state {
                Some(UiModuleState::Live) => 2,
                Some(UiModuleState::Contract) => 1,
                Some(UiModuleState::Unavailable) | None => 0,
            };
            liucast_blood::module_can_enable(code).unwrap_or(state == Some(UiModuleState::Live))
        })
    }

    pub fn module_state(&self, kind: UiModuleKind) -> Option<UiModuleState> {
        self.modules
            .iter()
            .find(|module| module.kind == kind)
            .map(|module| module.state)
    }

    pub fn open_config_widget(&mut self, id: u64) -> Result<(), UiCoreError> {
        if self.canvas.layout().widget(id).is_none() {
            return Err(UiCoreError::InvalidState("widget no encontrado".into()));
        }
        self.selected_widget = Some(id);
        self.config = Some(ConfigState {
            target: ConfigTarget::Widget(id),
            text_focus: false,
        });
        Ok(())
    }

    pub fn open_config_module(&mut self, kind: UiModuleKind) {
        self.config = Some(ConfigState {
            target: ConfigTarget::Module(kind),
            text_focus: false,
        });
        if let Some(module) = self.modules.iter().find(|module| module.kind == kind) {
            self.status = format!(
                "{}: {} — {}",
                module_label_es(kind),
                module.state.label_es(),
                module.detail
            );
        }
    }

    pub fn close_config(&mut self) {
        self.config = None;
    }

    pub fn config_apply(&mut self, action: ConfigAction) -> Result<(), UiCoreError> {
        let Some(config) = self.config else {
            return Ok(());
        };
        match (config.target, action) {
            (_, ConfigAction::Close) => {
                self.config = None;
            }
            (ConfigTarget::Widget(_), ConfigAction::FocusText) => {
                self.config = Some(ConfigState {
                    target: config.target,
                    text_focus: true,
                });
            }
            (ConfigTarget::Widget(id), ConfigAction::Char(ch)) => {
                if let Some(widget) = self.canvas.layout_mut().widget_mut(id) {
                    if widget.config.title.len() < 40 {
                        widget.config.title.push(ch);
                    }
                }
            }
            (ConfigTarget::Widget(id), ConfigAction::Backspace) => {
                if let Some(widget) = self.canvas.layout_mut().widget_mut(id) {
                    widget.config.title.pop();
                }
            }
            (ConfigTarget::Widget(id), ConfigAction::WidgetSizeDelta(delta)) => {
                let canvas = self.active_canvas_spec()?;
                let Some(placement) = self
                    .canvas
                    .layout()
                    .widget(id)
                    .and_then(|widget| widget.placement(self.active_canvas))
                    .cloned()
                else {
                    return Err(UiCoreError::InvalidState("widget no encontrado".into()));
                };
                let rect = self.canvas.rect_px(canvas, &placement);
                let factor = if delta >= 0 { 1.10 } else { 0.90 };
                let width = (rect.width * factor).clamp(32.0, f64::from(canvas.width));
                let height = (rect.height * factor).clamp(32.0, f64::from(canvas.height));
                self.canvas
                    .resize_widget(id, self.active_canvas, width, height)?;
                self.controller.resize_source(id, width, height)?;
            }
            (ConfigTarget::Widget(id), ConfigAction::WidgetOpacityDelta(delta)) => {
                if let Some(widget) = self.canvas.layout_mut().widget_mut(id) {
                    let current: i32 = widget
                        .config
                        .settings
                        .get("opacity")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(80);
                    let next = (current + delta).clamp(10, 100);
                    widget
                        .config
                        .settings
                        .insert("opacity".into(), next.to_string());
                }
            }
            (ConfigTarget::Widget(id), ConfigAction::WidgetSafeSnapToggle) => {
                if let Some(placement) = self
                    .canvas
                    .layout_mut()
                    .widget_mut(id)
                    .and_then(|widget| widget.placement_mut(self.active_canvas))
                {
                    placement.snap.snap_to_safe_areas = !placement.snap.snap_to_safe_areas;
                }
            }
            (ConfigTarget::Module(kind), ConfigAction::OutputFormatToggle) => {
                if let Some((_, draft)) = self
                    .output_drafts
                    .iter_mut()
                    .find(|(module, _)| *module == kind)
                {
                    draft.format = draft.format.toggled();
                }
            }
            (ConfigTarget::Module(kind), ConfigAction::OutputBitrateDelta(delta)) => {
                if let Some((_, draft)) = self
                    .output_drafts
                    .iter_mut()
                    .find(|(module, _)| *module == kind)
                {
                    let next = (draft.bitrate_kbps as i32 + delta).clamp(500, 20_000) as u32;
                    draft.bitrate_kbps = next;
                }
            }
            (ConfigTarget::Module(kind), ConfigAction::Char(ch)) => {
                if let Some((_, draft)) = self
                    .output_drafts
                    .iter_mut()
                    .find(|(module, _)| *module == kind)
                {
                    if draft.ingest.len() < 90 {
                        draft.ingest.push(ch);
                    }
                }
            }
            (ConfigTarget::Module(kind), ConfigAction::Backspace) => {
                if let Some((_, draft)) = self
                    .output_drafts
                    .iter_mut()
                    .find(|(module, _)| *module == kind)
                {
                    draft.ingest.pop();
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub fn toggle_widget_visible(&mut self, id: u64) -> Result<bool, UiCoreError> {
        let visible = self
            .canvas
            .layout()
            .widget(id)
            .and_then(|widget| widget.placement(self.active_canvas))
            .map(|placement| placement.visible)
            .ok_or_else(|| UiCoreError::InvalidState("widget no encontrado".into()))?;
        self.canvas
            .set_placement_visible(id, self.active_canvas, !visible)?;
        Ok(!visible)
    }

    pub fn toggle_widget_lock(&mut self, id: u64) -> Result<bool, UiCoreError> {
        let locked = self
            .canvas
            .layout()
            .widget(id)
            .and_then(|widget| widget.placement(self.active_canvas))
            .map(|placement| placement.locked)
            .ok_or_else(|| UiCoreError::InvalidState("widget no encontrado".into()))?;
        self.canvas
            .set_placement_locked(id, self.active_canvas, !locked)?;
        Ok(!locked)
    }

    pub fn move_widget_z(&mut self, id: u64, direction: i32) -> Result<i32, UiCoreError> {
        Ok(self.canvas.reorder_z(id, self.active_canvas, direction)?)
    }

    pub fn set_mute(&mut self, channel: AudioChannel, muted: bool) {
        match channel {
            AudioChannel::Mic => self.mic_muted = muted,
            AudioChannel::System => self.system_muted = muted,
            AudioChannel::Master => self.master_muted = muted,
        }
        self.status = format!(
            "{} {}",
            channel.label_es(),
            if muted { "silenciado" } else { "activo" }
        );
    }

    pub fn toggle_mute(&mut self, channel: AudioChannel) {
        let muted = match channel {
            AudioChannel::Mic => self.mic_muted,
            AudioChannel::System => self.system_muted,
            AudioChannel::Master => self.master_muted,
        };
        self.set_mute(channel, !muted);
    }

    pub fn set_solo(&mut self, channel: AudioChannel, solo: bool) {
        match channel {
            AudioChannel::Mic => self.mic_solo = solo,
            AudioChannel::System => self.system_solo = solo,
            AudioChannel::Master => self.master_solo = solo,
        }
        self.status = format!(
            "{} solo {}",
            channel.label_es(),
            if solo { "ON" } else { "OFF" }
        );
    }

    pub fn toggle_solo(&mut self, channel: AudioChannel) {
        let solo = match channel {
            AudioChannel::Mic => self.mic_solo,
            AudioChannel::System => self.system_solo,
            AudioChannel::Master => self.master_solo,
        };
        self.set_solo(channel, !solo);
    }

    /// Adjusts the channel fader in dB, clamped to `-60..=12`.
    pub fn adjust_gain(&mut self, channel: AudioChannel, delta: i8) {
        let target = match channel {
            AudioChannel::Mic => &mut self.mic_gain_db,
            AudioChannel::System => &mut self.system_gain_db,
            AudioChannel::Master => &mut self.master_gain_db,
        };
        *target = (i16::from(*target) + i16::from(delta)).clamp(-60, 12) as i8;
        let value = *target;
        self.status = format!("{} ganancia {} dB", channel.label_es(), value);
    }

    /// Feeds a measured peak level (0..=1) for a channel. `Master` is derived
    /// from the audible channels, so setting it is a no-op. Returns `true`
    /// when the stored level changed noticeably.
    pub fn set_audio_level(&mut self, channel: AudioChannel, level: f32) -> bool {
        let level = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let slot = match channel {
            AudioChannel::Mic => &mut self.mic_level,
            AudioChannel::System => &mut self.system_level,
            AudioChannel::Master => return false,
        };
        let changed = (*slot - level).abs() > 1e-4;
        *slot = level;
        changed
    }

    /// Stores the 1 Hz process/hardware telemetry shown in the bottom bar.
    /// Returns `true` when any sample changed.
    pub fn set_system_telemetry(
        &mut self,
        rss_kb: Option<u64>,
        vram_used_bytes: Option<u64>,
        vram_total_bytes: Option<u64>,
    ) -> bool {
        let changed = self.rss_kb != rss_kb
            || self.vram_used_bytes != vram_used_bytes
            || self.vram_total_bytes != vram_total_bytes;
        self.rss_kb = rss_kb;
        self.vram_used_bytes = vram_used_bytes;
        self.vram_total_bytes = vram_total_bytes;
        changed
    }

    /// Asks the host to start external outputs; the host reports back whether
    /// keys existed and the network connection succeeded.
    pub fn request_emit(&mut self) -> Result<UiCoreCommand, UiCoreError> {
        if !self.can_emit() {
            return Err(UiCoreError::InvalidState(
                "sin salidas listas activadas".into(),
            ));
        }
        self.status = "emitiendo: conectando salidas".into();
        Ok(UiCoreCommand::BeginStreaming)
    }

    pub fn request_stop_emit(&mut self) -> Result<UiCoreCommand, UiCoreError> {
        if !self.controller.is_streaming() {
            return Err(UiCoreError::InvalidState("no hay emision activa".into()));
        }
        self.status = "emision detenida".into();
        Ok(UiCoreCommand::StopStreaming)
    }

    /// Saves the widget layout, studio geometry and editable PREVIEW draft.
    /// Older widget readers ignore the two studio fields.
    pub fn save_layout(&self) -> Result<String, UiCoreError> {
        let json = self.canvas.save_json()?;
        let body = json
            .trim_end()
            .strip_suffix('}')
            .ok_or_else(|| UiCoreError::InvalidState("diseno JSON invalido".into()))?;
        let w = &self.workspace;
        Ok(format!(
            "{body},\"liucast_studio_workspace\":[{},{},{},{},{},{}],\"liucast_preview_graph\":{}}}",
            w.left_panel_width,
            w.right_panel_width,
            w.monitor_height,
            w.graph_zoom_percent,
            w.graph_pan_x,
            w.graph_pan_y,
            self.graph.to_json()?,
        ))
    }

    fn load_studio_geometry(&mut self, root: &JsonValue) -> Result<(), UiCoreError> {
        let Some(geometry) = root.get("liucast_studio_workspace") else {
            return Ok(());
        };
        let invalid = || UiCoreError::InvalidState("geometria de studio invalida".into());
        let JsonValue::Array(array) = geometry else {
            return Err(invalid());
        };
        let [left, right, monitors, zoom, x, y] = array.as_slice() else {
            return Err(invalid());
        };
        let integer = |value: &JsonValue| {
            value
                .as_f64()
                .filter(|&n| {
                    n.fract() == 0.0 && n >= f64::from(i32::MIN) && n <= f64::from(i32::MAX)
                })
                .map(|n| n as i32)
                .ok_or_else(invalid)
        };
        let [left, right, monitors, zoom, x, y] = [
            integer(left)?,
            integer(right)?,
            integer(monitors)?,
            integer(zoom)?,
            integer(x)?,
            integer(y)?,
        ];
        self.workspace.left_panel_width = left.clamp(120, 320) as u16;
        self.workspace.right_panel_width = right.clamp(140, 360) as u16;
        self.workspace.monitor_height = monitors.clamp(100, 280) as u16;
        self.workspace.graph_zoom_percent = zoom.clamp(25, 200) as u16;
        self.workspace.graph_pan_x = x.clamp(-16_384, 16_384);
        self.workspace.graph_pan_y = y.clamp(-16_384, 16_384);
        Ok(())
    }

    /// Replaces the in-memory widget layout with a saved JSON layout and
    /// re-registers one controller source per widget so drag/resize keep
    /// working on reloaded designs.
    pub fn load_layout(&mut self, text: &str) -> Result<(), UiCoreError> {
        let root = parse_json(text).map_err(|error| WidgetError::Json(error.to_string()))?;
        let canvas = WidgetCanvas::new(WidgetLayout::from_json(&root)?, self.canvases.clone())?;
        let draft = root
            .get("liucast_preview_graph")
            .map(|value| {
                let json = to_json(value).map_err(|error| WidgetError::Json(error.to_string()))?;
                Ok::<_, UiCoreError>(Graph::from_draft_json(&json)?)
            })
            .transpose()?;
        let active = self.active_canvas_spec()?.clone();
        self.load_studio_geometry(&root)?;
        self.next_widget_id = canvas
            .layout()
            .widgets
            .iter()
            .map(|widget| widget.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        self.selected_widget = None;
        for widget in &canvas.layout().widgets {
            if self
                .controller
                .profile()
                .active_scene()
                .and_then(|scene| scene.source(widget.id))
                .is_some()
            {
                continue;
            }
            let source_kind = match widget.kind {
                WidgetKind::Camera => SourceKind::Camera,
                WidgetKind::Text => SourceKind::Text,
                WidgetKind::Image => SourceKind::Image,
                _ => SourceKind::Browser,
            };
            let mut source = Source::new(widget.id, widget_kind_name(widget.kind), source_kind);
            if let Some(placement) = widget.placement(active.id) {
                source.rect = Rect::new(
                    placement.rect.x * f64::from(active.width),
                    placement.rect.y * f64::from(active.height),
                    placement.rect.width * f64::from(active.width),
                    placement.rect.height * f64::from(active.height),
                );
            }
            self.controller.add_source(source)?;
        }
        self.canvas = canvas;
        if let Some(graph) = draft {
            let node_params = graph
                .nodes
                .iter()
                .filter(|node| !node.params.is_empty())
                .map(|node| (node.id, Self::seed_node_params(node)))
                .collect();
            self.clear_node_selection();
            self.restore_graph_history(GraphHistoryEntry { graph, node_params });
            self.undo_graph.clear();
            self.redo_graph.clear();
            self.preview = PreviewState::default();
        }
        self.status = format!(
            "diseno cargado: {} widgets",
            self.canvas.layout().widgets.len()
        );
        Ok(())
    }

    /// Updates the free-form status line shown by native shells.
    pub fn set_status(&mut self, status: impl Into<String>) {
        self.status = status.into();
    }

    /// Clears the recording flag after the host reports that local recording
    /// ended on its own, was cancelled, or could not start.
    pub fn report_recording_end(&mut self, status: impl Into<String>) {
        self.recording = false;
        self.recording_metrics = RecordingMetrics::default();
        self.status = status.into();
    }

    /// Stores the final byte count reported by the recorder.
    pub fn report_bytes_written(&mut self, bytes: u64) {
        self.bytes_written = bytes;
    }

    /// Stores the 1 Hz live metrics published by the local recording pipeline.
    /// Returns `true` when any field changed noticeably so the caller can
    /// trigger a repaint. Counters are monotonic within a session; a new
    /// `StartRecording` resets them.
    pub fn set_recording_metrics(&mut self, metrics: RecordingMetrics) -> bool {
        let fps = if metrics.fps.is_finite() {
            metrics.fps.max(0.0)
        } else {
            0.0
        };
        let sanitized = RecordingMetrics { fps, ..metrics };
        let current = self.recording_metrics;
        let changed = (current.fps - sanitized.fps).abs() > 0.05
            || current.bytes_written != sanitized.bytes_written
            || current.packets_dropped != sanitized.packets_dropped
            || current.bitrate_bps != sanitized.bitrate_bps
            || current.encoder != sanitized.encoder;
        self.recording_metrics = sanitized;
        changed
    }

    /// Clears live recording metrics once the pipeline stops so the telemetry
    /// bar falls back to `--` instead of showing a stale sample.
    pub fn clear_recording_metrics(&mut self) {
        self.recording_metrics = RecordingMetrics::default();
    }

    /// Reports the result of an `[EMITIR]` request from the host.
    pub fn report_stream_result(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => {
                let active: Vec<&str> = self
                    .enabled_modules
                    .iter()
                    .map(|kind| module_label_es(*kind))
                    .collect();
                self.status = format!(
                    "emitiendo: {} | grabacion local sigue disponible",
                    active.join(" + ")
                );
            }
            Err(message) => self.status = format!("no se pudo emitir: {message}"),
        }
    }

    pub fn report_stream_stopped(&mut self) {
        self.status = "emision detenida".into();
    }

    /// Marks an existing widget as the selected one (used by the resize grip,
    /// which does not start a drag).
    pub fn select_widget(&mut self, widget: u64) -> Result<(), UiCoreError> {
        if self.canvas.layout().widget(widget).is_none() {
            return Err(UiCoreError::InvalidState("widget no encontrado".into()));
        }
        self.selected_widget = Some(widget);
        Ok(())
    }

    pub fn select_canvas(&mut self, id: CanvasId) -> Result<(), UiCoreError> {
        if !self.canvases.iter().any(|canvas| canvas.id == id) {
            return Err(UiCoreError::InvalidState("lienzo no encontrado".into()));
        }
        self.active_canvas = id;
        Ok(())
    }

    pub fn add_widget(&mut self, kind: WidgetKind) -> Result<u64, UiCoreError> {
        let id = self.next_widget_id;
        self.next_widget_id = self
            .next_widget_id
            .checked_add(1)
            .ok_or_else(|| UiCoreError::InvalidState("espacio de IDs de widget agotado".into()))?;
        let topic = match kind {
            WidgetKind::Chat => EventTopic::Chat,
            WidgetKind::Alert => EventTopic::Alerts,
            WidgetKind::Donation => EventTopic::Donations,
            WidgetKind::Metrics => EventTopic::Metrics,
            _ => EventTopic::Custom("source".into()),
        };
        let rect = NormalizedRect::new(0.10, 0.10, 0.40, 0.30)?;
        let placements = self
            .canvases
            .iter()
            .map(|canvas| WidgetPlacement::new(canvas.id, rect))
            .collect();
        let widget = Widget::new(id, kind, EventSource::new(0, topic), placements);
        let source_kind = match kind {
            WidgetKind::Camera => SourceKind::Camera,
            WidgetKind::Text => SourceKind::Text,
            WidgetKind::Image => SourceKind::Image,
            _ => SourceKind::Browser,
        };
        let mut source = Source::new(id, widget_kind_name(kind), source_kind);
        let active = self
            .canvases
            .iter()
            .find(|canvas| canvas.id == self.active_canvas)
            .ok_or_else(|| UiCoreError::InvalidState("lienzo activo no encontrado".into()))?;
        source.rect = Rect::new(
            rect.x * f64::from(active.width),
            rect.y * f64::from(active.height),
            rect.width * f64::from(active.width),
            rect.height * f64::from(active.height),
        );
        self.controller.add_source(source)?;
        self.canvas.add_widget(widget)?;
        self.selected_widget = Some(id);
        self.status = format!("aniadido widget {} {id}", widget_kind_name(kind));
        Ok(id)
    }

    pub fn begin_drag(&mut self, widget: u64, x: f64, y: f64) -> Result<(), UiCoreError> {
        self.canvas.begin_drag(widget, self.active_canvas, x, y)?;
        self.selected_widget = Some(widget);
        Ok(())
    }

    pub fn drag_to(&mut self, x: f64, y: f64) -> Result<SnapResult, UiCoreError> {
        Ok(self.canvas.drag_to(x, y)?)
    }

    pub fn end_drag(&mut self) -> Result<Option<u64>, UiCoreError> {
        let Some(id) = self.canvas.end_drag() else {
            return Ok(None);
        };
        let canvas = self.active_canvas_spec()?;
        let placement = self
            .canvas
            .layout()
            .widget(id)
            .and_then(|widget| widget.placement(self.active_canvas))
            .ok_or_else(|| {
                UiCoreError::InvalidState("ubicacion arrastrada no encontrada".into())
            })?;
        let rect = self.canvas.rect_px(canvas, placement);
        self.controller.move_source(id, rect.x, rect.y)?;
        Ok(Some(id))
    }

    pub fn resize_widget(
        &mut self,
        widget: u64,
        width: f64,
        height: f64,
    ) -> Result<(), UiCoreError> {
        self.canvas
            .resize_widget(widget, self.active_canvas, width, height)?;
        self.controller.resize_source(widget, width, height)?;
        Ok(())
    }

    pub fn set_mock(&mut self, enabled: bool) {
        self.mock_enabled = enabled;
        if enabled {
            self.mock.publish_all(&mut self.bus);
            self.status = "mock sin conexion activado; sin sesion de red".into();
        } else {
            self.status = "mock sin conexion desactivado".into();
        }
    }

    pub fn publish_widget_event(&mut self, event: WidgetEvent) -> bool {
        if event.origin == EventOrigin::Mock && !self.mock_enabled {
            return false;
        }
        self.bus.publish(event) > 0
    }

    /// Publishes a live platform event (Twitch IRC, YouTube live chat, local
    /// TikTok bridge) and records a short summary for the UI preview.
    pub fn ingest_live_event(&mut self, event: WidgetEvent) -> bool {
        let summary = summary_from_event(&event);
        let accepted = if event.origin == EventOrigin::Mock && !self.mock_enabled {
            false
        } else {
            self.bus.publish(event) > 0
        };
        if accepted {
            if let Some(summary) = summary {
                if self.recent_events.len() >= MAX_RECENT_EVENTS {
                    self.recent_events.remove(0);
                }
                self.recent_events.push(summary);
            }
        }
        accepted
    }

    pub fn recent_events(&self) -> &[RecentEvent] {
        &self.recent_events
    }

    pub fn poll_widget_event(&mut self) -> Option<WidgetEvent> {
        while let Some(event) = self.bus.poll(self.subscriber) {
            if event.origin == EventOrigin::Live || self.mock_enabled {
                return Some(event);
            }
        }
        None
    }

    /// Publishes the next offline mock event into the bus and drains the
    /// subscriber queue. Returns `false` when mock mode is disabled or the
    /// connector has no events. Used by the headless stability loop so the
    /// event path is exercised without any network session.
    pub fn publish_next_mock_event(&mut self) -> bool {
        if !self.mock_enabled {
            return false;
        }
        let event = self.mock.next_event().or_else(|| {
            self.mock.reset();
            self.mock.next_event()
        });
        let published = match event {
            Some(event) => self.ingest_live_event(event),
            None => false,
        };
        let _ = self.poll_widget_event();
        published
    }

    pub fn set_module_state(
        &mut self,
        kind: UiModuleKind,
        state: UiModuleState,
        detail: impl Into<String>,
    ) {
        if let Some(module) = self.modules.iter_mut().find(|module| module.kind == kind) {
            module.state = state;
            module.detail = detail.into();
        }
    }

    pub fn apply(&mut self, event: UiCoreEvent) -> Result<Option<UiCoreCommand>, UiCoreError> {
        if !matches!(
            event,
            UiCoreEvent::UpdateNodeDrag { .. } | UiCoreEvent::EndNodeDrag { .. }
        ) {
            self.node_drag = None;
        }
        match event {
            UiCoreEvent::StudioControl(control) => match control {
                StudioControl::Monitor(mode) => self.workspace.monitor = mode,
                StudioControl::PinInput { node, port } => {
                    let Some(&edge) = self
                        .graph
                        .edges
                        .iter()
                        .find(|edge| edge.to_node == node && edge.to_port == port)
                    else {
                        self.status = "SIN CABLE EN ESA ENTRADA".into();
                        return Err(UiCoreError::InvalidState(self.status.clone()));
                    };
                    self.workspace.monitor = StudioMonitor::Cable(edge);
                }
                StudioControl::ToggleGuides => self.workspace.guides = !self.workspace.guides,
                StudioControl::ToggleDensity => self.workspace.compact = !self.workspace.compact,
                StudioControl::CycleScale => {
                    self.workspace.scale_percent = match self.workspace.scale_percent {
                        100 => 125,
                        125 => 150,
                        _ => 100,
                    };
                }
            },
            UiCoreEvent::StudioCut => self.studio_cut()?,
            UiCoreEvent::StudioFade => {
                self.status =
                    "FADE NO DISPONIBLE: falta compositor de transicion real; usa CUT".into();
                return Err(UiCoreError::InvalidState(self.status.clone()));
            }
            UiCoreEvent::UndoGraph => self.undo_graph(),
            UiCoreEvent::RedoGraph => self.redo_graph(),
            UiCoreEvent::SetGraphViewport {
                zoom_percent,
                pan_x,
                pan_y,
            } => {
                self.workspace.graph_zoom_percent = zoom_percent.clamp(25, 200);
                self.workspace.graph_pan_x = pan_x.clamp(-16_384, 16_384);
                self.workspace.graph_pan_y = pan_y.clamp(-16_384, 16_384);
            }
            UiCoreEvent::SetStudioPanels {
                left,
                right,
                monitors,
            } => {
                self.workspace.left_panel_width = left.clamp(120, 320);
                self.workspace.right_panel_width = right.clamp(140, 360);
                self.workspace.monitor_height = monitors.clamp(100, 280);
            }
            UiCoreEvent::SetStudioSidebar { scenes, sources } => {
                self.workspace.sidebar_offsets = [scenes, sources];
            }
            UiCoreEvent::ShowStudioSetup(open) => self.workspace.setup_open = open,
            UiCoreEvent::SelectScene(id) => self.controller.select_scene(id)?,
            UiCoreEvent::SelectCanvas(id) => self.select_canvas(id)?,
            UiCoreEvent::AddWidget(kind) => {
                self.add_widget(kind)?;
            }
            UiCoreEvent::BeginDrag { widget, x, y } => self.begin_drag(widget, x, y)?,
            UiCoreEvent::DragTo { x, y } => {
                self.drag_to(x, y)?;
            }
            UiCoreEvent::EndDrag => {
                self.end_drag()?;
            }
            UiCoreEvent::ResizeWidget {
                widget,
                width,
                height,
            } => self.resize_widget(widget, width, height)?,
            UiCoreEvent::SetDither(enabled) => self.chrome.dither_enabled = enabled,
            UiCoreEvent::SetNoise(enabled) => self.chrome.noise_enabled = enabled,
            UiCoreEvent::SetMock(enabled) => self.set_mock(enabled),
            UiCoreEvent::SelectModule(kind) => {
                if let Some(module) = self.modules.iter().find(|module| module.kind == kind) {
                    self.status = format!(
                        "{}: {} — {}",
                        module_label_es(kind),
                        module.state.label_es(),
                        module.detail
                    );
                }
            }
            UiCoreEvent::ToggleModule(kind) => {
                self.toggle_module(kind);
            }
            UiCoreEvent::SelectLeftTab(tab) => self.left_tab = tab,
            UiCoreEvent::OpenConfigWidget(id) => self.open_config_widget(id)?,
            UiCoreEvent::OpenConfigModule(kind) => self.open_config_module(kind),
            UiCoreEvent::Config(action) => self.config_apply(action)?,
            UiCoreEvent::CloseConfig => self.close_config(),
            UiCoreEvent::LayerUp(id) => {
                self.move_widget_z(id, 1)?;
            }
            UiCoreEvent::LayerDown(id) => {
                self.move_widget_z(id, -1)?;
            }
            UiCoreEvent::LayerToggleVisible(id) => {
                self.toggle_widget_visible(id)?;
            }
            UiCoreEvent::LayerToggleLock(id) => {
                self.toggle_widget_lock(id)?;
            }
            UiCoreEvent::ToggleMute(channel) => self.toggle_mute(channel),
            UiCoreEvent::ToggleSolo(channel) => self.toggle_solo(channel),
            UiCoreEvent::ChannelGainDelta { channel, delta } => self.adjust_gain(channel, delta),
            UiCoreEvent::SetAudioLevel { channel, level } => {
                self.set_audio_level(channel, level);
            }
            UiCoreEvent::Emit => {
                return Ok(Some(self.request_emit()?));
            }
            UiCoreEvent::StopEmit => {
                return Ok(Some(self.request_stop_emit()?));
            }
            UiCoreEvent::StartRecording => {
                if self.recording {
                    return Err(UiCoreError::InvalidState(
                        "la grabacion ya esta activa".into(),
                    ));
                }
                self.recording = true;
                self.bytes_written = 0;
                self.recording_metrics = RecordingMetrics::default();
                self.status = "grabacion local MKV solicitada".into();
                return Ok(Some(UiCoreCommand::BeginRecording));
            }
            UiCoreEvent::StopRecording => {
                if !self.recording {
                    return Err(UiCoreError::InvalidState(
                        "la grabacion no esta activa".into(),
                    ));
                }
                self.recording = false;
                self.status = "finalizando grabacion local MKV".into();
                return Ok(Some(UiCoreCommand::FinishRecording));
            }
            UiCoreEvent::SetViewMode(mode) => self.set_view_mode(mode),
            UiCoreEvent::ApplyGraphPreset => self.apply_graph_preset(),
            UiCoreEvent::ApplyGraphPresetByName(name) => self.apply_graph_preset_by_name(&name),
            UiCoreEvent::SelectNode(id) => {
                self.select_node(id)?;
                self.workspace.setup_open = false;
            }
            UiCoreEvent::MoveNode { node, x, y } => self.move_node(node, x, y)?,
            UiCoreEvent::ToggleSubgraph(id) => self.toggle_subgraph(id)?,
            UiCoreEvent::GroupSelectedNodes => self.group_selected_nodes()?,
            UiCoreEvent::BeginLink { node, port, out } => self.begin_link(node, port, out),
            UiCoreEvent::CompleteLink { node, port, out } => self.complete_link(node, port, out),
            UiCoreEvent::CancelLink => self.cancel_link(),
            UiCoreEvent::ToggleNodeBypass(node) => self.toggle_node_bypass(node)?,
            UiCoreEvent::ToggleNodeMute(node) => self.toggle_node_mute(node)?,
            UiCoreEvent::ToggleNodeSolo(node) => self.toggle_node_solo(node)?,
            UiCoreEvent::ToggleNodeSelection(id) => self.toggle_node_selection(id)?,
            UiCoreEvent::ClearNodeSelection => self.clear_node_selection(),
            UiCoreEvent::BeginMarquee { x, y } => self.begin_marquee(x, y),
            UiCoreEvent::UpdateMarquee { x, y } => self.update_marquee(x, y),
            UiCoreEvent::EndMarquee => self.end_marquee(),
            UiCoreEvent::MoveNodes(positions) => self.move_nodes(positions)?,
            UiCoreEvent::BeginNodeDrag(node) => self.begin_node_drag(node)?,
            UiCoreEvent::UpdateNodeDrag { dx, dy } => self.update_node_drag(dx, dy),
            UiCoreEvent::EndNodeDrag { commit } => self.end_node_drag(commit),
            UiCoreEvent::DeleteSelectedNodes => self.delete_selected_nodes()?,
            UiCoreEvent::DisconnectNode(id) => self.disconnect_node(id)?,
            UiCoreEvent::DisconnectPort { node, port, out } => {
                self.disconnect_port(node, port, out)
            }
            UiCoreEvent::ToggleSnapGrid => self.toggle_snap_grid(),
            UiCoreEvent::TogglePalette => self.toggle_palette(),
            UiCoreEvent::SetPaletteCategory(category) => self.set_palette_category(category),
            UiCoreEvent::PaletteChar(ch) => self.palette_char(ch),
            UiCoreEvent::PaletteBackspace => self.palette_backspace(),
            UiCoreEvent::PalettePrev => self.palette_scroll(-1),
            UiCoreEvent::PaletteNext => self.palette_scroll(1),
            UiCoreEvent::PaletteAddSelected => {
                self.palette_add_selected()?;
            }
            UiCoreEvent::PaletteAdd(kind) => {
                self.palette_add(kind)?;
            }
            UiCoreEvent::NodeCropDelta { node, delta } => self.node_crop_delta(node, delta)?,
            UiCoreEvent::NodeScaleDelta { node, delta } => self.node_scale_delta(node, delta)?,
            UiCoreEvent::NodeGainDelta { node, delta } => self.node_gain_delta(node, delta)?,
            UiCoreEvent::ToggleNodeParamMute(node) => self.toggle_node_param_mute(node)?,
            UiCoreEvent::ToggleNodeMock(node) => self.toggle_node_mock(node)?,
            UiCoreEvent::ToggleNodeTextFocus(node) => self.toggle_inspector_text_focus(node)?,
            UiCoreEvent::NodeTextChar { node, ch } => self.node_text_char(node, ch)?,
            UiCoreEvent::NodeTextBackspace(node) => self.node_text_backspace(node)?,
            UiCoreEvent::ToggleNodeIngestFocus(node) => self.toggle_inspector_text_focus(node)?,
            UiCoreEvent::NodeIngestChar { node, ch } => self.node_ingest_char(node, ch)?,
            UiCoreEvent::NodeIngestBackspace(node) => self.node_ingest_backspace(node)?,
            UiCoreEvent::InspectorChar(ch) => self.inspector_char(ch)?,
            UiCoreEvent::InspectorBackspace => self.inspector_backspace()?,
            UiCoreEvent::BlurInspector => self.blur_inspector(),
            UiCoreEvent::CreateScene => {
                self.create_scene()?;
            }
            UiCoreEvent::DuplicateScene(id) => {
                self.duplicate_scene(id)?;
            }
            UiCoreEvent::BeginRenameScene(id) => self.begin_rename_scene(id),
            UiCoreEvent::SceneRenameChar(ch) => self.scene_rename_char(ch),
            UiCoreEvent::SceneRenameBackspace => self.scene_rename_backspace(),
            UiCoreEvent::SceneRenameCommit => self.scene_rename_commit(),
            UiCoreEvent::NodeParamStep {
                node,
                control,
                delta,
            } => self.node_param_step(node, control, delta)?,
            UiCoreEvent::NodeParamToggle { node, control } => {
                self.node_param_toggle(node, control)?
            }
            UiCoreEvent::NodeParamCycle { node, control } => {
                self.node_param_cycle(node, control)?
            }
            UiCoreEvent::NodeParamTextFocus { node, control } => {
                self.node_param_text_focus(node, control)?
            }
            UiCoreEvent::NodeParamTrigger { node, control } => {
                self.node_param_trigger(node, control)?
            }
            UiCoreEvent::LinkLayerNode { widget, node } => self.link_layer_node(widget, node)?,
            UiCoreEvent::UnlinkLayerNode(widget) => self.unlink_layer_node(widget)?,
        }
        Ok(None)
    }

    fn active_canvas_spec(&self) -> Result<&CanvasSpec, UiCoreError> {
        self.canvases
            .iter()
            .find(|canvas| canvas.id == self.active_canvas)
            .ok_or_else(|| UiCoreError::InvalidState("lienzo activo no encontrado".into()))
    }
}

impl Default for UiCore {
    fn default() -> Self {
        Self::new(StudioProfile::new("local-ui")).expect("built-in canvases are valid")
    }
}

pub fn default_canvases() -> Vec<CanvasSpec> {
    vec![
        CanvasSpec::landscape_1080p(CANVAS_LANDSCAPE),
        CanvasSpec::portrait_1080x1920(CANVAS_PORTRAIT),
    ]
}

fn widget_kind_name(kind: WidgetKind) -> &'static str {
    match kind {
        WidgetKind::Chat => "chat",
        WidgetKind::Alert => "alert",
        WidgetKind::Donation => "donation",
        WidgetKind::Metrics => "metrics",
        WidgetKind::Text => "text",
        WidgetKind::Image => "image",
        WidgetKind::Camera => "camera",
    }
}

fn module_label_es(kind: UiModuleKind) -> &'static str {
    match kind {
        UiModuleKind::Twitch => "TWITCH",
        UiModuleKind::YouTube => "YOUTUBE",
        UiModuleKind::TikTok => "TIKTOK",
        UiModuleKind::Rtmp => "RTMP",
        UiModuleKind::Srt => "SRT",
    }
}

fn summary_from_event(event: &WidgetEvent) -> Option<RecentEvent> {
    match &event.payload {
        WidgetPayload::Chat(chat) => Some(RecentEvent {
            topic: RecentTopic::Chat,
            text: format!("{}: {}", chat.author, chat.text),
            author: Some(chat.author.clone()),
        }),
        WidgetPayload::Alert(alert) => Some(RecentEvent {
            topic: RecentTopic::Alert,
            text: format!("{} {}", alert.username, alert.message),
            author: Some(alert.username.clone()),
        }),
        WidgetPayload::Donation(donation) => Some(RecentEvent {
            topic: RecentTopic::Donation,
            text: format!(
                "{} {} {} {}",
                donation.username, donation.amount_cents, donation.currency, donation.message
            ),
            author: Some(donation.username.clone()),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_inspector_keeps_hardware_unprobed() {
        let mut core = UiCore::offline();
        assert!(core.controller().encoder_backends().is_empty());
        assert_eq!(core.controller().capture_backends().len(), 1);
        for (kind, availability) in [
            (CaptureNodeKind::WaylandPortal, NodeAvailability::Contract),
            (CaptureNodeKind::SyntheticVideo, NodeAvailability::Live),
        ] {
            core.apply(UiCoreEvent::PaletteAdd(NodeKind::Capture(kind)))
                .unwrap();
            assert_eq!(
                core.snapshot().node_inspector.unwrap().availability,
                availability
            );
        }
    }

    #[test]
    fn drag_motion_only_changes_display_and_one_undo_restores_the_selection() {
        let mut core = UiCore::default();
        let initial = core.preview_graph().clone();
        let layout = core.save_layout().unwrap();
        let program = core.controller().graph().clone();
        for id in [1, 3] {
            core.apply(UiCoreEvent::ToggleNodeSelection(id)).unwrap();
        }
        core.apply(UiCoreEvent::BeginNodeDrag(1)).unwrap();
        for (dx, dy) in [(12, 8), (24, 16), (36, 24)] {
            core.apply(UiCoreEvent::UpdateNodeDrag { dx, dy }).unwrap();
            let snapshot = core.snapshot();
            for id in [1, 3] {
                let start = initial.node(id).unwrap();
                let display = snapshot.graph.node(id).unwrap();
                assert_eq!((display.x, display.y), (start.x + dx, start.y + dy));
            }
            assert_eq!(core.preview_graph(), &initial);
            assert_eq!(core.save_layout().unwrap(), layout);
            assert!(!snapshot.workspace.can_undo);
            assert!(!snapshot.workspace.preview_dirty);
        }
        let display = core.snapshot().graph;
        core.apply(UiCoreEvent::EndNodeDrag { commit: true })
            .unwrap();
        assert_eq!(core.preview_graph(), &display);
        assert!(core.snapshot().workspace.preview_dirty);
        core.apply(UiCoreEvent::UndoGraph).unwrap();
        assert_eq!(core.preview_graph(), &initial);
        assert!(!core.snapshot().workspace.can_undo);
        core.apply(UiCoreEvent::RedoGraph).unwrap();
        assert_eq!(core.preview_graph(), &display);
        assert_eq!(core.controller().graph(), &program);
        assert_eq!(core.snapshot().workspace.program_graph, program);
    }

    #[test]
    fn drag_snap_and_bounds_preserve_spacing_and_cancel_preserves_redo() {
        let mut core = UiCore::default();
        core.move_node(1, 17, 30).unwrap();
        core.move_node(3, 453, 246).unwrap();
        core.select_node(1).unwrap();
        core.apply(UiCoreEvent::ToggleNodeSelection(3)).unwrap();
        core.apply(UiCoreEvent::ToggleSnapGrid).unwrap();
        let initial = core.preview_graph().clone();
        core.apply(UiCoreEvent::BeginNodeDrag(1)).unwrap();
        core.apply(UiCoreEvent::UpdateNodeDrag {
            dx: 12,
            dy: i32::MAX,
        })
        .unwrap();
        let display = core.snapshot().graph;
        let a = display.node(1).unwrap();
        let b = display.node(3).unwrap();
        assert_eq!((a.x, a.y), (24, 44));
        assert_eq!((b.x - a.x, b.y - a.y), (436, 216));
        assert_eq!(b.y, GRAPH_MAX_Y);
        core.apply(UiCoreEvent::EndNodeDrag { commit: true })
            .unwrap();
        core.apply(UiCoreEvent::UndoGraph).unwrap();

        for (dx, dy, commit) in [(0, 0, true), (100, -100, false), (0, 0, false)] {
            core.apply(UiCoreEvent::BeginNodeDrag(1)).unwrap();
            core.apply(UiCoreEvent::UpdateNodeDrag { dx, dy }).unwrap();
            core.apply(UiCoreEvent::EndNodeDrag { commit }).unwrap();
            assert_eq!(core.snapshot().graph, initial);
            assert!(core.snapshot().workspace.can_redo);
        }
        core.apply(UiCoreEvent::RedoGraph).unwrap();
        assert_eq!(core.preview_graph(), &display);
    }

    #[test]
    fn grouping_is_deterministic_and_undo_does_not_touch_program() {
        let grouped = |ids: [u64; 2]| {
            let mut core = UiCore::default();
            for node in ids {
                core.apply(UiCoreEvent::ToggleNodeSelection(node)).unwrap();
            }
            let before = core.snapshot();
            core.apply(UiCoreEvent::GroupSelectedNodes).unwrap();
            let after = core.snapshot();
            assert_eq!(before.graph.edges, after.graph.edges);
            assert_eq!(
                before.workspace.program_graph,
                after.workspace.program_graph
            );
            assert_eq!(
                after.graph.node(1).unwrap().subgraph,
                after.graph.node(3).unwrap().subgraph
            );
            assert_ne!(
                before.graph.node(1).unwrap().subgraph,
                after.graph.node(1).unwrap().subgraph
            );
            core.apply(UiCoreEvent::UndoGraph).unwrap();
            assert_eq!(core.snapshot().graph, before.graph);
            core.apply(UiCoreEvent::RedoGraph).unwrap();
            assert_eq!(core.snapshot().graph, after.graph);
            after.graph.to_json().unwrap()
        };
        assert_eq!(grouped([1, 3]), grouped([3, 1]));
    }

    #[test]
    fn studio_cut_commits_graph_params_and_independent_monitors() {
        let mut core = UiCore::default();
        let original = core.controller().graph().clone();
        core.apply(UiCoreEvent::NodeParamStep {
            node: 4,
            control: InspectorControl::Bitrate,
            delta: 500,
        })
        .unwrap();
        core.set_preview_frame(CANVAS_LANDSCAPE, 1, 1, 1, vec![0x112233])
            .unwrap();
        assert_eq!(core.controller().graph(), &original);
        assert!(core.snapshot().workspace.preview_dirty);
        assert!(core
            .snapshot()
            .workspace
            .program_preview
            .landscape
            .pixels
            .is_empty());
        core.apply(UiCoreEvent::StudioCut).unwrap();
        let cut = core.snapshot();
        assert_eq!(core.controller().graph(), &cut.graph);
        assert_eq!(cut.workspace.program_graph, cut.graph);
        assert_eq!(cut.workspace.program_node_params[&4].bitrate_kbps, 6500);
        assert!(!cut.workspace.preview_dirty);
        assert!(
            Arc::ptr_eq(
                &core.preview.landscape.pixels,
                &core.workspace.program_preview.landscape.pixels
            ),
            "CUT must share immutable frame storage rather than copying it"
        );
        core.set_preview_frame(CANVAS_LANDSCAPE, 2, 1, 1, vec![0x445566])
            .unwrap();
        assert_eq!(
            core.snapshot()
                .workspace
                .program_preview
                .landscape
                .pixels
                .as_slice(),
            &[0x112233]
        );
        assert_ne!(
            core.preview.landscape.pixels.as_ptr(),
            core.workspace.program_preview.landscape.pixels.as_ptr()
        );
        assert_eq!(
            cut.preview.landscape.pixels.as_slice(),
            &[0x112233],
            "publishing PREVIEW must not mutate retained snapshots"
        );
        core.set_program_preview_frame(CANVAS_LANDSCAPE, 3, 1, 1, vec![0x778899])
            .unwrap();
        assert_eq!(core.preview().landscape.pixels.as_slice(), &[0x445566]);
        core.set_program_preview_frame(CANVAS_LANDSCAPE, 2, 1, 1, vec![0])
            .unwrap();
        assert_eq!(
            core.snapshot()
                .workspace
                .program_preview
                .landscape
                .pixels
                .as_slice(),
            &[0x778899]
        );
        assert!(core
            .set_program_preview_frame(CANVAS_LANDSCAPE, 4, 2, 1, vec![0])
            .is_err());
        core.clear_preview(CANVAS_LANDSCAPE);
        assert!(core
            .snapshot()
            .workspace
            .program_preview
            .landscape
            .is_real());
    }

    #[test]
    fn studio_cut_live_leaves_program_monitor_to_recorder() {
        let mut core = UiCore::default();
        core.set_preview_frame(CANVAS_LANDSCAPE, 1, 1, 1, vec![0x112233])
            .unwrap();
        core.set_program_preview_frame(CANVAS_LANDSCAPE, 2, 1, 1, vec![0x445566])
            .unwrap();
        let before = core.workspace.program_preview.clone();
        core.apply(UiCoreEvent::NodeParamStep {
            node: 4,
            control: InspectorControl::Bitrate,
            delta: 500,
        })
        .unwrap();
        core.studio_cut_live().unwrap();
        assert_eq!(core.workspace.program_graph, *core.preview_graph());
        assert_eq!(core.workspace.program_preview.landscape, before.landscape);
    }

    #[test]
    fn studio_rejected_cut_and_disabled_fade_preserve_program() {
        let mut core = UiCore::default();
        core.set_preview_frame(CANVAS_LANDSCAPE, 1, 1, 1, vec![7])
            .unwrap();
        core.studio_cut().unwrap();
        let before = core.snapshot().workspace;
        core.disconnect_port(1, 0, true);
        assert!(core.apply(UiCoreEvent::StudioCut).is_err());
        assert_eq!(core.controller().graph(), &before.program_graph);
        let after = core.snapshot().workspace;
        assert_eq!(after.program_graph, before.program_graph);
        assert_eq!(after.program_node_params, before.program_node_params);
        assert_eq!(after.program_preview, before.program_preview);
        assert!(!after.fade_available);
        assert!(core.apply(UiCoreEvent::StudioFade).is_err());
        assert!(core.snapshot().status.contains("FADE NO DISPONIBLE"));
        assert_eq!(
            core.snapshot().workspace.program_graph,
            before.program_graph
        );
        core.undo_graph();
        assert!(core.snapshot().graph_valid);
        core.redo_graph();
        assert!(!core.snapshot().graph_valid);
        assert_eq!(core.controller().graph(), &before.program_graph);
    }

    #[test]
    fn studio_history_restores_params_deletion_and_presets_without_touching_program() {
        let mut core = UiCore::default();
        core.node_text_char(5, 'A').unwrap();
        core.studio_cut().unwrap();
        let committed = core.snapshot().workspace;
        core.node_text_char(5, 'B').unwrap();
        core.select_node(5).unwrap();
        core.delete_selected_nodes().unwrap();
        core.apply(UiCoreEvent::UndoGraph).unwrap();
        assert_eq!(core.node_params[&5].text, "AB");
        assert_eq!(core.graph.node_param(5, "text"), Some("AB"));
        core.apply(UiCoreEvent::UndoGraph).unwrap();
        assert_eq!(core.node_params[&5].text, "A");
        assert!(!core.snapshot().workspace.preview_dirty);
        core.apply(UiCoreEvent::RedoGraph).unwrap();
        assert_eq!(core.node_params[&5].text, "AB");
        core.apply_graph_preset_by_name("16:9-twitch");
        assert!(!core.snapshot().workspace.can_redo);
        assert!(core.node_params.is_empty());
        core.undo_graph();
        assert_eq!(core.node_params[&5].text, "AB");
        assert_eq!(core.controller().graph(), &committed.program_graph);
        assert_eq!(
            core.snapshot().workspace.program_node_params,
            committed.program_node_params
        );
    }

    #[test]
    fn studio_history_is_bounded_and_ignores_non_graph_events() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SelectNode(1)).unwrap();
        core.apply(UiCoreEvent::SetGraphViewport {
            zoom_percent: 150,
            pan_x: 20,
            pan_y: -10,
        })
        .unwrap();
        assert!(!core.snapshot().workspace.can_undo);
        for x in 20..(20 + GRAPH_HISTORY_LIMIT as i32 + 10) {
            core.move_node(1, x, 24).unwrap();
        }
        assert_eq!(core.undo_graph.len(), GRAPH_HISTORY_LIMIT);
        for _ in 0..GRAPH_HISTORY_LIMIT {
            core.undo_graph();
        }
        assert!(!core.snapshot().workspace.can_undo);
        assert!(core.snapshot().workspace.can_redo);
        assert_eq!(core.graph.node(1).unwrap().x, 29);
        assert_eq!(core.snapshot().workspace.graph_zoom_percent, 150);
        core.move_node(1, 100, 24).unwrap();
        assert!(!core.snapshot().workspace.can_redo);
    }

    #[test]
    fn studio_geometry_round_trips_with_legacy_widget_layouts() {
        let mut core = UiCore::default();
        core.add_widget(WidgetKind::Text).unwrap();
        core.apply(UiCoreEvent::SetStudioPanels {
            left: 240,
            right: 300,
            monitors: 210,
        })
        .unwrap();
        core.apply(UiCoreEvent::SetGraphViewport {
            zoom_percent: 175,
            pan_x: -50,
            pan_y: 85,
        })
        .unwrap();
        let saved = core.save_layout().unwrap();
        assert!(WidgetLayout::from_json_str(&saved).is_ok());
        let mut loaded = UiCore::default();
        loaded.load_layout(&saved).unwrap();
        let w = loaded.snapshot().workspace;
        assert_eq!(
            (w.left_panel_width, w.right_panel_width, w.monitor_height),
            (240, 300, 210)
        );
        assert_eq!(
            (w.graph_zoom_percent, w.graph_pan_x, w.graph_pan_y),
            (175, -50, 85)
        );
        assert_eq!(loaded.snapshot().layout.widgets.len(), 1);
        let mut legacy = UiCore::default();
        legacy
            .load_layout(&core.canvas.save_json().unwrap())
            .unwrap();
        assert_eq!(legacy.snapshot().workspace.left_panel_width, 180);
        loaded
            .apply(UiCoreEvent::SetStudioPanels {
                left: 0,
                right: u16::MAX,
                monitors: 0,
            })
            .unwrap();
        loaded
            .apply(UiCoreEvent::SetGraphViewport {
                zoom_percent: 0,
                pan_x: i32::MIN,
                pan_y: i32::MAX,
            })
            .unwrap();
        let w = loaded.snapshot().workspace;
        assert_eq!(
            (w.left_panel_width, w.right_panel_width, w.monitor_height),
            (120, 360, 100)
        );
        assert_eq!(
            (w.graph_zoom_percent, w.graph_pan_x, w.graph_pan_y),
            (25, -16_384, 16_384)
        );
        let before = loaded.save_layout().unwrap();
        assert!(loaded
            .load_layout("{\"schema_version\":1,\"widgets\":[],\"liucast_studio_workspace\":[1]}")
            .is_err());
        assert_eq!(loaded.save_layout().unwrap(), before);
        assert!(loaded.load_layout(r#"{"schema_version":1,"widgets":[],"liucast_studio_workspace":[200,200,200,100,0,0],"liucast_preview_graph":null}"#).is_err());
        assert_eq!(loaded.save_layout().unwrap(), before);
    }
    use liucast_widget::{ChatMessage, WidgetEventKind, WidgetPayload};

    #[test]
    fn safe_area_snap_is_independent_for_landscape_and_portrait() {
        let mut core = UiCore::default();
        let id = core.add_widget(WidgetKind::Camera).unwrap();
        core.begin_drag(id, 300.0, 200.0).unwrap();
        let result = core.drag_to(200.0, 190.0).unwrap();
        assert!((result.rect.x - 96.0).abs() < f64::EPSILON);
        assert!(!result.guides.is_empty());
        core.end_drag().unwrap();
        core.select_canvas(CANVAS_PORTRAIT).unwrap();
        let placement = core.snapshot().layout.widgets[0]
            .placement(CANVAS_PORTRAIT)
            .unwrap()
            .clone();
        assert!(placement.rect.is_valid());
        assert_eq!(placement.canvas_id, CANVAS_PORTRAIT);
    }

    #[test]
    fn chrome_patterns_are_deterministic_and_switchable() {
        let mut chrome = ChromeState::default();
        assert!(chrome.dither_at(0, 0));
        assert!(!chrome.dither_at(1, 0));
        let first = chrome.noise_at(17, 31);
        assert_eq!(first, chrome.noise_at(17, 31));
        chrome.dither_enabled = false;
        chrome.noise_enabled = false;
        assert!(!chrome.dither_at(0, 0));
        assert!(!chrome.noise_at(17, 31));
    }

    #[test]
    fn ingest_live_event_records_recent_events_and_truncates_to_eight() {
        let mut core = UiCore::default();
        let source = EventSource::new(5, EventTopic::Chat);
        for index in 0..10 {
            let event = WidgetEvent::new(
                source.clone(),
                WidgetEventKind::Chat,
                WidgetPayload::Chat(ChatMessage {
                    author: format!("user{index}"),
                    text: format!("msg{index}"),
                    color: None,
                    badges: Vec::new(),
                }),
                EventOrigin::Live,
            );
            assert!(core.ingest_live_event(event));
        }
        let recent = core.snapshot().recent_events;
        assert_eq!(recent.len(), MAX_RECENT_EVENTS);
        assert_eq!(recent[0].topic, RecentTopic::Chat);
        assert_eq!(recent[0].text, "user2: msg2");
        assert_eq!(recent[7].text, "user9: msg9");

        let alert = WidgetEvent::new(
            EventSource::new(5, EventTopic::Alerts),
            WidgetEventKind::Alert,
            WidgetPayload::Alert(liucast_widget::AlertEvent {
                kind: "sub".into(),
                username: "ana".into(),
                message: "se suscribio".into(),
            }),
            EventOrigin::Live,
        );
        assert!(core.ingest_live_event(alert));
        let recent = core.snapshot().recent_events;
        assert_eq!(recent.len(), MAX_RECENT_EVENTS);
        assert_eq!(recent.last().unwrap().topic, RecentTopic::Alert);
        assert_eq!(recent.last().unwrap().text, "ana se suscribio");

        let mock_event = WidgetEvent::new(
            source,
            WidgetEventKind::Chat,
            WidgetPayload::Text("mock".into()),
            EventOrigin::Mock,
        );
        assert!(!core.ingest_live_event(mock_event));
        assert_eq!(core.recent_events().len(), MAX_RECENT_EVENTS);
    }

    #[test]
    fn mock_bus_is_offline_and_mock_events_are_filtered_when_disabled() {
        let mut core = UiCore::default();
        assert!(!core.publish_next_mock_event());
        core.set_mock(true);
        let events: Vec<_> = std::iter::from_fn(|| core.poll_widget_event()).collect();
        assert_eq!(events.len(), 5);
        assert!(events.iter().all(|event| event.origin == EventOrigin::Mock));
        // Publishing one event at a time cycles through the demo connector and
        // keeps the subscriber queue drained and recent_events bounded.
        for _ in 0..12 {
            assert!(core.publish_next_mock_event());
        }
        assert!(core.poll_widget_event().is_none());
        assert!(core.recent_events().len() <= MAX_RECENT_EVENTS);
        core.set_mock(false);
        assert!(!core.publish_next_mock_event());
        let source = EventSource::new(0, EventTopic::Chat);
        let mock = WidgetEvent::new(
            source.clone(),
            WidgetEventKind::Chat,
            WidgetPayload::Text("mock".into()),
            EventOrigin::Mock,
        );
        assert!(!core.publish_widget_event(mock));
        let live = WidgetEvent::new(
            source,
            WidgetEventKind::Chat,
            WidgetPayload::Chat(ChatMessage {
                author: "local-test".into(),
                text: "live-origin test".into(),
                color: None,
                badges: Vec::new(),
            }),
            EventOrigin::Live,
        );
        assert!(core.publish_widget_event(live));
        assert_eq!(core.poll_widget_event().unwrap().origin, EventOrigin::Live);
    }

    #[test]
    fn modules_have_explicit_live_contract_and_unavailable_states() {
        let mut core = UiCore::default();
        let snapshot = core.snapshot();
        assert_eq!(snapshot.modules.len(), 5);
        for module in &snapshot.modules {
            let expected = match module.kind {
                UiModuleKind::Twitch | UiModuleKind::YouTube | UiModuleKind::Rtmp => {
                    UiModuleState::Live
                }
                UiModuleKind::TikTok | UiModuleKind::Srt => UiModuleState::Contract,
            };
            assert_eq!(module.state, expected);
        }
        core.set_module_state(UiModuleKind::Srt, UiModuleState::Unavailable, "test outage");
        let snapshot = core.snapshot();
        assert_eq!(
            snapshot
                .modules
                .iter()
                .find(|module| module.kind == UiModuleKind::Srt)
                .unwrap()
                .state,
            UiModuleState::Unavailable
        );
    }

    #[test]
    fn layouts_round_trip_through_json_and_restore_widget_ids() {
        let mut core = UiCore::default();
        let first = core.add_widget(WidgetKind::Camera).unwrap();
        let second = core.add_widget(WidgetKind::Chat).unwrap();
        let saved = core.save_layout().unwrap();

        let mut reloaded = UiCore::default();
        reloaded.load_layout(&saved).unwrap();
        assert_eq!(reloaded.snapshot().layout.widgets.len(), 2);
        assert!(reloaded.snapshot().layout.widget(first).is_some());
        let next = reloaded.add_widget(WidgetKind::Text).unwrap();
        assert_eq!(next, second + 1);
        assert!(reloaded
            .controller()
            .profile()
            .active_scene()
            .and_then(|scene| scene.source(first))
            .is_some());
        assert!(reloaded.load_layout("not json").is_err());
        reloaded.select_widget(first).unwrap();
        assert_eq!(reloaded.snapshot().selected_widget, Some(first));
    }

    #[test]
    fn recording_emits_controller_host_commands_without_login() {
        let mut core = UiCore::default();
        assert_eq!(
            core.apply(UiCoreEvent::StartRecording).unwrap(),
            Some(UiCoreCommand::BeginRecording)
        );
        assert!(core.snapshot().recording);
        assert_eq!(
            core.apply(UiCoreEvent::StopRecording).unwrap(),
            Some(UiCoreCommand::FinishRecording)
        );
        assert!(!core.snapshot().recording);
        assert!(core.save_layout().unwrap().contains("schema_version"));
    }

    #[test]
    fn layer_tab_manages_z_order_visibility_and_lock() {
        let mut core = UiCore::default();
        let first = core.add_widget(WidgetKind::Chat).unwrap();
        let second = core.add_widget(WidgetKind::Alert).unwrap();
        assert_eq!(core.left_tab(), LeftTab::Add);
        core.apply(UiCoreEvent::SelectLeftTab(LeftTab::Layers))
            .unwrap();
        assert_eq!(core.left_tab(), LeftTab::Layers);

        // Order by z_index: both start at 0, stable sort keeps insertion order.
        let z_before = core
            .snapshot()
            .layout
            .widget(second)
            .unwrap()
            .placement(CANVAS_LANDSCAPE)
            .unwrap()
            .z_index;
        core.apply(UiCoreEvent::LayerDown(second)).unwrap();
        let z_after = core
            .snapshot()
            .layout
            .widget(second)
            .unwrap()
            .placement(CANVAS_LANDSCAPE)
            .unwrap()
            .z_index;
        assert_eq!(z_after, z_before.saturating_sub(1).max(0));

        core.apply(UiCoreEvent::LayerToggleVisible(first)).unwrap();
        assert!(
            !core
                .snapshot()
                .layout
                .widget(first)
                .unwrap()
                .placement(CANVAS_LANDSCAPE)
                .unwrap()
                .visible
        );
        core.apply(UiCoreEvent::LayerToggleLock(first)).unwrap();
        assert!(
            core.snapshot()
                .layout
                .widget(first)
                .unwrap()
                .placement(CANVAS_LANDSCAPE)
                .unwrap()
                .locked
        );
        // A locked widget rejects drags through the core state machine.
        assert!(core
            .apply(UiCoreEvent::BeginDrag {
                widget: first,
                x: 10.0,
                y: 10.0
            })
            .is_err());
    }

    #[test]
    fn config_modal_edits_widget_title_size_and_output_draft() {
        let mut core = UiCore::default();
        let id = core.add_widget(WidgetKind::Text).unwrap();
        core.apply(UiCoreEvent::OpenConfigWidget(id)).unwrap();
        assert!(core.snapshot().config.is_some());
        core.apply(UiCoreEvent::Config(ConfigAction::FocusText))
            .unwrap();
        for ch in "Hola".chars() {
            core.apply(UiCoreEvent::Config(ConfigAction::Char(ch)))
                .unwrap();
        }
        core.apply(UiCoreEvent::Config(ConfigAction::Backspace))
            .unwrap();
        assert_eq!(
            core.snapshot().layout.widget(id).unwrap().config.title,
            "Hol"
        );
        let width_before = core
            .snapshot()
            .layout
            .widget(id)
            .unwrap()
            .placement(CANVAS_LANDSCAPE)
            .unwrap()
            .rect
            .width;
        core.apply(UiCoreEvent::Config(ConfigAction::WidgetSizeDelta(1)))
            .unwrap();
        let width_after = core
            .snapshot()
            .layout
            .widget(id)
            .unwrap()
            .placement(CANVAS_LANDSCAPE)
            .unwrap()
            .rect
            .width;
        assert!(width_after > width_before);
        core.apply(UiCoreEvent::Config(ConfigAction::WidgetOpacityDelta(-10)))
            .unwrap();
        assert_eq!(
            core.snapshot()
                .layout
                .widget(id)
                .unwrap()
                .config
                .settings
                .get("opacity")
                .map(String::as_str),
            Some("70")
        );
        core.apply(UiCoreEvent::Config(ConfigAction::Close))
            .unwrap();
        assert!(core.snapshot().config.is_none());

        core.apply(UiCoreEvent::OpenConfigModule(UiModuleKind::Twitch))
            .unwrap();
        let draft_before = core.output_draft(UiModuleKind::Twitch).unwrap().clone();
        core.apply(UiCoreEvent::Config(ConfigAction::OutputFormatToggle))
            .unwrap();
        let draft_after = core.output_draft(UiModuleKind::Twitch).unwrap().clone();
        assert_ne!(draft_before.format, draft_after.format);
        core.apply(UiCoreEvent::Config(ConfigAction::OutputBitrateDelta(500)))
            .unwrap();
        assert_eq!(
            core.output_draft(UiModuleKind::Twitch)
                .unwrap()
                .bitrate_kbps,
            draft_before.bitrate_kbps + 500
        );
    }

    #[test]
    fn only_live_modules_can_be_enabled_and_emit_requires_one() {
        let mut core = UiCore::default();
        assert!(!core.can_emit());
        assert!(core.apply(UiCoreEvent::Emit).is_err());
        // Contract/Unavailable modules never enable a fake connection.
        assert!(!core.toggle_module(UiModuleKind::TikTok));
        assert!(!core.toggle_module(UiModuleKind::Srt));
        assert!(core.snapshot().enabled_modules.is_empty());

        core.apply(UiCoreEvent::ToggleModule(UiModuleKind::Twitch))
            .unwrap();
        assert!(core.can_emit());
        assert_eq!(
            core.apply(UiCoreEvent::Emit).unwrap(),
            Some(UiCoreCommand::BeginStreaming)
        );
        // Recording does not block emit: local MKV keeps running in parallel.
        core.apply(UiCoreEvent::ToggleModule(UiModuleKind::Twitch))
            .unwrap();
        assert!(!core.can_emit());
        core.apply(UiCoreEvent::ToggleMute(AudioChannel::Mic))
            .unwrap();
        assert!(core.snapshot().mic_muted);
        core.apply(UiCoreEvent::ToggleMute(AudioChannel::Mic))
            .unwrap();
        assert!(!core.snapshot().mic_muted);
    }

    #[test]
    fn emit_is_allowed_while_recording_and_preview_defaults_to_no_signal() {
        let mut core = UiCore::default();
        let snapshot = core.snapshot();
        assert_eq!(snapshot.preview.landscape.source, PreviewSource::None);
        assert_eq!(snapshot.preview.portrait.source, PreviewSource::None);
        assert!(snapshot.node_thumbnails.is_empty());
        assert_eq!(PreviewSource::None.label_es(), "SIN SENAL");
        assert_eq!(PreviewSource::Mock.label_es(), "PREVIA MOCK");
        assert_eq!(PreviewSource::Real.label_es(), "CAPTURA REAL");

        // Start recording, enable a Live output and emit concurrently.
        core.apply(UiCoreEvent::StartRecording).unwrap();
        assert!(core.snapshot().recording);
        core.apply(UiCoreEvent::ToggleModule(UiModuleKind::Twitch))
            .unwrap();
        assert!(core.can_emit());
        assert_eq!(
            core.apply(UiCoreEvent::Emit).unwrap(),
            Some(UiCoreCommand::BeginStreaming)
        );
    }

    #[test]
    fn preview_frames_validate_size_canvas_and_sequence() {
        let mut core = UiCore::default();
        // Unknown canvas is rejected.
        assert!(core.set_preview_frame(99, 1, 2, 2, vec![0; 4]).is_err());
        // Shape mismatch is rejected before touching the slot.
        assert!(core
            .set_preview_frame(CANVAS_LANDSCAPE, 1, 2, 2, vec![0; 3])
            .is_err());
        assert!(core
            .set_preview_frame(CANVAS_LANDSCAPE, 1, 0, 2, Vec::new())
            .is_err());
        assert!(core
            .set_preview_frame(CANVAS_LANDSCAPE, 1, PREVIEW_MAX_WIDTH + 1, 1, vec![0; 321])
            .is_err());
        assert_eq!(core.preview().landscape.source, PreviewSource::None);

        // First real frame is accepted on the landscape monitor.
        core.set_preview_frame(CANVAS_LANDSCAPE, 5, 2, 2, vec![0x111111; 4])
            .unwrap();
        assert!(core.preview().landscape.is_real());
        assert_eq!(core.preview().landscape.seq, 5);
        assert_eq!(core.preview().landscape.pixel_at(1, 1), Some(0x111111));
        assert_eq!(core.preview().landscape.pixel_at(2, 0), None);
        // Portrait monitor stays independent until it receives its own frame.
        assert_eq!(core.preview().portrait.source, PreviewSource::None);
        core.set_preview_frame(CANVAS_PORTRAIT, 1, 1, 2, vec![0x222222; 2])
            .unwrap();
        assert!(core.preview().portrait.is_real());

        // Older sequences never regress the visible frame.
        core.set_preview_frame(CANVAS_LANDSCAPE, 4, 2, 2, vec![0x333333; 4])
            .unwrap();
        assert_eq!(core.preview().landscape.seq, 5);
        assert_eq!(core.preview().landscape.pixel_at(0, 0), Some(0x111111));

        // Clearing returns to SIN SENAL and releases the monitor for new data.
        core.clear_preview(CANVAS_LANDSCAPE);
        assert_eq!(core.preview().landscape.source, PreviewSource::None);
        assert!(core.preview().landscape.pixels.is_empty());
        core.set_preview_frame(CANVAS_LANDSCAPE, 1, 1, 1, vec![0x444444])
            .unwrap();
        assert_eq!(core.preview().landscape.pixel_at(0, 0), Some(0x444444));
        let snapshot = core.snapshot();
        assert_eq!(snapshot.preview.landscape.source, PreviewSource::Real);
    }

    #[test]
    fn node_thumbnails_accept_only_graph_nodes_and_latest_sequence() {
        let mut core = UiCore::default();
        let first = NodeThumbnail::new(3, 12, 10, vec![0x00abcdef; 120]).unwrap();
        assert!(core.set_node_thumbnail(1, first.clone()));
        assert_eq!(core.node_thumbnail(1), Some(&first));
        assert_eq!(core.snapshot().node_thumbnails.len(), 1);
        // Same seq is idempotent, older seq is rejected.
        assert!(core.set_node_thumbnail(1, first.clone()));
        let stale = NodeThumbnail::new(2, 12, 10, vec![0; 120]).unwrap();
        assert!(!core.set_node_thumbnail(1, stale));
        assert_eq!(core.node_thumbnail(1), Some(&first));
        // Newer seq updates.
        let newer = NodeThumbnail::new(9, 12, 10, vec![0x000000ff; 120]).unwrap();
        assert!(core.set_node_thumbnail(1, newer.clone()));
        assert_eq!(core.node_thumbnail(1), Some(&newer));
        // Unknown node ids and malformed bitmaps are rejected.
        assert!(
            !core.set_node_thumbnail(999, NodeThumbnail::new(10, 12, 10, vec![0; 120]).unwrap())
        );
        let bogus = NodeThumbnail {
            seq: 11,
            width: 12,
            height: 10,
            pixels: vec![0; 4],
        };
        assert!(!core.set_node_thumbnail(1, bogus));
        assert_eq!(core.node_thumbnail(1), Some(&newer));
        assert_eq!(core.snapshot().node_thumbnails.len(), 1);
    }

    #[test]
    fn module_states_stay_live_contract_or_unavailable() {
        let core = UiCore::default();
        let snapshot = core.snapshot();
        for module in &snapshot.modules {
            assert!(matches!(
                module.state,
                UiModuleState::Live | UiModuleState::Contract | UiModuleState::Unavailable
            ));
        }
        assert!(snapshot
            .modules
            .iter()
            .all(|module| !module.state.label_es().is_empty()));
    }

    #[test]
    fn hardware_status_and_add_widget_status_are_spanish() {
        let mut core = UiCore::default();
        core.set_hardware_status("HW: GPU AMD | VA-API VERIFICADO");
        assert_eq!(
            core.snapshot().hardware_status,
            "HW: GPU AMD | VA-API VERIFICADO"
        );
        assert!(core.snapshot().status.contains("listo"));
        let id = core.add_widget(WidgetKind::Chat).unwrap();
        assert_eq!(core.snapshot().status, format!("aniadido widget chat {id}"));
        assert_eq!(UiModuleState::Live.label_es(), "LISTO");
        assert_eq!(UiModuleState::Contract.label_es(), "CONTRATO");
        assert_eq!(UiModuleState::Unavailable.label_es(), "NO DISP.");
    }

    #[test]
    fn view_mode_graph_preset_links_and_nodes_work_offline() {
        let mut core = UiCore::default();
        let snapshot = core.snapshot();
        assert_eq!(snapshot.view_mode, ViewMode::Nodos);
        assert!(snapshot.graph_valid);
        assert_eq!(snapshot.graph.nodes.len(), 6);
        assert_eq!(snapshot.bitrate_bps, 0);
        assert_eq!(ViewMode::Rapido.toggled(), ViewMode::Nodos);

        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        assert_eq!(core.snapshot().view_mode, ViewMode::Nodos);
        core.apply(UiCoreEvent::SelectNode(4)).unwrap();
        assert_eq!(core.snapshot().selected_node, Some(4));
        assert!(core.snapshot().status.contains("LISTO"));
        assert!(!core.snapshot().telemetry.streaming);
        assert!(core.apply(UiCoreEvent::SelectNode(999)).is_err());

        core.apply(UiCoreEvent::MoveNode {
            node: 4,
            x: 9999,
            y: -20,
        })
        .unwrap();
        let node = core.snapshot().graph.node(4).unwrap().clone();
        assert_eq!((node.x, node.y), (liucast_graph::GRAPH_MAX_X, 0));

        assert!(!core.snapshot().graph.subgraph(2).unwrap().collapsed);
        core.apply(UiCoreEvent::ToggleSubgraph(2)).unwrap();
        assert!(core.snapshot().graph.subgraph(2).unwrap().collapsed);

        // Disconnect an input (node 4, port 2 = widget) and reconnect it.
        core.apply(UiCoreEvent::BeginLink {
            node: 4,
            port: 2,
            out: false,
        })
        .unwrap();
        assert!(!core.snapshot().graph.edge_exists(5, 0, 4, 2));
        core.apply(UiCoreEvent::BeginLink {
            node: 5,
            port: 0,
            out: true,
        })
        .unwrap();
        assert!(core.snapshot().link_source.is_some());
        core.apply(UiCoreEvent::CompleteLink {
            node: 4,
            port: 2,
            out: false,
        })
        .unwrap();
        assert!(core.snapshot().graph.edge_exists(5, 0, 4, 2));
        assert!(core.snapshot().graph_valid);
        assert!(core.snapshot().link_source.is_none());

        // Incompatible links (audio -> video) are rejected honestly.
        core.apply(UiCoreEvent::BeginLink {
            node: 2,
            port: 0,
            out: true,
        })
        .unwrap();
        core.apply(UiCoreEvent::CompleteLink {
            node: 3,
            port: 0,
            out: false,
        })
        .unwrap();
        assert!(core.snapshot().status.contains("rechazado"));
        assert!(core.snapshot().graph_valid);
        core.apply(UiCoreEvent::CancelLink).unwrap();
        assert!(core.snapshot().link_source.is_none());

        core.apply(UiCoreEvent::ApplyGraphPreset).unwrap();
        let snapshot = core.snapshot();
        assert!(snapshot.graph_valid);
        assert_eq!(snapshot.selected_node, None);
        assert!(snapshot.graph_status.contains("local-mkv-1min"));
        core.revalidate_graph();
        assert!(core.snapshot().graph_status.contains("GRAFO OK"));
    }

    #[test]
    fn graph_bypass_mute_solo_events_toggle_flags_and_revalidate() {
        let mut core = UiCore::default();
        assert!(core.snapshot().graph_valid);

        // [M] on the 9:16 TikTok output leaves the 16:9 MKV lane running.
        core.apply(UiCoreEvent::ToggleNodeMute(6)).unwrap();
        assert!(core.snapshot().graph.node(6).unwrap().muted);
        assert_eq!(core.snapshot().status, "MUTE nodo 6 ON");
        assert!(core.snapshot().graph_valid);
        assert!(core.snapshot().graph_status.contains("GRAFO OK"));
        assert!(!core.controller().graph().node(6).unwrap().muted);

        // [B] on the video filter resolves the output wires upstream.
        core.apply(UiCoreEvent::ToggleNodeBypass(3)).unwrap();
        assert!(core.snapshot().graph.node(3).unwrap().bypass);
        assert_eq!(core.snapshot().status, "BYPASS nodo 3 ON");
        assert!(core.snapshot().graph_valid);
        assert!(!core.controller().graph().node(3).unwrap().bypass);

        // [S] on the MKV output clears any other solo node.
        core.apply(UiCoreEvent::ToggleNodeSolo(4)).unwrap();
        assert!(core.snapshot().graph.node(4).unwrap().solo);
        assert_eq!(core.snapshot().status, "SOLO nodo 4 ON");
        core.apply(UiCoreEvent::ToggleNodeSolo(6)).unwrap();
        assert!(core.snapshot().graph.node(6).unwrap().solo);
        assert!(!core.snapshot().graph.node(4).unwrap().solo);

        // Toggling back clears each flag.
        core.apply(UiCoreEvent::ToggleNodeSolo(6)).unwrap();
        assert!(!core.snapshot().graph.node(6).unwrap().solo);
        assert_eq!(core.snapshot().status, "SOLO nodo 6 OFF");
        core.apply(UiCoreEvent::ToggleNodeMute(6)).unwrap();
        assert!(!core.snapshot().graph.node(6).unwrap().muted);
        core.apply(UiCoreEvent::ToggleNodeBypass(3)).unwrap();
        assert!(!core.snapshot().graph.node(3).unwrap().bypass);
        assert!(core.snapshot().graph_valid);

        // Unknown node ids are rejected honestly and leave the graph intact.
        assert!(core.apply(UiCoreEvent::ToggleNodeMute(999)).is_err());
        assert!(core.apply(UiCoreEvent::ToggleNodeBypass(999)).is_err());
        assert!(core.apply(UiCoreEvent::ToggleNodeSolo(999)).is_err());
        assert!(core.snapshot().graph_valid);
    }

    #[test]
    fn bayer_dither_is_a_balanced_4x4_pattern() {
        let chrome = ChromeState::default();
        let lit = (0..4)
            .flat_map(|y| (0..4).map(move |x| (x, y)))
            .filter(|(x, y)| chrome.dither_at(*x, *y))
            .count();
        assert_eq!(lit, 8, "Bayer 4x4 must light half the matrix");
        let mut off = chrome;
        off.dither_enabled = false;
        assert!(!off.dither_at(0, 0));
        assert!(!(0..4)
            .flat_map(|y| (0..4).map(move |x| (x, y)))
            .any(|(x, y)| off.dither_at(x, y)));
    }

    #[test]
    fn node_multi_selection_and_marquee_select_nodes_in_rect() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        core.apply(UiCoreEvent::ToggleNodeSelection(1)).unwrap();
        core.apply(UiCoreEvent::ToggleNodeSelection(3)).unwrap();
        let snapshot = core.snapshot();
        assert_eq!(snapshot.selected_nodes, vec![1, 3]);
        assert_eq!(snapshot.selected_node, Some(3));
        // Toggling an already selected node removes it from the set.
        core.apply(UiCoreEvent::ToggleNodeSelection(1)).unwrap();
        assert_eq!(core.snapshot().selected_nodes, vec![3]);
        assert_eq!(core.snapshot().selected_node, Some(3));
        assert!(core.apply(UiCoreEvent::ToggleNodeSelection(999)).is_err());
        core.apply(UiCoreEvent::ClearNodeSelection).unwrap();
        assert!(core.snapshot().selected_nodes.is_empty());

        // Nodes 1 (8..112, 24..58) and 3 (140..244, 24..58) sit on the top row.
        core.apply(UiCoreEvent::BeginMarquee { x: 0, y: 0 })
            .unwrap();
        assert!(core.snapshot().marquee.is_some());
        core.apply(UiCoreEvent::UpdateMarquee { x: 150, y: 60 })
            .unwrap();
        assert_eq!(core.snapshot().marquee, Some((0, 0, 150, 60)));
        core.apply(UiCoreEvent::EndMarquee).unwrap();
        let snapshot = core.snapshot();
        assert_eq!(snapshot.selected_nodes, vec![1, 3]);
        assert_eq!(snapshot.selected_node, Some(3));
        assert_eq!(snapshot.marquee, None);

        // A tiny box (a click) clears the selection instead.
        core.apply(UiCoreEvent::BeginMarquee { x: 10, y: 10 })
            .unwrap();
        core.apply(UiCoreEvent::UpdateMarquee { x: 11, y: 11 })
            .unwrap();
        core.apply(UiCoreEvent::EndMarquee).unwrap();
        let snapshot = core.snapshot();
        assert!(snapshot.selected_nodes.is_empty());
        assert_eq!(snapshot.selected_node, None);
    }

    #[test]
    fn moving_a_multi_selection_moves_every_selected_node() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        core.apply(UiCoreEvent::MoveNodes(vec![(1, 48, 48), (3, 168, 48)]))
            .unwrap();
        let snapshot = core.snapshot();
        let one = snapshot.graph.node(1).unwrap();
        assert_eq!((one.x, one.y), (48, 48));
        let three = snapshot.graph.node(3).unwrap();
        assert_eq!((three.x, three.y), (168, 48));
        assert_eq!(core.controller().graph().node(1).unwrap().x, 8);
        assert_eq!(core.controller().graph().node(3).unwrap().x, 140);
        core.apply(UiCoreEvent::StudioCut).unwrap();
        assert_eq!(core.controller().graph(), &snapshot.graph);

        // Snap grid is off by default: exact coordinates are kept.
        core.apply(UiCoreEvent::MoveNode {
            node: 4,
            x: 100,
            y: 77,
        })
        .unwrap();
        let moved = core.snapshot().graph.node(4).unwrap().clone();
        assert_eq!((moved.x, moved.y), (100, 77));
        assert!(!core.snapshot().snap_enabled);
        core.apply(UiCoreEvent::ToggleSnapGrid).unwrap();
        assert!(core.snapshot().snap_enabled);
        assert!(core.snapshot().status.contains("24"));
        // 100 rounds to 96, 77 rounds to 72 on the 24px lattice.
        core.apply(UiCoreEvent::MoveNode {
            node: 4,
            x: 100,
            y: 77,
        })
        .unwrap();
        let snapped = core.snapshot().graph.node(4).unwrap().clone();
        assert_eq!((snapped.x, snapped.y), (96, 72));
        core.apply(UiCoreEvent::ToggleSnapGrid).unwrap();
        assert!(!core.snapshot().snap_enabled);
    }

    #[test]
    fn snap_grid_rounds_moves_only_when_enabled() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        core.apply(UiCoreEvent::MoveNode {
            node: 4,
            x: 100,
            y: 77,
        })
        .unwrap();
        let moved = core.snapshot().graph.node(4).unwrap().clone();
        assert_eq!((moved.x, moved.y), (100, 77));
        core.apply(UiCoreEvent::ToggleSnapGrid).unwrap();
        core.apply(UiCoreEvent::MoveNode {
            node: 4,
            x: 100,
            y: 77,
        })
        .unwrap();
        let snapped = core.snapshot().graph.node(4).unwrap().clone();
        assert_eq!((snapped.x, snapped.y), (96, 72));
    }

    #[test]
    fn quick_disconnect_removes_edges_and_revalidates() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        // Node 5 (TEXTO) feeds 4:2 (widget) and 4:3 (control).
        assert!(core.snapshot().graph.edge_exists(5, 0, 4, 2));
        assert!(core.snapshot().graph.edge_exists(5, 1, 4, 3));
        core.apply(UiCoreEvent::DisconnectNode(5)).unwrap();
        let snapshot = core.snapshot();
        assert!(!snapshot.graph.edge_exists(5, 0, 4, 2));
        assert!(!snapshot.graph.edge_exists(5, 1, 4, 3));
        assert!(snapshot.status.contains("quitados"));
        // The widget wires are optional, so the DAG stays valid.
        assert!(snapshot.graph_valid);
        assert!(core.apply(UiCoreEvent::DisconnectNode(999)).is_err());

        // Disconnecting an optional input port through its explicit event.
        core.apply(UiCoreEvent::DisconnectPort {
            node: 4,
            port: 2,
            out: false,
        })
        .unwrap();
        assert!(!core.snapshot().graph.edge_exists(5, 0, 4, 2));

        // Disconnecting the required video output leaves the filter unserved.
        assert!(core.snapshot().graph.edge_exists(1, 0, 3, 0));
        core.apply(UiCoreEvent::DisconnectPort {
            node: 1,
            port: 0,
            out: true,
        })
        .unwrap();
        let snapshot = core.snapshot();
        assert!(!snapshot.graph.edge_exists(1, 0, 3, 0));
        assert!(!snapshot.graph_valid);
        assert!(snapshot.graph_status.starts_with("GRAFO:"));
    }

    #[test]
    fn palette_filters_by_category_and_query_and_adds_nodes_selected() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        assert!(!core.snapshot().palette_open);
        core.apply(UiCoreEvent::TogglePalette).unwrap();
        assert!(core.snapshot().palette_open);
        assert_eq!(core.snapshot().palette_category, PaletteCategory::Entrada);
        assert_eq!(core.snapshot().palette_results.len(), 6);

        core.apply(UiCoreEvent::SetPaletteCategory(PaletteCategory::Widget))
            .unwrap();
        let widgets = core.snapshot().palette_results;
        assert_eq!(widgets.len(), 9);
        assert!(widgets.contains(&NodeKind::Widget(WidgetNodeKind::Stack)));
        assert!(widgets.contains(&NodeKind::Widget(WidgetNodeKind::Effect)));
        for ch in "cha".chars() {
            core.apply(UiCoreEvent::PaletteChar(ch)).unwrap();
        }
        assert_eq!(core.snapshot().palette_query, "cha");
        let results = core.snapshot().palette_results;
        assert!(results.contains(&NodeKind::Widget(WidgetNodeKind::Chat)));
        assert!(!results.contains(&NodeKind::Widget(WidgetNodeKind::Camera)));
        core.apply(UiCoreEvent::PaletteBackspace).unwrap();
        assert_eq!(core.snapshot().palette_query, "ch");
        core.apply(UiCoreEvent::PaletteBackspace).unwrap();
        core.apply(UiCoreEvent::PaletteBackspace).unwrap();
        assert!(core.snapshot().palette_query.is_empty());

        let before = core.snapshot().graph.nodes.len();
        core.apply(UiCoreEvent::PaletteAdd(NodeKind::Widget(
            WidgetNodeKind::Chat,
        )))
        .unwrap();
        let snapshot = core.snapshot();
        assert_eq!(snapshot.graph.nodes.len(), before + 1);
        let id = snapshot.selected_node.expect("palette node selected");
        assert_eq!(snapshot.selected_nodes, vec![id]);
        assert!(snapshot
            .node_inspector
            .as_ref()
            .is_some_and(|i| i.node == id));
        assert!(!snapshot.palette_open);
        assert!(snapshot.graph_valid);
        assert!(snapshot.node_inspector.as_ref().unwrap().controls == vec![InspectorControl::Mock]);
    }

    #[test]
    fn palette_arrow_navigates_and_adds_selected() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        core.apply(UiCoreEvent::TogglePalette).unwrap();
        let results = core.snapshot().palette_results;
        assert!(!results.is_empty());
        // Opening the palette lands the cursor on the first row.
        assert_eq!(core.snapshot().palette_selected, 0);
        assert_eq!(core.palette_selected_kind(), results.first().copied());

        // Arrow down walks the list, keeping the selected kind in sync.
        core.apply(UiCoreEvent::PaletteNext).unwrap();
        assert_eq!(core.snapshot().palette_selected, 1);
        assert_eq!(core.palette_selected_kind(), results.get(1).copied());

        // The cursor wraps forward once past the last row.
        for _ in 1..results.len() {
            core.apply(UiCoreEvent::PaletteNext).unwrap();
        }
        assert_eq!(core.snapshot().palette_selected, 0);

        // Arrow up from the top wraps to the bottom row.
        core.apply(UiCoreEvent::PalettePrev).unwrap();
        let last = results.len() - 1;
        assert_eq!(core.snapshot().palette_selected, last);
        let target = results[last];

        // Enter adds exactly the highlighted kind.
        let before = core.snapshot().graph.nodes.len();
        core.apply(UiCoreEvent::PaletteAddSelected).unwrap();
        let snapshot = core.snapshot();
        assert_eq!(snapshot.graph.nodes.len(), before + 1);
        let id = snapshot.selected_node.expect("added node selected");
        let added = snapshot
            .graph
            .nodes
            .iter()
            .find(|node| node.id == id)
            .expect("selected node present");
        assert_eq!(added.kind, target);
        // Adding closes the palette.
        assert!(!snapshot.palette_open);
    }

    #[test]
    fn inspector_exposes_only_relevant_controls_and_edits_params() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        // No selection -> no inspector.
        assert!(core.snapshot().node_inspector.is_none());

        // MIC ALSA (2): gain and mute only.
        core.apply(UiCoreEvent::SelectNode(2)).unwrap();
        let inspector = core.snapshot().node_inspector.expect("inspector");
        assert_eq!(inspector.node, 2);
        assert_eq!(
            inspector.controls,
            vec![InspectorControl::Gain, InspectorControl::Mute]
        );
        assert!(inspector.state_label.is_none());
        core.apply(UiCoreEvent::NodeGainDelta { node: 2, delta: -6 })
            .unwrap();
        core.apply(UiCoreEvent::ToggleNodeParamMute(2)).unwrap();
        let inspector = core.snapshot().node_inspector.unwrap();
        assert_eq!(inspector.params.gain_db, -6);
        assert!(inspector.params.mute);
        // Gain is clamped to -60..=12.
        core.apply(UiCoreEvent::NodeGainDelta {
            node: 2,
            delta: -999,
        })
        .unwrap();
        assert_eq!(core.snapshot().node_inspector.unwrap().params.gain_db, -60);

        // GRABAR MKV (4): ingest + honest local state label.
        core.apply(UiCoreEvent::SelectNode(4)).unwrap();
        let inspector = core.snapshot().node_inspector.unwrap();
        assert_eq!(inspector.controls, vec![InspectorControl::Ingest]);
        assert_eq!(inspector.state_label.as_deref(), Some("LOCAL (LISTO)"));
        assert_eq!(inspector.params.ingest, "grabacion.mkv");
        core.apply(UiCoreEvent::ToggleNodeIngestFocus(4)).unwrap();
        assert!(core.snapshot().inspector_text_focus);
        // The default name is in place, so this test focuses on the edit path
        // through the explicit per-node text events.
        core.apply(UiCoreEvent::NodeIngestChar { node: 4, ch: 'X' })
            .unwrap();
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.ingest,
            "grabacion.mkvX"
        );
        core.apply(UiCoreEvent::NodeIngestBackspace(4)).unwrap();
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.ingest,
            "grabacion.mkv"
        );

        // TIKTOK (6): honest Contract state and default ingest.
        core.apply(UiCoreEvent::SelectNode(6)).unwrap();
        let inspector = core.snapshot().node_inspector.unwrap();
        assert_eq!(inspector.controls, vec![InspectorControl::Ingest]);
        assert_eq!(inspector.state_label.as_deref(), Some("CONTRATO"));
        assert_eq!(inspector.params.ingest, "");

        // TEXTO (5): mock + text.
        core.apply(UiCoreEvent::SelectNode(5)).unwrap();
        let inspector = core.snapshot().node_inspector.unwrap();
        assert_eq!(
            inspector.controls,
            vec![InspectorControl::Mock, InspectorControl::Text]
        );
        core.apply(UiCoreEvent::ToggleNodeMock(5)).unwrap();
        assert!(core.snapshot().node_inspector.unwrap().params.mock);
        core.apply(UiCoreEvent::ToggleNodeTextFocus(5)).unwrap();
        assert!(core.snapshot().inspector_text_focus);
        core.apply(UiCoreEvent::NodeTextChar { node: 5, ch: 'H' })
            .unwrap();
        assert_eq!(core.snapshot().node_inspector.unwrap().params.text, "H");
        core.apply(UiCoreEvent::NodeTextBackspace(5)).unwrap();
        assert_eq!(core.snapshot().node_inspector.unwrap().params.text, "");

        // CAMARA added from the palette: crop + scale.
        core.apply(UiCoreEvent::PaletteAdd(NodeKind::Widget(
            WidgetNodeKind::Camera,
        )))
        .unwrap();
        let id = core.snapshot().selected_node.expect("camera selected");
        let inspector = core.snapshot().node_inspector.unwrap();
        assert_eq!(
            inspector.controls,
            vec![InspectorControl::Crop, InspectorControl::Scale]
        );
        assert_eq!(inspector.params.crop_percent, 0);
        assert_eq!(inspector.params.scale_tenths, 10);
        core.apply(UiCoreEvent::NodeCropDelta {
            node: id,
            delta: 10,
        })
        .unwrap();
        core.apply(UiCoreEvent::NodeScaleDelta { node: id, delta: 5 })
            .unwrap();
        let params = core.snapshot().node_inspector.unwrap().params;
        assert_eq!(params.crop_percent, 10);
        assert_eq!(params.scale_tenths, 15);

        // PANTALLA (1) has no editable controls but still exposes metadata.
        core.apply(UiCoreEvent::SelectNode(1)).unwrap();
        let inspector = core.snapshot().node_inspector.unwrap();
        assert!(inspector.controls.is_empty());
        assert_eq!(inspector.node, 1);
    }

    #[test]
    fn view_mode_switch_preserves_graph_selection_and_preset() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        core.apply(UiCoreEvent::SelectNode(4)).unwrap();
        core.apply(UiCoreEvent::ToggleNodeSelection(1)).unwrap();
        let graph_before = core.snapshot().graph;
        let selected_before = core.snapshot().selected_nodes;
        let primary_before = core.snapshot().selected_node;

        core.apply(UiCoreEvent::SetViewMode(ViewMode::Rapido))
            .unwrap();
        assert_eq!(core.snapshot().view_mode, ViewMode::Nodos);
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        let snapshot = core.snapshot();
        assert_eq!(snapshot.graph, graph_before);
        assert_eq!(snapshot.selected_nodes, selected_before);
        assert_eq!(snapshot.selected_node, primary_before);

        // Applying the preset from the fast tab still yields a valid graph.
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Rapido))
            .unwrap();
        core.apply(UiCoreEvent::ApplyGraphPreset).unwrap();
        let snapshot = core.snapshot();
        assert!(snapshot.graph_valid);
        assert_eq!(snapshot.selected_node, None);
        assert!(snapshot.selected_nodes.is_empty());
        assert!(snapshot.node_inspector.is_none());
        assert!(snapshot.graph_status.contains("local-mkv-1min"));
    }

    #[test]
    fn delete_selected_nodes_removes_nodes_and_cables() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        core.apply(UiCoreEvent::PaletteAdd(NodeKind::Widget(
            WidgetNodeKind::Chat,
        )))
        .unwrap();
        let id = core.snapshot().selected_node.expect("added chat");
        assert_eq!(core.snapshot().graph.nodes.len(), 7);
        core.apply(UiCoreEvent::DeleteSelectedNodes).unwrap();
        let snapshot = core.snapshot();
        assert_eq!(snapshot.graph.nodes.len(), 6);
        assert!(snapshot.graph.node(id).is_none());
        assert!(snapshot.selected_nodes.is_empty());
        assert!(snapshot.status.contains("eliminados"));
        assert!(snapshot.graph_valid);

        // Nothing selected is a no-op reported honestly.
        core.apply(UiCoreEvent::DeleteSelectedNodes).unwrap();
        assert_eq!(core.snapshot().status, "sin nodos seleccionados");
    }

    #[test]
    fn inspector_keyboard_events_edit_the_focused_field_of_the_selected_node() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        // Without focus, chars are ignored.
        core.apply(UiCoreEvent::SelectNode(5)).unwrap();
        core.apply(UiCoreEvent::InspectorChar('Z')).unwrap();
        assert_eq!(core.snapshot().node_inspector.unwrap().params.text, "");

        core.apply(UiCoreEvent::ToggleNodeTextFocus(5)).unwrap();
        assert!(core.snapshot().inspector_text_focus);
        core.apply(UiCoreEvent::InspectorChar('O')).unwrap();
        core.apply(UiCoreEvent::InspectorChar('L')).unwrap();
        core.apply(UiCoreEvent::InspectorChar('A')).unwrap();
        assert_eq!(core.snapshot().node_inspector.unwrap().params.text, "OLA");
        core.apply(UiCoreEvent::InspectorBackspace).unwrap();
        assert_eq!(core.snapshot().node_inspector.unwrap().params.text, "OL");
        core.apply(UiCoreEvent::BlurInspector).unwrap();
        assert!(!core.snapshot().inspector_text_focus);
        assert!(core.snapshot().status.contains("edicion terminada"));
        core.apply(UiCoreEvent::InspectorChar('X')).unwrap();
        assert_eq!(core.snapshot().node_inspector.unwrap().params.text, "OL");

        // Output nodes route the same keyboard events to `ingest`.
        core.apply(UiCoreEvent::SelectNode(4)).unwrap();
        core.apply(UiCoreEvent::ToggleNodeIngestFocus(4)).unwrap();
        core.apply(UiCoreEvent::InspectorChar('2')).unwrap();
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.ingest,
            "grabacion.mkv2"
        );
        core.apply(UiCoreEvent::InspectorBackspace).unwrap();
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.ingest,
            "grabacion.mkv"
        );
        // Non text-bearing nodes ignore inspector chars without error.
        core.apply(UiCoreEvent::SelectNode(1)).unwrap();
        core.apply(UiCoreEvent::ToggleNodeTextFocus(1)).unwrap();
        core.apply(UiCoreEvent::InspectorChar('Q')).unwrap();
        assert!(core.snapshot().graph_valid);
    }

    #[test]
    fn palette_categories_offer_deterministic_kinds() {
        for category in PaletteCategory::ALL {
            let kinds = category.kinds();
            assert!(!kinds.is_empty(), "{category:?} should expose kinds");
            for kind in kinds {
                let matches = match category {
                    PaletteCategory::Entrada => matches!(kind, NodeKind::Capture(_)),
                    PaletteCategory::Filtro => matches!(kind, NodeKind::Filter(_)),
                    PaletteCategory::Widget => matches!(kind, NodeKind::Widget(_)),
                    PaletteCategory::Salida => matches!(kind, NodeKind::Output(_)),
                };
                assert!(matches, "{category:?} offered {kind:?}");
            }
        }
        assert_eq!(PaletteCategory::Entrada.label_es(), "ENTRADA");
        assert_eq!(PaletteCategory::Filtro.label_es(), "FILTRO");
        assert_eq!(PaletteCategory::Widget.label_es(), "WIDGET");
        assert_eq!(PaletteCategory::Salida.label_es(), "SALIDA");
    }

    #[test]
    fn apply_graph_preset_by_name_switches_presets_and_rejects_unknown_names() {
        let mut core = UiCore::default();
        assert_eq!(core.snapshot().graph_presets.len(), 3);
        assert_eq!(
            core.snapshot().graph_presets,
            vec!["16:9-twitch", "dual-16x9-9x16", "local-mkv-1min"]
        );

        core.apply(UiCoreEvent::ApplyGraphPresetByName("16:9-twitch".into()))
            .unwrap();
        let snapshot = core.snapshot();
        assert!(snapshot.graph_valid);
        assert_eq!(snapshot.graph.nodes.len(), 5);
        assert!(snapshot
            .graph
            .node(4)
            .is_some_and(|node| node.kind == NodeKind::Output(OutputNodeKind::Twitch)));
        assert!(snapshot.graph_status.contains("16:9-twitch"));
        assert_eq!(snapshot.status, "grafo: preset 16:9-twitch aplicado");
        assert_eq!(snapshot.selected_node, None);
        assert!(snapshot.selected_nodes.is_empty());
        assert!(snapshot.node_inspector.is_none());
        // Preset edits remain isolated until an explicit CUT.
        assert_ne!(core.controller().graph(), &snapshot.graph);
        assert_eq!(core.controller().graph().nodes.len(), 6);
        core.apply(UiCoreEvent::StudioCut).unwrap();
        assert_eq!(core.controller().graph(), &snapshot.graph);
        assert_eq!(core.controller().graph().nodes.len(), 5);

        core.apply(UiCoreEvent::ApplyGraphPresetByName("dual-16x9-9x16".into()))
            .unwrap();
        let dual = core.snapshot();
        assert_eq!(dual.graph.nodes.len(), 6);
        assert!(dual.graph_status.contains("dual-16x9-9x16"));
        assert_eq!(core.controller().graph().nodes.len(), 5);
        core.apply(UiCoreEvent::StudioCut).unwrap();
        assert_eq!(core.controller().graph().nodes.len(), 6);

        // Unknown presets are rejected without touching the current graph.
        let before = core.snapshot().graph;
        core.apply(UiCoreEvent::ApplyGraphPresetByName("nope".into()))
            .unwrap();
        let snapshot = core.snapshot();
        assert!(snapshot.status.contains("preset rechazado"));
        assert!(snapshot.status.contains("nope"));
        assert_eq!(snapshot.graph, before);
        assert_eq!(snapshot.graph.nodes.len(), 6);

        // The one-click event still lands on local-mkv-1min.
        core.apply(UiCoreEvent::ApplyGraphPreset).unwrap();
        let local = core.snapshot();
        assert_eq!(local.graph.nodes.len(), 6);
        assert!(local.graph_status.contains("local-mkv-1min"));
        assert!(local
            .graph
            .node(4)
            .is_some_and(|node| node.kind == NodeKind::Output(OutputNodeKind::Mkv)));
    }

    #[test]
    fn inspector_rows_cover_every_node_kind() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        for category in PaletteCategory::ALL {
            for kind in category.kinds() {
                let id = core.palette_add(kind).unwrap();
                let inspector = core.snapshot().node_inspector.expect("inspector");
                assert_eq!(inspector.node, id);
                assert_eq!(inspector.kind, kind);
                assert_eq!(inspector.rows, inspector_rows(kind));
                assert!(!inspector.rows.is_empty(), "{kind:?} exposes rows");
                // Legacy compact controls stay a prefix of the full rows.
                let legacy = inspector_controls(kind);
                assert_eq!(&inspector.rows[..legacy.len()], &legacy[..]);
                for row in &inspector.rows {
                    assert!(
                        row.param_key().is_some() || *row == InspectorControl::Bypass,
                        "{row:?} must be backed by a real parameter"
                    );
                }
            }
        }
    }

    #[test]
    fn node_param_edit_is_atomic_and_keeps_frame_seq_or_metrics() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        core.apply(UiCoreEvent::SelectNode(4)).unwrap();
        let frames_before = core.controller().frame_seq();
        let steps_before = core.controller().graph_plan().clone();
        core.apply(UiCoreEvent::NodeParamStep {
            node: 4,
            control: InspectorControl::Bitrate,
            delta: 500,
        })
        .unwrap();
        core.apply(UiCoreEvent::NodeParamCycle {
            node: 4,
            control: InspectorControl::Codec,
        })
        .unwrap();
        let snapshot = core.snapshot();
        assert_eq!(
            snapshot.graph.node(4).unwrap().param("bitrate_kbps"),
            Some("6500")
        );
        assert_eq!(snapshot.graph.node(4).unwrap().param("codec"), Some("1"));
        assert!(snapshot.graph_valid);
        assert!(snapshot.graph_status.starts_with("GRAFO OK"));
        assert_eq!(core.controller().frame_seq(), frames_before);
        assert_ne!(core.controller().graph(), &snapshot.graph);
        core.apply(UiCoreEvent::StudioCut).unwrap();
        assert_eq!(core.controller().graph(), &snapshot.graph);
        assert_eq!(core.controller().frame_seq(), frames_before);
        // CUT keeps the same branch layout and frame sequence.
        assert_eq!(
            core.controller().graph_plan().active_order,
            steps_before.active_order
        );

        // Cutting a required wire leaves the local graph invalid; edits stay
        // local (mirrored) and report the failure honestly instead of lying.
        core.apply(UiCoreEvent::DisconnectPort {
            node: 1,
            port: 0,
            out: true,
        })
        .unwrap();
        assert!(!core.snapshot().graph_valid);
        core.apply(UiCoreEvent::NodeParamStep {
            node: 4,
            control: InspectorControl::Bitrate,
            delta: 500,
        })
        .unwrap();
        let broken = core.snapshot();
        assert_eq!(
            broken.graph.node(4).unwrap().param("bitrate_kbps"),
            Some("7000")
        );
        assert!(!broken.graph_valid);
        assert!(broken.graph_status.starts_with("GRAFO:"));
    }

    #[test]
    fn first_lut_inspector_edit_preserves_published_parameters() {
        let mut core = UiCore::default();
        let node = core
            .graph
            .add_node(NodeKind::Filter(FilterKind::Lut), 8, 8, Some(1))
            .unwrap();
        for (key, value) in [
            ("lut_file", "existing.cube"),
            ("lut_intensity", "40"),
            ("lut_tetrahedral", "false"),
            ("lut_order", "1"),
        ] {
            core.graph.set_node_param(node, key, value).unwrap();
        }
        assert!(!core.node_params.contains_key(&node));
        core.node_param_step(node, InspectorControl::LutIntensity, 5)
            .unwrap();
        let params = core.node_params.get(&node).unwrap();
        assert_eq!(params.lut_intensity, 45);
        assert_eq!(params.lut_file, "existing.cube");
        assert!(!params.lut_tetrahedral);
        assert_eq!(params.lut_order, 1);
    }

    #[test]
    fn invalid_node_param_edit_rolls_back() {
        let mut core = UiCore::default();
        assert!(core.node_crop_delta(999, 5).is_err());
        assert!(core.node_scale_delta(999, 5).is_err());
        assert!(core.node_gain_delta(999, 5).is_err());
        assert!(!core.snapshot().workspace.can_undo);
        assert!(!core.snapshot().workspace.preview_dirty);
        core.apply(UiCoreEvent::NodeParamStep {
            node: 999,
            control: InspectorControl::Bitrate,
            delta: 500,
        })
        .unwrap();
        assert_eq!(core.snapshot().status, "nodo no encontrado");
        assert!(!core.node_params.contains_key(&999));
        core.apply(UiCoreEvent::NodeParamToggle {
            node: 999,
            control: InspectorControl::Noise,
        })
        .unwrap();
        assert_eq!(core.snapshot().status, "nodo no encontrado");
        core.apply(UiCoreEvent::NodeParamTrigger {
            node: 999,
            control: InspectorControl::Preflight,
        })
        .unwrap();
        assert!(core.snapshot().graph_valid);
    }

    #[test]
    fn scene_crud_create_duplicate_rename_select() {
        let mut core = UiCore::default();
        assert_eq!(core.controller().profile().scenes.len(), 1);
        assert_eq!(core.controller().profile().scenes[0].name, "Main");
        core.apply(UiCoreEvent::CreateScene).unwrap();
        assert_eq!(core.controller().profile().scenes.len(), 2);
        let created = core.controller().profile().scenes[1].clone();
        assert_eq!(created.id, 2);
        assert_eq!(created.name, "ESCENA 2");
        core.apply(UiCoreEvent::DuplicateScene(1)).unwrap();
        let scenes = core.controller().profile().scenes.clone();
        assert_eq!(scenes.len(), 3);
        assert_eq!(scenes[2].id, 3);
        assert_eq!(scenes[2].name, "Main 2");
        core.apply(UiCoreEvent::BeginRenameScene(2)).unwrap();
        assert_eq!(
            core.snapshot().scene_rename.as_ref().map(|(id, _)| *id),
            Some(2)
        );
        for _ in 0.."ESCENA 2".len() {
            core.apply(UiCoreEvent::SceneRenameBackspace).unwrap();
        }
        for ch in "INTRO".chars() {
            core.apply(UiCoreEvent::SceneRenameChar(ch)).unwrap();
        }
        assert_eq!(
            core.snapshot()
                .scene_rename
                .as_ref()
                .map(|(_, text)| text.clone()),
            Some("INTRO".into())
        );
        core.apply(UiCoreEvent::SceneRenameCommit).unwrap();
        assert!(core.snapshot().scene_rename.is_none());
        assert_eq!(core.controller().profile().scenes[1].name, "INTRO");
        assert!(core.snapshot().status.contains("INTRO"));
        core.apply(UiCoreEvent::SelectScene(1)).unwrap();
        assert_eq!(core.controller().profile().active_scene, 1);
        // Renaming to blank is rejected honestly.
        core.apply(UiCoreEvent::BeginRenameScene(2)).unwrap();
        for _ in 0..8 {
            core.apply(UiCoreEvent::SceneRenameBackspace).unwrap();
        }
        core.apply(UiCoreEvent::SceneRenameCommit).unwrap();
        assert!(core.snapshot().scene_rename.is_none());
        assert!(core.snapshot().status.starts_with("escena rechazada"));
        assert_eq!(core.controller().profile().scenes[1].name, "INTRO");
    }

    #[test]
    fn layer_links_to_node_and_persists_in_layout_json() {
        let mut core = UiCore::default();
        let widget = core.add_widget(WidgetKind::Camera).unwrap();
        core.apply(UiCoreEvent::LinkLayerNode { widget, node: 4 })
            .unwrap();
        assert_eq!(core.snapshot().status, format!("capa {widget} -> nodo 4"));
        let saved = core.save_layout().unwrap();
        assert!(saved.contains("\"node\""));
        assert!(saved.contains("\"4\""));
        let mut reloaded = UiCore::default();
        reloaded.load_layout(&saved).unwrap();
        assert_eq!(
            reloaded
                .snapshot()
                .layout
                .widget(widget)
                .and_then(|item| item.config.settings.get("node"))
                .map(String::as_str),
            Some("4")
        );
        // Unknown nodes never bind; unknown widgets are rejected.
        core.apply(UiCoreEvent::LinkLayerNode { widget, node: 999 })
            .unwrap();
        assert_eq!(core.snapshot().status, "nodo no encontrado");
        assert_eq!(
            core.snapshot()
                .layout
                .widget(widget)
                .and_then(|item| item.config.settings.get("node"))
                .map(String::as_str),
            Some("4")
        );
        assert!(core
            .apply(UiCoreEvent::LinkLayerNode {
                widget: 999,
                node: 4
            })
            .is_err());
        core.apply(UiCoreEvent::UnlinkLayerNode(widget)).unwrap();
        assert!(core
            .snapshot()
            .layout
            .widget(widget)
            .is_some_and(|item| !item.config.settings.contains_key("node")));
        let unlinked = core.save_layout().unwrap();
        assert!(!unlinked.contains("\"node\""));
    }

    #[test]
    fn palette_add_input_filter_output_kinds() {
        let mut core = UiCore::default();
        let base = core.snapshot().graph.nodes.len();
        assert!(core.snapshot().graph_valid);
        // Self-contained kinds keep the DAG valid when added loose.
        let no_input = [
            NodeKind::Capture(CaptureNodeKind::WaylandPortal),
            NodeKind::Capture(CaptureNodeKind::AlsaAudio),
            NodeKind::Widget(WidgetNodeKind::Alert),
        ];
        for (index, kind) in no_input.into_iter().enumerate() {
            let id = core.palette_add(kind).unwrap();
            assert!(core.snapshot().graph.node(id).is_some(), "{kind:?} added");
            assert_eq!(core.snapshot().selected_node, Some(id));
            assert_eq!(core.snapshot().graph.nodes.len(), base + index + 1);
            assert!(core.snapshot().node_inspector.is_some());
            assert!(core.snapshot().graph_valid, "{kind:?} stays valid");
        }
        // Kinds with required inputs are added and selected; the honest DAG
        // status reports the missing wire until the user connects it.
        let wired = [
            NodeKind::Filter(FilterKind::ColorDitherNoise),
            NodeKind::Filter(FilterKind::AudioMix),
            NodeKind::Output(OutputNodeKind::Fmp4),
        ];
        for kind in wired {
            let id = core.palette_add(kind).unwrap();
            assert!(core.snapshot().graph.node(id).is_some(), "{kind:?} added");
            assert_eq!(core.snapshot().selected_node, Some(id));
            assert!(!core.snapshot().graph_valid);
            assert!(core.snapshot().graph_status.starts_with("GRAFO:"));
            assert!(core.snapshot().graph_status.contains("falta entrada"));
        }
    }

    #[test]
    fn node_param_cycle_toggle_and_trigger_routes() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SelectNode(4)).unwrap();
        for expected in [1u8, 2, 3, 4, 0] {
            core.apply(UiCoreEvent::NodeParamCycle {
                node: 4,
                control: InspectorControl::Codec,
            })
            .unwrap();
            let params = core.snapshot().node_inspector.unwrap().params;
            assert_eq!(params.codec, expected);
            assert_eq!(
                core.snapshot().graph.node(4).unwrap().param("codec"),
                Some(expected.to_string().as_str())
            );
        }
        // Bypass lives on the node flag, not on a parameter key.
        assert_eq!(InspectorControl::Bypass.param_key(), None);
        let filter = core.snapshot().graph.nodes.iter().find_map(|node| {
            matches!(node.kind, NodeKind::Filter(FilterKind::ColorDitherNoise)).then_some(node.id)
        });
        let filter = filter.expect("color filter in local preset");
        core.apply(UiCoreEvent::SelectNode(filter)).unwrap();
        assert!(!core.snapshot().graph.node(filter).unwrap().bypass);
        core.apply(UiCoreEvent::NodeParamToggle {
            node: filter,
            control: InspectorControl::Bypass,
        })
        .unwrap();
        assert!(core.snapshot().graph.node(filter).unwrap().bypass);
        assert!(core.snapshot().status.contains("BYPASS"));
        core.apply(UiCoreEvent::NodeParamToggle {
            node: filter,
            control: InspectorControl::Bypass,
        })
        .unwrap();
        assert!(!core.snapshot().graph.node(filter).unwrap().bypass);
        // Color filter toggles/cycles are backed by graph parameters.
        core.apply(UiCoreEvent::NodeParamCycle {
            node: filter,
            control: InspectorControl::Colorspace,
        })
        .unwrap();
        core.apply(UiCoreEvent::NodeParamToggle {
            node: filter,
            control: InspectorControl::Noise,
        })
        .unwrap();
        core.apply(UiCoreEvent::NodeParamStep {
            node: filter,
            control: InspectorControl::NoiseIntensity,
            delta: 10,
        })
        .unwrap();
        let params = core.snapshot().node_inspector.unwrap().params;
        assert_eq!(params.colorspace, 1);
        assert!(!params.noise);
        assert_eq!(params.noise_intensity, 40);
        assert_eq!(
            core.snapshot()
                .graph
                .node(filter)
                .unwrap()
                .param("colorspace"),
            Some("1")
        );
        // Mock trigger: off -> honest status, on -> publishes + counts.
        let widget_node = core
            .palette_add(NodeKind::Widget(WidgetNodeKind::Alert))
            .unwrap();
        core.apply(UiCoreEvent::NodeParamTrigger {
            node: widget_node,
            control: InspectorControl::MockTrigger,
        })
        .unwrap();
        assert!(core.snapshot().status.contains("MOCK OFF"));
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.mock_trigger,
            0
        );
        core.apply(UiCoreEvent::SetMock(true)).unwrap();
        core.apply(UiCoreEvent::NodeParamTrigger {
            node: widget_node,
            control: InspectorControl::MockTrigger,
        })
        .unwrap();
        let params = core.snapshot().node_inspector.unwrap().params;
        assert_eq!(params.mock_trigger, 1);
        assert!(core.snapshot().status.contains("evento mock publicado"));
        assert!(!core.snapshot().recent_events.is_empty());
        // Preflight never opens a network session.
        core.apply(UiCoreEvent::SelectNode(4)).unwrap();
        core.apply(UiCoreEvent::NodeParamTrigger {
            node: 4,
            control: InspectorControl::Preflight,
        })
        .unwrap();
        let status = core.snapshot().status;
        assert!(status.starts_with("PREFLIGHT LOCAL"));
        assert!(status.contains("destino OK"));
        assert!(core.snapshot().node_inspector.unwrap().params.preflight);
    }

    #[test]
    fn video_source_and_device_inspector_text_edits() {
        let mut core = UiCore::default();
        // Node 1 is the PANTALLA capture in the local preset.
        core.apply(UiCoreEvent::SelectNode(1)).unwrap();
        assert!(core
            .snapshot()
            .node_inspector
            .unwrap()
            .rows
            .contains(&InspectorControl::VideoSource));
        assert_eq!(
            core.snapshot().node_inspector.unwrap().controls,
            inspector_controls(NodeKind::Capture(CaptureNodeKind::WaylandPortal))
                .into_iter()
                .collect::<Vec<_>>()
        );
        core.apply(UiCoreEvent::NodeParamTextFocus {
            node: 1,
            control: InspectorControl::VideoSource,
        })
        .unwrap();
        assert!(core.snapshot().inspector_text_focus);
        assert_eq!(
            core.snapshot().inspector_focus_control,
            Some(InspectorControl::VideoSource)
        );
        // Non-text node kinds used to ignore chars; the focused row now owns them.
        for ch in "DP-2".chars() {
            core.apply(UiCoreEvent::InspectorChar(ch)).unwrap();
        }
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.source,
            "DP-2"
        );
        core.apply(UiCoreEvent::InspectorBackspace).unwrap();
        assert_eq!(core.snapshot().node_inspector.unwrap().params.source, "DP-");
        assert_eq!(
            core.snapshot().graph.node(1).unwrap().param("source"),
            Some("DP-")
        );
        core.apply(UiCoreEvent::BlurInspector).unwrap();
        assert!(!core.snapshot().inspector_text_focus);
        assert!(core.snapshot().inspector_focus_control.is_none());
        core.apply(UiCoreEvent::InspectorChar('X')).unwrap();
        assert_eq!(core.snapshot().node_inspector.unwrap().params.source, "DP-");

        // Audio device row on the MIC node (2).
        core.apply(UiCoreEvent::SelectNode(2)).unwrap();
        core.apply(UiCoreEvent::NodeParamTextFocus {
            node: 2,
            control: InspectorControl::Device,
        })
        .unwrap();
        for ch in "hw:1".chars() {
            core.apply(UiCoreEvent::InspectorChar(ch)).unwrap();
        }
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.device,
            "hw:1"
        );
        assert_eq!(
            core.snapshot().graph.node(2).unwrap().param("device"),
            Some("hw:1")
        );
        // Video width/height/fps/crop/scale/rotation rows all edit real params.
        core.apply(UiCoreEvent::SelectNode(1)).unwrap();
        core.apply(UiCoreEvent::NodeParamStep {
            node: 1,
            control: InspectorControl::Width,
            delta: 160,
        })
        .unwrap();
        core.apply(UiCoreEvent::NodeParamStep {
            node: 1,
            control: InspectorControl::Height,
            delta: 120,
        })
        .unwrap();
        core.apply(UiCoreEvent::NodeParamCycle {
            node: 1,
            control: InspectorControl::Rotation,
        })
        .unwrap();
        core.apply(UiCoreEvent::NodeParamStep {
            node: 1,
            control: InspectorControl::CropLeft,
            delta: 5,
        })
        .unwrap();
        let params = core.snapshot().node_inspector.unwrap().params;
        assert_eq!((params.width, params.height), (2080, 1200));
        assert_eq!(params.rotation, 90);
        assert_eq!(params.crop_left, 5);
        let node = core.snapshot().graph.node(1).unwrap().clone();
        assert_eq!(node.param("width"), Some("2080"));
        assert_eq!(node.param("height"), Some("1200"));
        assert_eq!(node.param("rotation"), Some("90"));
        assert_eq!(node.param("crop_left"), Some("5"));
    }

    #[test]
    fn master_bus_derives_level_and_solo_and_gain_clamp() {
        let mut core = UiCore::default();
        assert_eq!(AudioChannel::Mic.label_es(), "MIC");
        assert_eq!(AudioChannel::System.label_es(), "SISTEMA");
        assert_eq!(AudioChannel::Master.label_es(), "MASTER");
        assert!(!core.set_audio_level(AudioChannel::Master, 0.5));
        assert!(core.set_audio_level(AudioChannel::Mic, 0.8));
        assert!(!core.set_audio_level(AudioChannel::Mic, 0.8));
        // Non-finite and out-of-range levels clamp instead of poisoning state.
        assert!(core.set_audio_level(AudioChannel::Mic, f32::NAN));
        assert_eq!(core.snapshot().mic_level, 0.0);
        core.set_audio_level(AudioChannel::Mic, 0.8);
        core.set_audio_level(AudioChannel::System, 0.3);
        let snapshot = core.snapshot();
        assert!((snapshot.mic_level - 0.8).abs() < 1e-6);
        assert!((snapshot.system_level - 0.3).abs() < 1e-6);
        assert!((snapshot.master_level - 0.8).abs() < 1e-6);

        // Muting a channel removes it from the master mix.
        core.apply(UiCoreEvent::ToggleMute(AudioChannel::Mic))
            .unwrap();
        let snapshot = core.snapshot();
        assert_eq!(snapshot.mic_level, 0.0);
        assert!((snapshot.master_level - 0.3).abs() < 1e-6);
        core.apply(UiCoreEvent::ToggleMute(AudioChannel::Mic))
            .unwrap();

        // Solo isolates the selected channel and master_solo monitors the mix.
        core.apply(UiCoreEvent::ToggleSolo(AudioChannel::System))
            .unwrap();
        let snapshot = core.snapshot();
        assert!(snapshot.system_solo);
        assert_eq!(snapshot.mic_level, 0.0);
        assert!((snapshot.system_level - 0.3).abs() < 1e-6);
        assert!((snapshot.master_level - 0.3).abs() < 1e-6);
        core.apply(UiCoreEvent::ToggleSolo(AudioChannel::Master))
            .unwrap();
        let snapshot = core.snapshot();
        assert!(snapshot.master_solo);
        assert!((snapshot.mic_level - 0.8).abs() < 1e-6);
        assert!((snapshot.master_level - 0.8).abs() < 1e-6);

        // Master mute silences everything, including a soloed channel.
        core.apply(UiCoreEvent::ToggleMute(AudioChannel::Master))
            .unwrap();
        let snapshot = core.snapshot();
        assert!(snapshot.master_muted);
        assert_eq!(snapshot.mic_level, 0.0);
        assert_eq!(snapshot.system_level, 0.0);
        assert_eq!(snapshot.master_level, 0.0);

        // Gain faders clamp to -60..=12 dB.
        for _ in 0..40 {
            core.apply(UiCoreEvent::ChannelGainDelta {
                channel: AudioChannel::Master,
                delta: -3,
            })
            .unwrap();
        }
        assert_eq!(core.snapshot().master_gain_db, -60);
        for _ in 0..40 {
            core.apply(UiCoreEvent::ChannelGainDelta {
                channel: AudioChannel::Master,
                delta: 3,
            })
            .unwrap();
        }
        assert_eq!(core.snapshot().master_gain_db, 12);
        core.apply(UiCoreEvent::ChannelGainDelta {
            channel: AudioChannel::System,
            delta: 2,
        })
        .unwrap();
        assert_eq!(core.snapshot().system_gain_db, 2);
        assert_eq!(core.snapshot().mic_gain_db, 0);
    }

    #[test]
    fn system_telemetry_stores_rss_and_vram_samples() {
        let mut core = UiCore::default();
        assert_eq!(core.snapshot().rss_kb, None);
        assert_eq!(core.snapshot().vram_used_bytes, None);
        assert!(core.set_system_telemetry(Some(12_000), None, None));
        assert!(!core.set_system_telemetry(Some(12_000), None, None));
        assert!(core.set_system_telemetry(Some(13_000), Some(1), Some(2)));
        let snapshot = core.snapshot();
        assert_eq!(snapshot.rss_kb, Some(13_000));
        assert_eq!(snapshot.vram_used_bytes, Some(1));
        assert_eq!(snapshot.vram_total_bytes, Some(2));
    }

    #[test]
    fn recording_metrics_publish_live_samples_and_clear_on_stop() {
        let mut core = UiCore::default();
        assert!(!core.snapshot().recording_metrics.is_active());
        core.apply(UiCoreEvent::StartRecording).unwrap();
        let metrics = RecordingMetrics {
            fps: 29.8,
            bytes_written: 1_500_000,
            packets_dropped: 2,
            bitrate_bps: 6_000_000,
            encoder: "VAAPI",
        };
        assert!(core.set_recording_metrics(metrics));
        let snapshot = core.snapshot();
        assert!((snapshot.recording_metrics.fps - 29.8).abs() < 1e-3);
        assert_eq!(snapshot.recording_metrics.bytes_written, 1_500_000);
        assert_eq!(snapshot.recording_metrics.packets_dropped, 2);
        assert_eq!(snapshot.recording_metrics.bitrate_bps, 6_000_000);
        assert_eq!(snapshot.recording_metrics.encoder, "VAAPI");
        // Repeating the same sample does not force a repaint.
        assert!(!core.set_recording_metrics(metrics));
        // Non-finite fps is sanitized instead of poisoning the telemetry.
        let bogus = RecordingMetrics {
            fps: f32::NAN,
            bytes_written: 2_000_000,
            packets_dropped: 2,
            bitrate_bps: 6_000_000,
            encoder: "VAAPI",
        };
        assert!(core.set_recording_metrics(bogus));
        assert_eq!(core.snapshot().recording_metrics.fps, 0.0);
        // `report_bytes_written` never lowers the live counter.
        core.report_bytes_written(1_000_000);
        assert_eq!(core.snapshot().recording_metrics.bytes_written, 2_000_000);
        // Stopping clears live metrics and the next start resets counters.
        core.apply(UiCoreEvent::StopRecording).unwrap();
        assert!(!core.snapshot().recording_metrics.is_active());
        core.apply(UiCoreEvent::StartRecording).unwrap();
        assert_eq!(core.snapshot().recording_metrics.bytes_written, 0);
        core.report_recording_end("fin");
        assert!(!core.snapshot().recording_metrics.is_active());

        core.report_recording_end("fin");
        assert!(!core.snapshot().recording_metrics.is_active());
    }

    #[test]
    fn lut_and_chroma_key_inspector_controls_edit_and_commit_params() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        // Add a LUT filter from the palette and verify its live rows.
        let lut = core.palette_add(NodeKind::Filter(FilterKind::Lut)).unwrap();
        let inspector = core.snapshot().node_inspector.expect("inspector");
        assert_eq!(inspector.kind, NodeKind::Filter(FilterKind::Lut));
        assert!(inspector.rows.contains(&InspectorControl::LutFile));
        assert!(inspector.rows.contains(&InspectorControl::LutIntensity));
        assert!(inspector.rows.contains(&InspectorControl::LutTetra));
        assert_eq!(inspector.params.lut_intensity, 100);
        assert_eq!(inspector.params.lut_space_in, 1);
        assert_eq!(inspector.params.lut_space_out, 1);
        assert!(inspector.params.lut_tetrahedral);
        assert_eq!(inspector.params.transfer, 0);
        assert_eq!(transfer_label(0), "SDR");
        assert_eq!(transfer_label(1), "PQ");
        assert_eq!(transfer_label(2), "HLG");

        // Intensity step is clamped and mirrored on the node params.
        for _ in 0..5 {
            core.node_param_step(lut, InspectorControl::LutIntensity, -5)
                .unwrap();
        }
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.lut_intensity,
            75
        );
        assert_eq!(
            core.snapshot().graph.node_param(lut, "lut_intensity"),
            Some("75")
        );
        core.node_param_toggle(lut, InspectorControl::LutTetra)
            .unwrap();
        assert!(
            !core
                .snapshot()
                .node_inspector
                .unwrap()
                .params
                .lut_tetrahedral
        );
        assert_eq!(
            core.snapshot().graph.node_param(lut, "lut_tetrahedral"),
            Some("false")
        );
        core.node_param_cycle(lut, InspectorControl::LutSpaceIn)
            .unwrap();
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.lut_space_in,
            0
        );
        core.node_param_cycle(lut, InspectorControl::LutOrder)
            .unwrap();
        assert_eq!(core.snapshot().node_inspector.unwrap().params.lut_order, 1);
        // Text field: focus + typing + backspace commits the `.cube` path.
        core.node_param_text_focus(lut, InspectorControl::LutFile)
            .unwrap();
        for ch in "cine.cube".chars() {
            core.inspector_char(ch).unwrap();
        }
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.lut_file,
            "cine.cube"
        );
        core.inspector_backspace().unwrap();
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.lut_file,
            "cine.cub"
        );
        assert_eq!(
            core.snapshot().graph.node_param(lut, "lut_file"),
            Some("cine.cub")
        );
        core.blur_inspector();

        // Add a CHROMA KEY filter and edit colour + matte view.
        let key = core
            .palette_add(NodeKind::Filter(FilterKind::ChromaKey))
            .unwrap();
        let inspector = core.snapshot().node_inspector.expect("inspector");
        assert_eq!(inspector.kind, NodeKind::Filter(FilterKind::ChromaKey));
        assert_eq!(inspector.params.key_color, "#00B140");
        assert_eq!(inspector.params.key_similarity, 40);
        assert!(!inspector.params.key_mask_view);
        for row in [
            InspectorControl::KeyColor,
            InspectorControl::KeySimilarity,
            InspectorControl::KeySmoothness,
            InspectorControl::KeySpill,
            InspectorControl::KeyLumaPreserve,
            InspectorControl::KeyClipBlack,
            InspectorControl::KeyClipWhite,
            InspectorControl::KeyMaskView,
            InspectorControl::LumaKey,
            InspectorControl::LumaThreshold,
            InspectorControl::Bypass,
        ] {
            assert!(inspector.rows.contains(&row), "{row:?} missing");
        }
        core.node_param_step(key, InspectorControl::KeySimilarity, 5)
            .unwrap();
        assert_eq!(
            core.snapshot()
                .node_inspector
                .unwrap()
                .params
                .key_similarity,
            45
        );
        core.node_param_toggle(key, InspectorControl::KeyMaskView)
            .unwrap();
        assert_eq!(
            core.snapshot().graph.node_param(key, "key_mask_view"),
            Some("true")
        );
        core.node_param_toggle(key, InspectorControl::LumaKey)
            .unwrap();
        assert_eq!(
            core.snapshot().graph.node_param(key, "luma_key"),
            Some("true")
        );
        // Hex colour field only accepts `#` + hex digits.
        core.node_param_text_focus(key, InspectorControl::KeyColor)
            .unwrap();
        for _ in 0..7 {
            core.inspector_backspace().unwrap();
        }
        assert_eq!(core.snapshot().node_inspector.unwrap().params.key_color, "");
        for ch in "#00ff7fZZ".chars() {
            core.inspector_char(ch).unwrap();
        }
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.key_color,
            "#00ff7f"
        );
        assert_eq!(
            core.snapshot().graph.node_param(key, "key_color"),
            Some("#00ff7f")
        );
        core.blur_inspector();

        // COLOR/TRAMA exposes the transfer selector alongside the legacy rows.
        let rows = inspector_rows(NodeKind::Filter(FilterKind::ColorDitherNoise));
        assert!(rows.contains(&InspectorControl::Transfer));
        assert_eq!(
            inspector_controls(NodeKind::Filter(FilterKind::Lut)),
            Vec::new()
        );
        assert_eq!(
            inspector_controls(NodeKind::Filter(FilterKind::ChromaKey)),
            Vec::new()
        );
        assert!(PaletteCategory::Filtro
            .kinds()
            .contains(&NodeKind::Filter(FilterKind::Lut)));
        assert!(PaletteCategory::Filtro
            .kinds()
            .contains(&NodeKind::Filter(FilterKind::ChromaKey)));
    }

    #[test]
    fn palette_add_wires_lut_chroma_and_effect_onto_the_live_paths() {
        let mut core = UiCore::default();
        let lut = core.palette_add(NodeKind::Filter(FilterKind::Lut)).unwrap();
        let chroma = core
            .palette_add(NodeKind::Filter(FilterKind::ChromaKey))
            .unwrap();
        let effect = core
            .palette_add(NodeKind::Widget(WidgetNodeKind::Effect))
            .unwrap();
        let graph = core.preview_graph();
        assert!(graph.edges.iter().any(|edge| edge.to_node == lut));
        assert!(graph.edges.iter().any(|edge| edge.from_node == lut));
        assert!(graph.edges.iter().any(|edge| edge.to_node == chroma));
        assert!(graph.edges.iter().any(|edge| edge.from_node == chroma));
        assert_eq!(graph.node_param(effect, "shader"), Some("invert"));
        assert!(graph
            .edges
            .iter()
            .any(|edge| edge.from_node == effect && edge.to_port == 2));
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        assert!(plan.active_order.contains(&lut));
        assert!(plan.active_order.contains(&chroma));
        assert!(plan.active_order.contains(&effect));
    }
}
