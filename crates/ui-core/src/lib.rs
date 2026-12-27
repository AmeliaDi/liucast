//! Platform-independent studio UI state built on `StudioController` and
//! `liucast-widget`. Native backends consume snapshots and never own media,
//! credentials, network sessions, or Blood runtime state.

use std::fmt;

use liucast_control::{ControlError, StudioController, StudioProfile, TelemetrySnapshot};
use liucast_core::{Rect, SceneId, Source, SourceKind};
use liucast_platform::{ApiAccess, PlatformKind, PlatformRegistry};
use liucast_transport::{protocol_statuses, TransportAvailability, TransportProtocol};
use liucast_widget::{
    CanvasId, CanvasSpec, EventBus, EventOrigin, EventSource, EventTopic, MockConnector,
    NormalizedRect, SnapResult, Widget, WidgetCanvas, WidgetError, WidgetEvent, WidgetKind,
    WidgetLayout, WidgetPlacement,
};

pub const CANVAS_LANDSCAPE: CanvasId = 1;
pub const CANVAS_PORTRAIT: CanvasId = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum UiModuleKind {
    Twitch,
    YouTube,
    TikTok,
    Rtmp,
    Srt,
}

impl UiModuleKind {
    pub const ALL: [Self; 5] = [
        Self::Twitch,
        Self::YouTube,
        Self::TikTok,
        Self::Rtmp,
        Self::Srt,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Twitch => "twitch",
            Self::YouTube => "youtube",
            Self::TikTok => "tiktok",
            Self::Rtmp => "rtmp",
            Self::Srt => "srt",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UiModuleState {
    Live,
    Contract,
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UiModuleStatus {
    pub kind: UiModuleKind,
    pub state: UiModuleState,
    pub detail: String,
}

impl UiModuleStatus {
    pub fn registry() -> Vec<Self> {
        let platforms = PlatformRegistry::new();
        let protocols = protocol_statuses();
        let transport = |wanted| {
            protocols
                .iter()
                .find(|status| status.protocol == wanted)
                .map(|status| (status.availability, status.reason.as_str()))
        };
        UiModuleKind::ALL
            .into_iter()
            .map(|kind| {
                let (state, detail) = match kind {
                    UiModuleKind::Twitch | UiModuleKind::YouTube => {
                        let platform = if kind == UiModuleKind::Twitch {
                            PlatformKind::Twitch
                        } else {
                            PlatformKind::YouTube
                        };
                        if platforms.connector(platform).is_none() {
                            (UiModuleState::Unavailable, "platform connector is unavailable")
                        } else {
                            match transport(TransportProtocol::Rtmp) {
                                Some((TransportAvailability::Live, _)) => (
                                    UiModuleState::Live,
                                    "OAuth and RTMP/RTMPS module; chat and real publish are not validated",
                                ),
                                Some((TransportAvailability::Contract, reason)) => {
                                    (UiModuleState::Contract, reason)
                                }
                                _ => (UiModuleState::Unavailable, "RTMP transport is unavailable"),
                            }
                        }
                    }
                    UiModuleKind::TikTok => {
                        let descriptor = platforms.connector(PlatformKind::TikTok).map(|c| c.descriptor());
                        match descriptor {
                            Some(descriptor)
                                if descriptor.api_access == ApiAccess::RequiresApproval => (
                                    UiModuleState::Contract,
                                    "Live API and ingest require TikTok approval",
                                ),
                            Some(_) => (
                                UiModuleState::Contract,
                                "TikTok access is not assumed to be publicly available",
                            ),
                            None => (UiModuleState::Unavailable, "platform connector is unavailable"),
                        }
                    }
                    UiModuleKind::Rtmp => match transport(TransportProtocol::Rtmp) {
                        Some((TransportAvailability::Live, reason)) => {
                            (UiModuleState::Live, reason)
                        }
                        Some((TransportAvailability::Contract, reason)) => {
                            (UiModuleState::Contract, reason)
                        }
                        _ => (UiModuleState::Unavailable, "RTMP transport is unavailable"),
                    },
                    UiModuleKind::Srt => match transport(TransportProtocol::Srt) {
                        Some((TransportAvailability::Contract, reason)) => {
                            (UiModuleState::Contract, reason)
                        }
                        Some((TransportAvailability::Live, reason)) => {
                            (UiModuleState::Live, reason)
                        }
                        _ => (UiModuleState::Unavailable, "SRT transport is unavailable"),
                    },
                };
                Self {
                    kind,
                    state,
                    detail: detail.into(),
                }
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChromeState {
    pub dither_enabled: bool,
    pub noise_enabled: bool,
    pub noise_seed: u32,
}

impl ChromeState {
    pub fn dither_at(self, x: u32, y: u32) -> bool {
        self.dither_enabled && x & 1 == 0 && y & 1 == 0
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
    StartRecording,
    StopRecording,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UiCoreCommand {
    BeginRecording,
    FinishRecording,
}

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
            Self::InvalidState(message) => write!(formatter, "invalid UI state: {message}"),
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
            status: "local-first: ready for MKV; no login required".into(),
            modules: UiModuleStatus::registry(),
        })
    }

    pub fn controller(&self) -> &StudioController {
        &self.controller
    }

    pub fn controller_mut(&mut self) -> &mut StudioController {
        &mut self.controller
    }

    pub fn snapshot(&self) -> UiCoreSnapshot {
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
            telemetry: self.controller.telemetry(),
        }
    }

    pub fn save_layout(&self) -> Result<String, UiCoreError> {
        Ok(self.canvas.save_json()?)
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
        self.status = format!("added {} widget {id}", widget_kind_name(kind));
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
            self.status = "mock/offline events enabled; no network session".into();
        } else {
            self.status = "mock events disabled".into();
        }
    }

    pub fn publish_widget_event(&mut self, event: WidgetEvent) -> bool {
        if event.origin == EventOrigin::Mock && !self.mock_enabled {
            return false;
        }
        self.bus.publish(event) > 0
    }

    pub fn poll_widget_event(&mut self) -> Option<WidgetEvent> {
        while let Some(event) = self.bus.poll(self.subscriber) {
            if event.origin == EventOrigin::Live || self.mock_enabled {
                return Some(event);
            }
        }
        None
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
                    self.status =
                        format!("{}: {:?} — {}", kind.name(), module.state, module.detail);
                }
            }
            UiCoreEvent::StartRecording => {
                if self.recording {
                    return Err(UiCoreError::InvalidState(
                        "recording is already active".into(),
                    ));
                }
                self.recording = true;
                self.status = "local MKV recording requested".into();
                return Ok(Some(UiCoreCommand::BeginRecording));
            }
            UiCoreEvent::StopRecording => {
                if !self.recording {
                    return Err(UiCoreError::InvalidState("recording is not active".into()));
                }
                self.recording = false;
                self.status = "local MKV finalization requested".into();
                return Ok(Some(UiCoreCommand::FinishRecording));
            }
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
    fn mock_bus_is_offline_and_mock_events_are_filtered_when_disabled() {
        let mut core = UiCore::default();
        core.set_mock(true);
        let events: Vec<_> = std::iter::from_fn(|| core.poll_widget_event()).collect();
        assert_eq!(events.len(), 5);
        assert!(events.iter().all(|event| event.origin == EventOrigin::Mock));
        core.set_mock(false);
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
}
