//! Platform-independent UI contracts and a deterministic headless backend.
//!
//! Native windows are intentionally not linked here. A platform backend can
//! implement [`UiBackend`] without changing application state, commands, or
//! tests. [`NativeBackend`] provides minimal X11/Win32 windows with an explicit
//! headless fallback and never links GTK or another UI toolkit.

use std::collections::VecDeque;
use std::fmt;

use liucast_core::{Rect, Scene, SceneId, SourceId};
use liucast_ui_core::{ChromeState, UiCore, UiModuleKind, UiModuleStatus};
use liucast_widget::{CanvasSpec, WidgetKind, WidgetLayout};

mod native;
pub use native::{NativeBackend, NativeBackendKind};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UiError {
    Unsupported(&'static str),
    InvalidState(&'static str),
}

impl fmt::Display for UiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(feature) => write!(f, "unsupported UI backend: {feature}"),
            Self::InvalidState(message) => write!(f, "invalid UI state: {message}"),
        }
    }
}

impl std::error::Error for UiError {}

#[derive(Clone, Debug, PartialEq)]
pub enum UiEvent {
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
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiCommand {
    BeginRecording,
    FinishRecording,
    PersistLayout,
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UiSnapshot {
    pub target_os: String,
    pub target_arch: String,
    pub scenes: Vec<Scene>,
    pub active_scene: SceneId,
    pub recording: bool,
    pub bytes_written: u64,
    pub status: String,
    pub chrome: ChromeState,
    pub active_canvas: u64,
    pub mock_enabled: bool,
    pub modules: Vec<UiModuleStatus>,
    pub layout: WidgetLayout,
    pub canvases: Vec<CanvasSpec>,
    pub selected_widget: Option<u64>,
    pub outputs_streaming: bool,
    pub packets_dropped: u64,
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
        Self {
            target_os: std::env::consts::OS.into(),
            target_arch: std::env::consts::ARCH.into(),
            scenes: profile.scenes.clone(),
            active_scene: profile.active_scene,
            recording: snapshot.recording,
            bytes_written: 0,
            status: snapshot.status,
            chrome: snapshot.chrome,
            active_canvas: snapshot.active_canvas,
            mock_enabled: snapshot.mock_enabled,
            modules: snapshot.modules,
            layout: snapshot.layout,
            canvases: snapshot.canvases,
            selected_widget: snapshot.selected_widget,
            outputs_streaming: snapshot.telemetry.streaming,
            packets_dropped,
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
            return Err(UiError::InvalidState("active scene does not exist"));
        }
        Ok(Self {
            scenes,
            active_scene,
            recording: false,
            bytes_written: 0,
            status: "ready".into(),
        })
    }

    pub fn apply(&mut self, event: UiEvent) -> Result<Option<UiCommand>, UiError> {
        match event {
            UiEvent::StartRecording => {
                if self.recording {
                    return Err(UiError::InvalidState("recording is already active"));
                }
                self.recording = true;
                self.bytes_written = 0;
                self.status = "recording".into();
                Ok(Some(UiCommand::BeginRecording))
            }
            UiEvent::StopRecording => {
                if !self.recording {
                    return Err(UiError::InvalidState("recording is not active"));
                }
                self.recording = false;
                self.status = "stopped".into();
                Ok(Some(UiCommand::FinishRecording))
            }
            UiEvent::SelectScene(id) => {
                if !self.scenes.iter().any(|scene| scene.id == id) {
                    return Err(UiError::InvalidState("selected scene does not exist"));
                }
                self.active_scene = id;
                Ok(None)
            }
            UiEvent::MoveSource { source, x, y } => {
                if !x.is_finite() || !y.is_finite() {
                    return Err(UiError::InvalidState("source position must be finite"));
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
                    return Err(UiError::InvalidState("source size must be positive"));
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
            UiEvent::SelectCanvas(_)
            | UiEvent::ToggleDither
            | UiEvent::ToggleNoise
            | UiEvent::ToggleMock
            | UiEvent::AddWidget(_)
            | UiEvent::SelectModule(_)
            | UiEvent::SelectWidget(_)
            | UiEvent::BeginDrag { .. }
            | UiEvent::DragTo { .. }
            | UiEvent::EndDrag
            | UiEvent::ResizeWidget { .. } => Ok(None),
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
            return Err(UiError::InvalidState("active scene does not exist"));
        }
        let item = self.source_mut(source)?;
        item.rect = item.rect.snap(canvas, threshold).clamp_to(canvas);
        Ok(())
    }

    pub fn snapshot(&self, target_os: &str, target_arch: &str) -> UiSnapshot {
        UiSnapshot {
            target_os: target_os.into(),
            target_arch: target_arch.into(),
            scenes: self.scenes.clone(),
            active_scene: self.active_scene,
            recording: self.recording,
            bytes_written: self.bytes_written,
            status: self.status.clone(),
            chrome: ChromeState::default(),
            active_canvas: 1,
            mock_enabled: false,
            modules: Vec::new(),
            layout: WidgetLayout::new(),
            canvases: Vec::new(),
            selected_widget: None,
            outputs_streaming: false,
            packets_dropped: 0,
        }
    }

    fn source_mut(&mut self, source: SourceId) -> Result<&mut liucast_core::Source, UiError> {
        self.scenes
            .iter_mut()
            .find(|scene| scene.id == self.active_scene)
            .and_then(|scene| scene.source_mut(source))
            .ok_or(UiError::InvalidState(
                "source does not exist in active scene",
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
        assert_eq!(model.snapshot("linux", "x86_64").status, "stopped");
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
