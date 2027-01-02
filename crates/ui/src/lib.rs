//! Platform-independent UI contracts and a deterministic headless backend.
//!
//! Native windows are intentionally not linked here. A platform backend can
//! implement [`UiBackend`] without changing application state, commands, or
//! tests. [`NativeBackend`] provides minimal X11/Win32 windows with an explicit
//! headless fallback and never links GTK or another UI toolkit.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;

use liucast_core::{Rect, Scene, SceneId, SourceId};
use liucast_graph::{Graph, NodeAvailability, NodeKind, NodeThumbnail};
pub use liucast_ui_core::ViewMode;
use liucast_ui_core::{
    AudioChannel, ChromeState, ConfigAction, ConfigState, InspectorControl, LeftTab, NodeInspector,
    OutputDraft, PaletteCategory, PreviewState, RecentEvent, RecordingMetrics, UiCore,
    UiModuleKind, UiModuleStatus,
};
use liucast_widget::{CanvasSpec, WidgetKind, WidgetLayout};

mod native;
pub use native::design::{
    initial_state as blood_design_initial_state, transition as blood_design_transition,
};
pub use native::raster_widget_panel;
pub use native::{NativeBackend, NativeBackendKind};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UiError {
    Native(String),
    Unsupported(&'static str),
    InvalidState(&'static str),
}

impl fmt::Display for UiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Native(message) => write!(f, "UI Blood: {message}"),
            Self::Unsupported(feature) => write!(f, "backend de UI no soportado: {feature}"),
            Self::InvalidState(message) => write!(f, "estado de UI invalido: {message}"),
        }
    }
}

impl std::error::Error for UiError {}

#[derive(Clone, Debug, PartialEq)]
pub enum UiEvent {
    DesignAction {
        action: u32,
        x: u32,
        y: u32,
        size: [u32; 2],
    },
    StudioCut,
    StudioControl(liucast_ui_core::StudioControl),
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
    StartRecording,
    StopRecording,
    SelectScene(SceneId),
    MoveSource {
        source: SourceId,
        x: f64,
        y: f64,
    },
    ResizeSource {
        source: SourceId,
        width: f64,
        height: f64,
    },
    SetSourceVisible {
        source: SourceId,
        visible: bool,
    },
    SaveLayout,
    Quit,
    // Events emitted by the interactive native backends.
    SelectCanvas(u64),
    ToggleDither,
    ToggleNoise,
    ToggleMock,
    AddWidget(WidgetKind),
    SelectModule(UiModuleKind),
    SelectWidget(u64),
    Emit,
    StopEmit,
    SelectLeftTab(LeftTab),
    OpenConfigWidget(u64),
    OpenConfigModule(UiModuleKind),
    Config(ConfigAction),
    CloseConfig,
    ToggleModule(UiModuleKind),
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
    // Node-graph view (mode Nodos).
    SetViewMode(ViewMode),
    ApplyGraphPreset,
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
    // Node palette (category/search/add).
    TogglePalette,
    SetPaletteCategory(PaletteCategory),
    PaletteChar(char),
    PaletteBackspace,
    PalettePrev,
    PaletteNext,
    PaletteAddSelected,
    PaletteAdd(NodeKind),
    // Contextual inspector edits.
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
    ToggleNodeIngestFocus(u64),
    NodeTextChar {
        node: u64,
        ch: char,
    },
    NodeTextBackspace(u64),
    NodeIngestChar {
        node: u64,
        ch: char,
    },
    NodeIngestBackspace(u64),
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
    // Extended contextual inspector rows.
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
    // Layer <-> graph node binding.
    LinkLayerNode {
        widget: u64,
        node: u64,
    },
    UnlinkLayerNode(u64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiCommand {
    BeginRecording,
    FinishRecording,
    PersistLayout,
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LutEditorView {
    pub node: u64,
    pub path: String,
    pub error: Option<String>,
    pub loading: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OAuthConfigView {
    pub client_ids: [String; 2],
    pub selected: usize,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OAuthView {
    pub twitch_ready: bool,
    pub youtube_ready: bool,
    pub busy: bool,
    pub twitch_validated: bool,
    pub youtube_validated: bool,
    pub forget_youtube: bool,
    pub configuration: Option<OAuthConfigView>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StreamKeyTarget {
    Twitch,
    YouTube,
    Generic,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StreamKeyView {
    pub target: StreamKeyTarget,
    pub characters: usize,
    pub busy: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UiSnapshot {
    pub design_state: Option<[u32; 8]>,
    pub design_lut_editor: Option<LutEditorView>,
    pub design_oauth: OAuthView,
    pub design_stream_keys: Option<StreamKeyView>,
    pub workspace: liucast_ui_core::StudioWorkspace,
    pub target_os: String,
    pub target_arch: String,
    pub scenes: Vec<Scene>,
    pub active_scene: SceneId,
    pub recording: bool,
    pub bytes_written: u64,
    /// Live recording telemetry (`FPS`, `BITRATE`, `DROPS`, `BYTES`, `ENC`)
    /// published by the local pipeline; zero fields mean "not reported yet".
    pub recording_metrics: RecordingMetrics,
    pub status: String,
    pub chrome: ChromeState,
    pub active_canvas: u64,
    pub mock_enabled: bool,
    pub modules: Vec<UiModuleStatus>,
    pub layout: WidgetLayout,
    pub canvases: Vec<CanvasSpec>,
    pub selected_widget: Option<u64>,
    pub streaming: bool,
    pub active_outputs: usize,
    pub packets_dropped: u64,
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
    pub mic_level: f32,
    pub system_level: f32,
    pub master_level: f32,
    pub rss_kb: Option<u64>,
    pub vram_used_bytes: Option<u64>,
    pub vram_total_bytes: Option<u64>,
    pub encoder_backend: Option<String>,
    pub view_mode: ViewMode,
    pub graph: Graph,
    pub graph_availability: BTreeMap<u64, NodeAvailability>,
    pub selected_node: Option<u64>,
    pub graph_valid: bool,
    pub graph_status: String,
    pub bitrate_bps: u64,
    pub cpu_load_percent: Option<f32>,
    pub link_source: Option<(u64, u8, bool)>,
    /// Selection set of the node view (Ctrl/Shift+click and marquee).
    pub selected_nodes: Vec<u64>,
    /// Active marquee box in graph-local pixels `(x0, y0, x1, y1)`.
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
    /// Control owning the keyboard for an extended inspector text row.
    pub inspector_focus_control: Option<InspectorControl>,
    /// Target frame rate of the active canvas (used by the compact telemetry
    /// line while recording; zero means unknown).
    pub target_fps: u32,
    /// Recent live platform events (chat/alerts/donations) for widget previews.
    pub recent_events: Vec<RecentEvent>,
    /// Last frame per monitor (16:9 / 9:16) for the live preview widgets.
    pub preview: PreviewState,
    /// Cached per-node thumbnails published by the pipeline.
    pub node_thumbnails: Vec<(u64, NodeThumbnail)>,
}

impl UiSnapshot {
    pub fn from_core(core: &UiCore) -> Self {
        let snapshot = core.snapshot();
        let profile = core.controller().profile();
        let packets_dropped = snapshot
            .telemetry
            .outputs
            .iter()
            .map(|output| output.packets_dropped)
            .sum();
        let streaming = snapshot.telemetry.streaming;
        let active_outputs = if streaming {
            snapshot
                .telemetry
                .outputs
                .iter()
                .filter(|output| output.connected)
                .count()
        } else {
            0
        };
        let encoder_backend = snapshot
            .telemetry
            .encoder
            .as_ref()
            .map(|encoder| encoder.backend.name().to_string());
        let active_spec = snapshot
            .canvases
            .iter()
            .find(|canvas| canvas.id == snapshot.active_canvas);
        let target_fps = active_spec
            .and_then(|spec| {
                profile
                    .outputs
                    .iter()
                    .find(|output| {
                        output.canvas.width == spec.width && output.canvas.height == spec.height
                    })
                    .map(|output| output.canvas.fps)
            })
            .unwrap_or(profile.video.frame_rate.numerator);
        Self {
            design_state: None,
            design_lut_editor: None,
            design_oauth: OAuthView::default(),
            design_stream_keys: None,
            workspace: snapshot.workspace,
            target_os: std::env::consts::OS.into(),
            target_arch: std::env::consts::ARCH.into(),
            scenes: profile.scenes.clone(),
            active_scene: profile.active_scene,
            recording: snapshot.recording,
            bytes_written: snapshot.bytes_written,
            recording_metrics: snapshot.recording_metrics,
            status: snapshot.status,
            chrome: snapshot.chrome,
            active_canvas: snapshot.active_canvas,
            mock_enabled: snapshot.mock_enabled,
            modules: snapshot.modules,
            layout: snapshot.layout,
            canvases: snapshot.canvases,
            selected_widget: snapshot.selected_widget,
            streaming,
            active_outputs,
            packets_dropped,
            left_tab: snapshot.left_tab,
            config: snapshot.config,
            enabled_modules: snapshot.enabled_modules,
            output_drafts: snapshot.output_drafts,
            hardware_status: snapshot.hardware_status,
            mic_muted: snapshot.mic_muted,
            system_muted: snapshot.system_muted,
            master_muted: snapshot.master_muted,
            mic_solo: snapshot.mic_solo,
            system_solo: snapshot.system_solo,
            master_solo: snapshot.master_solo,
            mic_gain_db: snapshot.mic_gain_db,
            system_gain_db: snapshot.system_gain_db,
            master_gain_db: snapshot.master_gain_db,
            mic_level: snapshot.mic_level,
            system_level: snapshot.system_level,
            master_level: snapshot.master_level,
            rss_kb: snapshot.rss_kb,
            vram_used_bytes: snapshot.vram_used_bytes,
            vram_total_bytes: snapshot.vram_total_bytes,
            encoder_backend,
            view_mode: snapshot.view_mode,
            graph_availability: snapshot
                .graph
                .nodes
                .iter()
                .map(|node| (node.id, core.controller().node_availability(node.kind)))
                .collect(),
            graph: snapshot.graph,
            selected_node: snapshot.selected_node,
            graph_valid: snapshot.graph_valid,
            graph_status: snapshot.graph_status,
            bitrate_bps: snapshot.bitrate_bps,
            cpu_load_percent: liucast_sys::cpu_load_percent(),
            link_source: snapshot.link_source,
            selected_nodes: snapshot.selected_nodes,
            marquee: snapshot.marquee,
            snap_enabled: snapshot.snap_enabled,
            palette_open: snapshot.palette_open,
            palette_category: snapshot.palette_category,
            palette_query: snapshot.palette_query,
            palette_selected: snapshot.palette_selected,
            palette_results: snapshot.palette_results,
            node_inspector: snapshot.node_inspector,
            inspector_text_focus: snapshot.inspector_text_focus,
            scene_rename: snapshot.scene_rename,
            inspector_focus_control: snapshot.inspector_focus_control,
            target_fps,
            recent_events: snapshot.recent_events,
            preview: snapshot.preview,
            node_thumbnails: snapshot.node_thumbnails,
        }
    }

    pub fn active_scene(&self) -> Option<&Scene> {
        self.scenes
            .iter()
            .find(|scene| scene.id == self.active_scene)
    }

    pub fn active_scene_mut(&mut self) -> Option<&mut Scene> {
        self.scenes
            .iter_mut()
            .find(|scene| scene.id == self.active_scene)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UiModel {
    pub scenes: Vec<Scene>,
    pub active_scene: SceneId,
    pub recording: bool,
    pub bytes_written: u64,
    pub status: String,
}

impl UiModel {
    pub fn new(scenes: Vec<Scene>, active_scene: SceneId) -> Result<Self, UiError> {
        if !scenes.iter().any(|scene| scene.id == active_scene) {
            return Err(UiError::InvalidState("la escena activa no existe"));
        }
        Ok(Self {
            scenes,
            active_scene,
            recording: false,
            bytes_written: 0,
            status: "listo".into(),
        })
    }

    pub fn apply(&mut self, event: UiEvent) -> Result<Option<UiCommand>, UiError> {
        match event {
            UiEvent::StartRecording => {
                if self.recording {
                    return Err(UiError::InvalidState("la grabacion ya esta activa"));
                }
                self.recording = true;
                self.bytes_written = 0;
                self.status = "grabando".into();
                Ok(Some(UiCommand::BeginRecording))
            }
            UiEvent::StopRecording => {
                if !self.recording {
                    return Err(UiError::InvalidState("la grabacion no esta activa"));
                }
                self.recording = false;
                self.status = "detenido".into();
                Ok(Some(UiCommand::FinishRecording))
            }
            UiEvent::SelectScene(id) => {
                if !self.scenes.iter().any(|scene| scene.id == id) {
                    return Err(UiError::InvalidState("la escena seleccionada no existe"));
                }
                self.active_scene = id;
                Ok(None)
            }
            UiEvent::MoveSource { source, x, y } => {
                if !x.is_finite() || !y.is_finite() {
                    return Err(UiError::InvalidState(
                        "la posicion de la fuente debe ser finita",
                    ));
                }
                let item = self.source_mut(source)?;
                item.rect.x = x;
                item.rect.y = y;
                Ok(None)
            }
            UiEvent::ResizeSource {
                source,
                width,
                height,
            } => {
                if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
                    return Err(UiError::InvalidState(
                        "el tamano de la fuente debe ser positivo",
                    ));
                }
                let item = self.source_mut(source)?;
                item.rect.width = width;
                item.rect.height = height;
                Ok(None)
            }
            UiEvent::SetSourceVisible { source, visible } => {
                self.source_mut(source)?.visible = visible;
                Ok(None)
            }
            UiEvent::SaveLayout => Ok(Some(UiCommand::PersistLayout)),
            UiEvent::Quit => Ok(Some(UiCommand::Close)),
            // Editing events belong to the `UiCore` studio state, not to this
            // lightweight scene model.
            UiEvent::StudioCut
            | UiEvent::StudioControl(_)
            | UiEvent::StudioFade
            | UiEvent::UndoGraph
            | UiEvent::RedoGraph
            | UiEvent::SetGraphViewport { .. }
            | UiEvent::SetStudioPanels { .. }
            | UiEvent::SetStudioSidebar { .. }
            | UiEvent::ShowStudioSetup(_)
            | UiEvent::DesignAction { .. }
            | UiEvent::SelectCanvas(_)
            | UiEvent::ToggleDither
            | UiEvent::ToggleNoise
            | UiEvent::ToggleMock
            | UiEvent::AddWidget(_)
            | UiEvent::SelectModule(_)
            | UiEvent::SelectWidget(_)
            | UiEvent::BeginDrag { .. }
            | UiEvent::DragTo { .. }
            | UiEvent::EndDrag
            | UiEvent::ResizeWidget { .. }
            | UiEvent::Emit
            | UiEvent::StopEmit
            | UiEvent::SelectLeftTab(_)
            | UiEvent::OpenConfigWidget(_)
            | UiEvent::OpenConfigModule(_)
            | UiEvent::Config(_)
            | UiEvent::CloseConfig
            | UiEvent::ToggleModule(_)
            | UiEvent::LayerUp(_)
            | UiEvent::LayerDown(_)
            | UiEvent::LayerToggleVisible(_)
            | UiEvent::LayerToggleLock(_)
            | UiEvent::ToggleMute(_)
            | UiEvent::ToggleSolo(_)
            | UiEvent::ChannelGainDelta { .. }
            | UiEvent::SetViewMode(_)
            | UiEvent::ApplyGraphPreset
            | UiEvent::SelectNode(_)
            | UiEvent::MoveNode { .. }
            | UiEvent::ToggleSubgraph(_)
            | UiEvent::GroupSelectedNodes
            | UiEvent::BeginLink { .. }
            | UiEvent::CompleteLink { .. }
            | UiEvent::CancelLink
            | UiEvent::ToggleNodeBypass(_)
            | UiEvent::ToggleNodeMute(_)
            | UiEvent::ToggleNodeSolo(_)
            | UiEvent::ToggleNodeSelection(_)
            | UiEvent::ClearNodeSelection
            | UiEvent::BeginMarquee { .. }
            | UiEvent::UpdateMarquee { .. }
            | UiEvent::EndMarquee
            | UiEvent::MoveNodes(_)
            | UiEvent::BeginNodeDrag(_)
            | UiEvent::UpdateNodeDrag { .. }
            | UiEvent::EndNodeDrag { .. }
            | UiEvent::DeleteSelectedNodes
            | UiEvent::DisconnectNode(_)
            | UiEvent::DisconnectPort { .. }
            | UiEvent::ToggleSnapGrid
            | UiEvent::TogglePalette
            | UiEvent::SetPaletteCategory(_)
            | UiEvent::PaletteChar(_)
            | UiEvent::PaletteBackspace
            | UiEvent::PalettePrev
            | UiEvent::PaletteNext
            | UiEvent::PaletteAddSelected
            | UiEvent::PaletteAdd(_)
            | UiEvent::NodeCropDelta { .. }
            | UiEvent::NodeScaleDelta { .. }
            | UiEvent::NodeGainDelta { .. }
            | UiEvent::ToggleNodeParamMute(_)
            | UiEvent::ToggleNodeMock(_)
            | UiEvent::ToggleNodeTextFocus(_)
            | UiEvent::ToggleNodeIngestFocus(_)
            | UiEvent::NodeTextChar { .. }
            | UiEvent::NodeTextBackspace(_)
            | UiEvent::NodeIngestChar { .. }
            | UiEvent::NodeIngestBackspace(_)
            | UiEvent::InspectorChar(_)
            | UiEvent::InspectorBackspace
            | UiEvent::BlurInspector
            | UiEvent::CreateScene
            | UiEvent::DuplicateScene(_)
            | UiEvent::BeginRenameScene(_)
            | UiEvent::SceneRenameChar(_)
            | UiEvent::SceneRenameBackspace
            | UiEvent::SceneRenameCommit
            | UiEvent::NodeParamStep { .. }
            | UiEvent::NodeParamToggle { .. }
            | UiEvent::NodeParamCycle { .. }
            | UiEvent::NodeParamTextFocus { .. }
            | UiEvent::NodeParamTrigger { .. }
            | UiEvent::LinkLayerNode { .. }
            | UiEvent::UnlinkLayerNode(_) => Ok(None),
        }
    }

    pub fn snap_active_source(
        &mut self,
        source: SourceId,
        canvas: Rect,
        threshold: f64,
    ) -> Result<(), UiError> {
        if !self
            .scenes
            .iter()
            .any(|scene| scene.id == self.active_scene)
        {
            return Err(UiError::InvalidState("la escena activa no existe"));
        }
        let item = self.source_mut(source)?;
        item.rect = item.rect.snap(canvas, threshold).clamp_to(canvas);
        Ok(())
    }

    pub fn snapshot(&self, target_os: &str, target_arch: &str) -> UiSnapshot {
        UiSnapshot {
            design_state: None,
            design_lut_editor: None,
            design_oauth: OAuthView::default(),
            design_stream_keys: None,
            workspace: liucast_ui_core::StudioWorkspace::default(),
            target_os: target_os.into(),
            target_arch: target_arch.into(),
            scenes: self.scenes.clone(),
            active_scene: self.active_scene,
            recording: self.recording,
            bytes_written: self.bytes_written,
            recording_metrics: RecordingMetrics::default(),
            status: self.status.clone(),
            chrome: ChromeState::default(),
            active_canvas: 1,
            mock_enabled: false,
            modules: Vec::new(),
            layout: WidgetLayout::new(),
            canvases: Vec::new(),
            selected_widget: None,
            streaming: false,
            active_outputs: 0,
            packets_dropped: 0,
            left_tab: LeftTab::Add,
            config: None,
            enabled_modules: Vec::new(),
            output_drafts: Vec::new(),
            hardware_status: String::new(),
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
            master_level: 0.0,
            rss_kb: None,
            vram_used_bytes: None,
            vram_total_bytes: None,
            encoder_backend: None,
            view_mode: ViewMode::Rapido,
            graph: Graph::default(),
            graph_availability: BTreeMap::new(),
            selected_node: None,
            graph_valid: true,
            graph_status: String::new(),
            bitrate_bps: 0,
            cpu_load_percent: None,
            link_source: None,
            selected_nodes: Vec::new(),
            marquee: None,
            snap_enabled: false,
            palette_open: false,
            palette_category: PaletteCategory::Entrada,
            palette_query: String::new(),
            palette_selected: 0,
            palette_results: Vec::new(),
            node_inspector: None,
            inspector_text_focus: false,
            scene_rename: None,
            inspector_focus_control: None,
            target_fps: 0,
            recent_events: Vec::new(),
            preview: PreviewState::default(),
            node_thumbnails: Vec::new(),
        }
    }

    fn source_mut(&mut self, source: SourceId) -> Result<&mut liucast_core::Source, UiError> {
        self.scenes
            .iter_mut()
            .find(|scene| scene.id == self.active_scene)
            .and_then(|scene| scene.source_mut(source))
            .ok_or(UiError::InvalidState(
                "la fuente no existe en la escena activa",
            ))
    }
}

pub trait UiBackend {
    fn poll_event(&mut self) -> Result<Option<UiEvent>, UiError>;
    fn present(&mut self, snapshot: &UiSnapshot) -> Result<(), UiError>;
}

#[derive(Default)]
pub struct HeadlessBackend {
    events: VecDeque<UiEvent>,
    presented: Vec<UiSnapshot>,
}

impl HeadlessBackend {
    pub fn new(events: impl IntoIterator<Item = UiEvent>) -> Self {
        Self {
            events: events.into_iter().collect(),
            presented: Vec::new(),
        }
    }

    pub fn presented(&self) -> &[UiSnapshot] {
        &self.presented
    }
}

impl UiBackend for HeadlessBackend {
    fn poll_event(&mut self) -> Result<Option<UiEvent>, UiError> {
        Ok(self.events.pop_front())
    }

    fn present(&mut self, snapshot: &UiSnapshot) -> Result<(), UiError> {
        self.presented.push(snapshot.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_core::{Source, SourceKind};

    fn model() -> UiModel {
        let mut scene = Scene::new(1, "Main");
        let mut camera = Source::new(7, "Camera", SourceKind::Camera);
        camera.rect = Rect::new(100.0, 100.0, 640.0, 360.0);
        scene.add_source(camera);
        UiModel::new(vec![scene], 1).unwrap()
    }

    #[test]
    fn commands_drive_recording_without_a_window_server() {
        let mut model = model();
        let mut backend = HeadlessBackend::new([
            UiEvent::StartRecording,
            UiEvent::MoveSource {
                source: 7,
                x: 3.0,
                y: 4.0,
            },
            UiEvent::SaveLayout,
            UiEvent::StopRecording,
            UiEvent::Quit,
        ]);
        let mut commands = Vec::new();
        while let Some(event) = backend.poll_event().unwrap() {
            if let Some(command) = model.apply(event).unwrap() {
                commands.push(command);
            }
            backend.present(&model.snapshot("linux", "x86_64")).unwrap();
        }
        assert_eq!(
            commands,
            vec![
                UiCommand::BeginRecording,
                UiCommand::PersistLayout,
                UiCommand::FinishRecording,
                UiCommand::Close,
            ]
        );
        assert_eq!(backend.presented().len(), 5);
        assert_eq!(model.snapshot("linux", "x86_64").status, "detenido");
    }

    #[test]
    fn geometry_is_clamped_and_invalid_input_is_rejected() {
        let mut model = model();
        model
            .snap_active_source(7, Rect::new(0.0, 0.0, 1920.0, 1080.0), 8.0)
            .unwrap();
        let rect = model.scenes[0].source(7).unwrap().rect;
        assert!(rect.x >= 0.0 && rect.y >= 0.0);
        assert!(model
            .apply(UiEvent::ResizeSource {
                source: 7,
                width: 0.0,
                height: 10.0,
            })
            .is_err());
        let mut native = NativeBackend::headless();
        native.present(&model.snapshot("linux", "x86_64")).unwrap();
        assert_eq!(native.kind(), NativeBackendKind::Headless);
    }
}
