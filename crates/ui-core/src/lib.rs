//! Platform-independent studio UI state built on `StudioController` and
//! `liucast-widget`. Native backends consume snapshots and never own media,
//! credentials, network sessions, or Blood runtime state.

use std::collections::BTreeMap;
use std::fmt;

use liucast_control::{ControlError, StudioController, StudioProfile, TelemetrySnapshot};
use liucast_core::{Rect, SceneId, Source, SourceKind};
use liucast_graph::{
    node_availability, CaptureNodeKind, FilterKind, Graph, NodeAvailability, NodeKind,
    NodeThumbnail, OutputNodeKind, WidgetNodeKind, GRAPH_MAX_X, GRAPH_MAX_Y, NODE_HEIGHT,
    NODE_WIDTH,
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
    pub pixels: Vec<u32>,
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

    /// Clears the buffer but keeps the allocated capacity.
    pub fn clear(&mut self) {
        self.source = PreviewSource::None;
        self.seq = 0;
        self.width = 0;
        self.height = 0;
        self.pixels.clear();
    }
}

/// Dual preview state: the 16:9 program monitor and the 9:16 auxiliary view.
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

/// Upper bound on the preview bitmap side to keep snapshots cheap to clone.
pub const PREVIEW_MAX_WIDTH: u32 = 320;
pub const PREVIEW_MAX_HEIGHT: u32 = 320;

/// Top-level studio view: the fast single-minute canvas or the node graph.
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
        match self {
            Self::Entrada => vec![
                NodeKind::Capture(CaptureNodeKind::WaylandPortal),
                NodeKind::Capture(CaptureNodeKind::PipeWire),
                NodeKind::Capture(CaptureNodeKind::DrmKms),
                NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
                NodeKind::Capture(CaptureNodeKind::AlsaAudio),
            ],
            Self::Filtro => vec![
                NodeKind::Filter(FilterKind::ColorDitherNoise),
                NodeKind::Filter(FilterKind::AudioMix),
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
        }
    }
}

/// Control shown by the contextual inspector for the selected node.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InspectorControl {
    Crop,
    Scale,
    Gain,
    Mute,
    Mock,
    Text,
    Ingest,
}

/// Control set a node kind exposes; only these rows are drawn in the inspector.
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
        NodeKind::Filter(FilterKind::ColorDitherNoise) | NodeKind::Capture(_) => Vec::new(),
    }
}

/// Snapshot of the contextual inspector: the selected node, its availability,
/// relevant controls and current parameter values.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NodeInspector {
    pub node: u64,
    pub title: String,
    pub kind_label: &'static str,
    pub availability: NodeAvailability,
    pub controls: Vec<InspectorControl>,
    pub params: NodeParams,
    /// Honest output state (`LOCAL`, `EN VIVO`, `CONTRATO`, `NO DISP.`) for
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

#[derive(Clone, Debug)]
pub struct UiCoreSnapshot {
    pub active_canvas: CanvasId,
    pub recording: bool,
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
    pub palette_results: Vec<NodeKind>,
    pub node_inspector: Option<NodeInspector>,
    pub inspector_text_focus: bool,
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
    bytes_written: u64,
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
    node_params: BTreeMap<u64, NodeParams>,
    inspector_text_focus: bool,
    preview: PreviewState,
    node_thumbnails: BTreeMap<u64, NodeThumbnail>,
}

impl UiCore {
    pub fn new(profile: StudioProfile) -> Result<Self, UiCoreError> {
        Self::with_canvases(profile, default_canvases())
    }

    pub fn with_canvases(
        profile: StudioProfile,
        canvases: Vec<CanvasSpec>,
    ) -> Result<Self, UiCoreError> {
        let active_canvas = canvases
            .first()
            .map(|canvas| canvas.id)
            .ok_or_else(|| UiCoreError::InvalidState("at least one canvas is required".into()))?;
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
            controller: StudioController::new(profile),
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
            bytes_written: 0,
            view_mode: ViewMode::Rapido,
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
            node_params: BTreeMap::new(),
            inspector_text_focus: false,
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
        UiCoreSnapshot {
            active_canvas: self.active_canvas,
            recording: self.recording,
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
            bytes_written,
            view_mode: self.view_mode,
            graph: self.graph.clone(),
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
            palette_results: self.palette_results(),
            node_inspector: self.build_inspector(),
            inspector_text_focus: self.inspector_text_focus,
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
            return Err(UiCoreError::InvalidState("canvas not found".into()));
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
        let mut pixels = pixels;
        std::mem::swap(&mut slot.pixels, &mut pixels);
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

    pub fn preview(&self) -> &PreviewState {
        &self.preview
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

    pub fn set_view_mode(&mut self, mode: ViewMode) {
        self.view_mode = mode;
        self.status = format!("vista: modo {}", mode.label_es());
    }

    /// Restores the one-click `local-mkv-1min` preset and revalidates it.
    pub fn apply_graph_preset(&mut self) {
        self.apply_graph_preset_by_name("local-mkv-1min");
    }

    /// Loads a built-in preset (`16:9-twitch`, `dual-16x9-9x16`,
    /// `local-mkv-1min`) by name. Unknown names are rejected without touching
    /// the current graph, and a valid swap keeps the controller streaming.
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
        self.marquee = None;
        self.node_params.clear();
        self.inspector_text_focus = false;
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
        self.status = format!(
            "nodo {id} {} | {} | {}",
            node.title,
            node.availability().label_es(),
            node.kind.label_es()
        );
        Ok(())
    }

    /// Rounds a graph coordinate to the 24px lattice when snapping is on.
    fn snap_axis(&self, value: i32, max: i32) -> i32 {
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
        match self.graph.connect(from_node, from_port, node, port) {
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

    /// Mirrors the UI-owned graph into `StudioController` so the branch plan
    /// and the node view never diverge.
    fn sync_graph_controller(&mut self) {
        if let Err(error) = self.controller.set_graph(self.graph.clone()) {
            self.graph_status = format!("GRAFO: {error}");
        }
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
        Ok(())
    }

    pub fn clear_node_selection(&mut self) {
        self.selected_nodes.clear();
        self.selected_node = None;
        self.inspector_text_focus = false;
    }

    /// Starts a marquee box (graph-local pixels) that selects nodes on release.
    pub fn begin_marquee(&mut self, x: i32, y: i32) {
        let x = x.clamp(0, GRAPH_MAX_X + NODE_WIDTH);
        let y = y.clamp(0, GRAPH_MAX_Y + NODE_HEIGHT);
        self.marquee = Some((x, y, x, y));
        self.inspector_text_focus = false;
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
        let count = self.palette_results().len();
        self.status = format!("paleta: {} | {count} nodos", category.label_es());
    }

    pub fn palette_char(&mut self, ch: char) {
        if self.palette_query.chars().count() < 24 && !ch.is_control() {
            self.palette_query.push(ch);
            self.palette_open = true;
        }
    }

    pub fn palette_backspace(&mut self) {
        self.palette_query.pop();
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
        self.selected_nodes = vec![id];
        self.selected_node = Some(id);
        self.inspector_text_focus = false;
        self.palette_open = false;
        self.revalidate_graph();
        self.sync_graph_controller();
        self.status = format!("nodo {id} {} anadido", kind.label_es());
        Ok(id)
    }

    fn refresh_node_status(&mut self, node: u64, detail: &str) {
        self.status = format!("nodo {node}: {detail}");
    }

    pub fn node_crop_delta(&mut self, node: u64, delta: i32) -> Result<(), UiCoreError> {
        let params = self.node_params.entry(node).or_default();
        let next = i32::from(params.crop_percent) + delta;
        params.crop_percent = u8::try_from(next.clamp(0, 100)).unwrap_or(0);
        let value = params.crop_percent;
        self.refresh_node_status(node, &format!("crop {value}%"));
        Ok(())
    }

    pub fn node_scale_delta(&mut self, node: u64, delta: i32) -> Result<(), UiCoreError> {
        let params = self.node_params.entry(node).or_default();
        let next = i32::from(params.scale_tenths) + delta;
        params.scale_tenths = u8::try_from(next.clamp(10, 40)).unwrap_or(10);
        let tenths = params.scale_tenths;
        self.refresh_node_status(node, &format!("escala {}.{}x", tenths / 10, tenths % 10));
        Ok(())
    }

    pub fn node_gain_delta(&mut self, node: u64, delta: i32) -> Result<(), UiCoreError> {
        let params = self.node_params.entry(node).or_default();
        let next = i32::from(params.gain_db) + delta;
        params.gain_db = i8::try_from(next.clamp(-60, 12)).unwrap_or(0);
        let gain = params.gain_db;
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
        self.refresh_node_status(node, &format!("mock {}", if flag { "ON" } else { "OFF" }));
        Ok(())
    }

    /// Toggles keyboard editing of the contextual inspector text/ingest field.
    pub fn toggle_inspector_text_focus(&mut self, node: u64) -> Result<(), UiCoreError> {
        if self.graph.node(node).is_none() {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        }
        self.inspector_text_focus = !self.inspector_text_focus;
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
        Ok(())
    }

    pub fn node_text_backspace(&mut self, node: u64) -> Result<(), UiCoreError> {
        if self.graph.node(node).is_none() {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        }
        if let Some(params) = self.node_params.get_mut(&node) {
            params.text.pop();
        }
        Ok(())
    }

    /// Editable parameters of a node, seeded with the node-kind defaults
    /// (e.g. the local output file name) so typing never starts from blank
    /// after the inspector showed the default value.
    fn node_params_entry(&mut self, node: u64) -> Option<&mut NodeParams> {
        let kind = self.graph.node(node)?.kind;
        let default_ingest = match kind {
            NodeKind::Output(kind) => Self::default_ingest_for(kind),
            _ => String::new(),
        };
        Some(self.node_params.entry(node).or_insert_with(|| NodeParams {
            ingest: default_ingest,
            ..NodeParams::default()
        }))
    }

    pub fn node_ingest_char(&mut self, node: u64, ch: char) -> Result<(), UiCoreError> {
        let Some(params) = self.node_params_entry(node) else {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        };
        if params.ingest.chars().count() < 80 && !ch.is_control() {
            params.ingest.push(ch);
        }
        Ok(())
    }

    pub fn node_ingest_backspace(&mut self, node: u64) -> Result<(), UiCoreError> {
        let Some(params) = self.node_params_entry(node) else {
            return Err(UiCoreError::InvalidState("nodo no encontrado".into()));
        };
        params.ingest.pop();
        Ok(())
    }

    /// Typed character for the focused inspector field (`TEXTO` -> `text`,
    /// `SALIDA` -> `ingest`). Ignored when no field is focused.
    pub fn inspector_char(&mut self, ch: char) -> Result<(), UiCoreError> {
        if !self.inspector_text_focus {
            return Ok(());
        }
        let Some(node) = self.selected_node else {
            return Ok(());
        };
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
        match self.graph.node(node).map(|item| item.kind) {
            Some(NodeKind::Widget(WidgetNodeKind::Text)) => self.node_text_backspace(node),
            Some(NodeKind::Output(_)) => self.node_ingest_backspace(node),
            _ => Ok(()),
        }
    }

    /// Leaves keyboard editing of the inspector field (ESC while focused).
    pub fn blur_inspector(&mut self) {
        if self.inspector_text_focus {
            self.inspector_text_focus = false;
            if let Some(node) = self.selected_node {
                self.status = format!("nodo {node}: edicion terminada");
            }
        }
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
        match kind {
            OutputNodeKind::Mkv | OutputNodeKind::Fmp4 => "LOCAL (EN VIVO)".into(),
            _ => match Self::module_for_output(kind) {
                Some(module) => {
                    let state = self
                        .module_state(module)
                        .map(UiModuleState::label_es)
                        .unwrap_or("NO DISP.");
                    let node_state = node_availability(NodeKind::Output(kind)).label_es();
                    if kind == OutputNodeKind::Whip || kind == OutputNodeKind::Rtmps {
                        format!("{node_state} | {state}")
                    } else {
                        node_state.to_string()
                    }
                }
                None => node_availability(NodeKind::Output(kind)).label_es().into(),
            },
        }
    }

    /// Contextual inspector for the primary selected node, or `None` when no
    /// node is selected.
    fn build_inspector(&self) -> Option<NodeInspector> {
        let node = self.graph.node(self.selected_node?)?;
        let controls = inspector_controls(node.kind);
        let mut params = self.node_params.get(&node.id).cloned().unwrap_or_default();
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
            title: node.title.clone(),
            kind_label: node.kind.label_es(),
            availability: node.availability(),
            controls,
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
        if state != Some(UiModuleState::Live) {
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
        self.enabled_modules
            .iter()
            .any(|kind| self.module_state(*kind) == Some(UiModuleState::Live))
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
        }
        let name = match channel {
            AudioChannel::Mic => "MIC",
            AudioChannel::System => "SISTEMA",
        };
        self.status = format!("{} {}", name, if muted { "silenciado" } else { "activo" });
    }

    pub fn toggle_mute(&mut self, channel: AudioChannel) {
        let muted = match channel {
            AudioChannel::Mic => self.mic_muted,
            AudioChannel::System => self.system_muted,
        };
        self.set_mute(channel, !muted);
    }

    /// Asks the host to start external outputs; the host reports back whether
    /// keys existed and the network connection succeeded.
    pub fn request_emit(&mut self) -> Result<UiCoreCommand, UiCoreError> {
        if !self.can_emit() {
            return Err(UiCoreError::InvalidState(
                "sin salidas EN VIVO activadas".into(),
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

    pub fn save_layout(&self) -> Result<String, UiCoreError> {
        Ok(self.canvas.save_json()?)
    }

    /// Replaces the in-memory widget layout with a saved JSON layout and
    /// re-registers one controller source per widget so drag/resize keep
    /// working on reloaded designs.
    pub fn load_layout(&mut self, text: &str) -> Result<(), UiCoreError> {
        let canvas = WidgetCanvas::load_json(self.canvases.clone(), text)?;
        self.next_widget_id = canvas
            .layout()
            .widgets
            .iter()
            .map(|widget| widget.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        self.selected_widget = None;
        let active = self.active_canvas_spec()?.clone();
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
        self.status = status.into();
    }

    /// Stores the final byte count reported by the recorder.
    pub fn report_bytes_written(&mut self, bytes: u64) {
        self.bytes_written = bytes;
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
            return Err(UiCoreError::InvalidState("canvas not found".into()));
        }
        self.active_canvas = id;
        Ok(())
    }

    pub fn add_widget(&mut self, kind: WidgetKind) -> Result<u64, UiCoreError> {
        let id = self.next_widget_id;
        self.next_widget_id = self
            .next_widget_id
            .checked_add(1)
            .ok_or_else(|| UiCoreError::InvalidState("widget ID space exhausted".into()))?;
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
            .ok_or_else(|| UiCoreError::InvalidState("active canvas not found".into()))?;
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
            .ok_or_else(|| UiCoreError::InvalidState("dragged placement not found".into()))?;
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
        match event {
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
            UiCoreEvent::SelectNode(id) => self.select_node(id)?,
            UiCoreEvent::MoveNode { node, x, y } => self.move_node(node, x, y)?,
            UiCoreEvent::ToggleSubgraph(id) => self.toggle_subgraph(id)?,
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
        }
        Ok(None)
    }

    fn active_canvas_spec(&self) -> Result<&CanvasSpec, UiCoreError> {
        self.canvases
            .iter()
            .find(|canvas| canvas.id == self.active_canvas)
            .ok_or_else(|| UiCoreError::InvalidState("active canvas not found".into()))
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
        assert_eq!(UiModuleState::Live.label_es(), "EN VIVO");
        assert_eq!(UiModuleState::Contract.label_es(), "CONTRATO");
        assert_eq!(UiModuleState::Unavailable.label_es(), "NO DISP.");
    }

    #[test]
    fn view_mode_graph_preset_links_and_nodes_work_offline() {
        let mut core = UiCore::default();
        let snapshot = core.snapshot();
        assert_eq!(snapshot.view_mode, ViewMode::Rapido);
        assert!(snapshot.graph_valid);
        assert_eq!(snapshot.graph.nodes.len(), 6);
        assert_eq!(snapshot.bitrate_bps, 0);
        assert_eq!(ViewMode::Rapido.toggled(), ViewMode::Nodos);

        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        assert_eq!(core.snapshot().view_mode, ViewMode::Nodos);
        core.apply(UiCoreEvent::SelectNode(4)).unwrap();
        assert_eq!(core.snapshot().selected_node, Some(4));
        assert!(core.snapshot().status.contains("EN VIVO"));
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
        assert!(core.controller().graph().node(6).unwrap().muted);

        // [B] on the video filter resolves the output wires upstream.
        core.apply(UiCoreEvent::ToggleNodeBypass(3)).unwrap();
        assert!(core.snapshot().graph.node(3).unwrap().bypass);
        assert_eq!(core.snapshot().status, "BYPASS nodo 3 ON");
        assert!(core.snapshot().graph_valid);
        assert!(core.controller().graph().node(3).unwrap().bypass);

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
        assert_eq!(core.controller().graph().node(1).unwrap().x, 48);
        assert_eq!(core.controller().graph().node(3).unwrap().x, 168);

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
        assert_eq!(core.snapshot().palette_results.len(), 5);

        core.apply(UiCoreEvent::SetPaletteCategory(PaletteCategory::Widget))
            .unwrap();
        assert_eq!(core.snapshot().palette_results.len(), 7);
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
        assert_eq!(inspector.state_label.as_deref(), Some("LOCAL (EN VIVO)"));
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
        assert_eq!(core.snapshot().view_mode, ViewMode::Rapido);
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
        // The controller owns the same swapped graph (hot-swap, no restart).
        assert_eq!(core.controller().graph(), &snapshot.graph);
        assert_eq!(core.controller().graph().nodes.len(), 5);

        core.apply(UiCoreEvent::ApplyGraphPresetByName("dual-16x9-9x16".into()))
            .unwrap();
        let dual = core.snapshot();
        assert_eq!(dual.graph.nodes.len(), 6);
        assert!(dual.graph_status.contains("dual-16x9-9x16"));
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
}
