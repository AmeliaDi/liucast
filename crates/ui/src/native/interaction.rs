//! Platform-independent pointer/keyboard interaction state shared by the
//! native window backends. Backends translate raw window-server events into
//! window pixels and key identifiers, then feed them here; the resulting
//! [`UiEvent`]s are what `liucast-app` applies to `UiCore`.

use std::collections::VecDeque;

use liucast_core::Point;
use liucast_ui_core::{AudioChannel, ConfigAction, ViewMode};

use super::chrome::{self, LibraryTab, Page};
use super::design::screens;
use super::theme;
use super::{HitMap, InspectorRowAction, UiHit};
use crate::UiEvent;
use liucast_ui_core::InspectorControlKind;

/// Physical key identifiers normalized across window servers. X11 loads real
/// X keycodes through `XLookupKeysym`; Win32 maps virtual-key codes to the
/// same small set plus `WM_CHAR` for printable text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Key {
    Escape,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    Tab,
    Digit1,
    Digit2,
    Backspace,
    Delete,
    Enter,
    Char(char),
}

impl Key {
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn from_x11_keysym(keysym: u64) -> Option<Self> {
        match keysym {
            0xff1b => Some(Self::Escape),
            0xffbe => Some(Self::F1),
            0xffbf => Some(Self::F2),
            0xffc0 => Some(Self::F3),
            0xffc1 => Some(Self::F4),
            0xffc2 => Some(Self::F5),
            0xffc3 => Some(Self::F6),
            0xff09 => Some(Self::Tab),
            0xff08 => Some(Self::Backspace),
            0xff0d => Some(Self::Enter),
            0xffff => Some(Self::Delete),
            0x31 => Some(Self::Digit1),
            0x32 => Some(Self::Digit2),
            0x20..=0x7e => char::from_u32(keysym as u32).map(Self::Char),
            _ => None,
        }
    }

    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn from_win32_vk(vk: usize) -> Option<Self> {
        match vk {
            0x1b => Some(Self::Escape),
            0x70 => Some(Self::F1),
            0x71 => Some(Self::F2),
            0x72 => Some(Self::F3),
            0x73 => Some(Self::F4),
            0x74 => Some(Self::F5),
            0x75 => Some(Self::F6),
            0x09 => Some(Self::Tab),
            0x08 => Some(Self::Backspace),
            0x0d => Some(Self::Enter),
            0x2e => Some(Self::Delete),
            0x31 => Some(Self::Digit1),
            0x32 => Some(Self::Digit2),
            _ => None,
        }
    }
}

/// Keyboard modifier state captured on pointer press (X11 `state` masks and
/// Win32 `GetKeyState` high bits).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

enum PointerAction {
    NodalDrag {
        x: i32,
        y: i32,
        zoom: u16,
    },
    Pan {
        x: i32,
        y: i32,
        pan_x: i32,
        pan_y: i32,
        zoom: u16,
    },
    DesignResize(u32),
    Panels {
        left: u16,
        right: u16,
        monitors: u16,
        axis: u8,
    },
    /// Marquee box selection over empty graph canvas.
    Marquee,
    SourceDrag {
        #[allow(dead_code)]
        id: u64,
    },
    SourceResize {
        id: u64,
    },
    ThemeSlider {
        token: u8,
        channel: u8,
        track_x: i32,
        track_w: i32,
    },
}

fn widget_canvas_origin(hitmap: &HitMap, id: u64, x: i32, y: i32) -> Option<(f64, f64)> {
    let point = Point::new(f64::from(x), f64::from(y));
    let video = if hitmap.preview_video.contains(point) {
        hitmap.preview_video
    } else if hitmap.program_video.contains(point) {
        hitmap.program_video
    } else {
        return None;
    };
    let region = hitmap.regions.iter().rev().find(|region| {
        region.hit == UiHit::SourceMove(id)
            && video.contains(Point::new(region.rect.x + 1.0, region.rect.y + 1.0))
    })?;
    if video.width <= 0.0 || video.height <= 0.0 {
        return None;
    }
    let nx = ((region.rect.x - video.x) / video.width).clamp(0.0, 1.0);
    let ny = ((region.rect.y - video.y) / video.height).clamp(0.0, 1.0);
    Some((
        nx * f64::from(hitmap.canvas_size.0.max(1)),
        ny * f64::from(hitmap.canvas_size.1.max(1)),
    ))
}

fn monitor_to_canvas(hitmap: &HitMap, x: i32, y: i32) -> Option<(f64, f64)> {
    let point = Point::new(f64::from(x), f64::from(y));
    let video = if hitmap.preview_video.contains(point) {
        hitmap.preview_video
    } else if hitmap.program_video.contains(point) {
        hitmap.program_video
    } else {
        return None;
    };
    if video.width <= 0.0 || video.height <= 0.0 {
        return None;
    }
    let nx = ((f64::from(x) - video.x) / video.width).clamp(0.0, 1.0);
    let ny = ((f64::from(y) - video.y) / video.height).clamp(0.0, 1.0);
    Some((
        nx * f64::from(hitmap.canvas_size.0.max(1)),
        ny * f64::from(hitmap.canvas_size.1.max(1)),
    ))
}

fn clamp_window(hitmap: &HitMap, x: i32, y: i32) -> (i32, i32) {
    let max_x = hitmap.window.0.max(1) - 1;
    let max_y = hitmap.window.1.max(1) - 1;
    (x.clamp(0, max_x), y.clamp(0, max_y))
}

pub(crate) struct Interaction {
    design_mode: bool,
    design_lut_editing: bool,
    design_oauth_editing: bool,
    design_stream_keys_editing: bool,
    design_size: [u32; 2],
    pointer: Option<PointerAction>,
    recording: bool,
    streaming: bool,
    config_open: bool,
    text_focus: bool,
    palette_open: bool,
    inspector_text_focus: bool,
    scene_renaming: bool,
    view_mode: ViewMode,
    redraw: bool,
}

impl Interaction {
    pub(crate) fn new() -> Self {
        Self {
            design_mode: false,
            design_lut_editing: false,
            design_oauth_editing: false,
            design_stream_keys_editing: false,
            design_size: [1280, 720],
            pointer: None,
            recording: false,
            streaming: false,
            config_open: false,
            text_focus: false,
            palette_open: false,
            inspector_text_focus: false,
            scene_renaming: false,
            view_mode: ViewMode::Rapido,
            redraw: true,
        }
    }

    pub(crate) fn take_redraw(&mut self) -> bool {
        std::mem::replace(&mut self.redraw, false)
    }

    /// Updates the state mirrored from the latest snapshot (record/emit
    /// toggles, whether the `[CFG]` modal swallows input and the active view).
    pub(crate) fn set_design_mode(&mut self, enabled: bool, size: [u32; 2]) {
        self.design_mode = enabled;
        self.design_size = size;
    }

    pub(crate) fn set_design_lut_editing(&mut self, editing: bool) {
        self.design_lut_editing = editing;
    }

    pub(crate) fn set_design_oauth_editing(&mut self, editing: bool) {
        self.design_oauth_editing = editing;
    }
    pub(crate) fn set_design_stream_keys_editing(&mut self, editing: bool) {
        self.design_stream_keys_editing = editing;
    }
    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn win32_key_down(
        &mut self,
        key: Key,
        mods: Modifiers,
        out: &mut VecDeque<UiEvent>,
    ) {
        // WM_CHAR owns printable text; KeyDown would duplicate digits.
        if self.design_stream_keys_editing
            && matches!(key, Key::Char(_) | Key::Digit1 | Key::Digit2)
        {
            return;
        }
        self.key_with(key, mods, out);
    }

    pub(crate) fn sync(
        &mut self,
        recording: bool,
        streaming: bool,
        config_open: bool,
        text_focus: bool,
        view_mode: ViewMode,
    ) {
        self.recording = recording;
        self.streaming = streaming;
        self.config_open = config_open;
        self.text_focus = text_focus;
        self.view_mode = view_mode;
        if !config_open {
            self.text_focus = false;
        }
    }

    /// Mirrors the node-view keyboard focus flags: the open palette owns typed
    /// characters for search, and the inspector field owns them while focused.
    pub(crate) fn sync_flags(
        &mut self,
        palette_open: bool,
        inspector_text_focus: bool,
        scene_renaming: bool,
    ) {
        self.palette_open = palette_open;
        self.inspector_text_focus = inspector_text_focus;
        self.scene_renaming = scene_renaming;
    }

    #[cfg(test)]
    pub(crate) fn pointer_down(
        &mut self,
        hitmap: &HitMap,
        x: i32,
        y: i32,
        out: &mut VecDeque<UiEvent>,
    ) {
        self.pointer_down_with(hitmap, x, y, Modifiers::default(), out);
    }

    pub(crate) fn pointer_down_with(
        &mut self,
        hitmap: &HitMap,
        x: i32,
        y: i32,
        mods: Modifiers,
        out: &mut VecDeque<UiEvent>,
    ) {
        self.cancel_node_drag(out);
        let (x, y) = hitmap.logical_point(x, y);
        let (x, y) = clamp_window(hitmap, x, y);
        chrome::set_cursor(x, y);
        let Some(hit) = hitmap.hit(x, y) else {
            theme::close_menu();
            chrome::close_codec_menu();
            // Clicking empty graph canvas cancels a pending link and starts a
            // marquee box that selects intersecting nodes on release.
            if !self.config_open
                && hitmap.graph_panel.width > 0.0
                && hitmap
                    .graph_panel
                    .contains(Point::new(f64::from(x), f64::from(y)))
            {
                let Some([gx, gy]) = hitmap.to_graph(x, y) else {
                    return;
                };
                let (gx, gy) = (gx.max(0), gy.max(0));
                out.push_back(UiEvent::CancelLink);
                out.push_back(UiEvent::BeginMarquee { x: gx, y: gy });
                self.pointer = Some(PointerAction::Marquee);
                self.redraw = true;
            }
            return;
        };
        // The config modal is modal: clicks outside its own regions are
        // ignored so underlying buttons cannot fire while it is open.
        if self.config_open && !hit.is_config() {
            return;
        }
        if theme::menu_open()
            && !matches!(
                hit,
                UiHit::ThemeMenu | UiHit::ThemeSelect(_) | UiHit::ThemeSave
            )
        {
            theme::close_menu();
        }
        if chrome::snapshot().codec_menu_open
            && !matches!(hit, UiHit::CodecMenu | UiHit::CodecSelect(_))
        {
            chrome::close_codec_menu();
        }
        match hit {
            UiHit::Design(action) => {
                if screens::handle_design_action(action) {
                    self.redraw = true;
                    return;
                }
                if let Some(event) = screens::layer_event(action) {
                    out.push_back(event);
                    self.redraw = true;
                    return;
                }
                if let Some(event) = screens::context_action(action, screens::selected_node()) {
                    out.push_back(event);
                    screens::close_overlays();
                    self.redraw = true;
                    return;
                }
                if action == 21 {
                    self.design_stream_keys_editing = true;
                }
                if (50..=52).contains(&action) {
                    self.pointer = Some(PointerAction::DesignResize(action));
                } else {
                    if action == 24 {
                        screens::close_overlays();
                    }
                    out.push_back(UiEvent::DesignAction {
                        action,
                        x: x as u32,
                        y: y as u32,
                        size: self.design_size,
                    });
                }
            }
            UiHit::StudioCut => out.push_back(UiEvent::StudioCut),
            UiHit::StudioControl(control) => out.push_back(UiEvent::StudioControl(control)),
            UiHit::UndoGraph => out.push_back(UiEvent::UndoGraph),
            UiHit::RedoGraph => out.push_back(UiEvent::RedoGraph),
            UiHit::Viewport { zoom, x, y } => out.push_back(UiEvent::SetGraphViewport {
                zoom_percent: zoom,
                pan_x: x,
                pan_y: y,
            }),
            UiHit::PanelResize {
                left,
                right,
                monitors,
                axis,
            } => {
                self.pointer = Some(PointerAction::Panels {
                    left,
                    right,
                    monitors,
                    axis,
                })
            }
            UiHit::Record => out.push_back(if self.recording {
                UiEvent::StopRecording
            } else {
                UiEvent::StartRecording
            }),
            UiHit::Emit => out.push_back(if self.streaming {
                UiEvent::StopEmit
            } else {
                UiEvent::Emit
            }),
            UiHit::Canvas(id) => out.push_back(UiEvent::SelectCanvas(id)),
            UiHit::SaveLayout => out.push_back(UiEvent::SaveLayout),
            UiHit::ModuleConfig(kind) => out.push_back(UiEvent::OpenConfigModule(kind)),
            UiHit::ModuleToggle(kind) => out.push_back(UiEvent::ToggleModule(kind)),
            UiHit::Scene(id) => out.push_back(UiEvent::SelectScene(id)),
            UiHit::MuteMic => out.push_back(UiEvent::ToggleMute(AudioChannel::Mic)),
            UiHit::MuteSystem => out.push_back(UiEvent::ToggleMute(AudioChannel::System)),
            UiHit::MuteMaster => out.push_back(UiEvent::ToggleMute(AudioChannel::Master)),
            UiHit::Solo(channel) => out.push_back(UiEvent::ToggleSolo(channel)),
            UiHit::GainDown(channel) => {
                out.push_back(UiEvent::ChannelGainDelta { channel, delta: -1 })
            }
            UiHit::GainUp(channel) => {
                out.push_back(UiEvent::ChannelGainDelta { channel, delta: 1 })
            }
            UiHit::ConfigClose => out.push_back(UiEvent::CloseConfig),
            UiHit::ConfigOutputFormat => {
                out.push_back(UiEvent::Config(ConfigAction::OutputFormatToggle));
            }
            UiHit::ConfigOutputBitrate(delta) => {
                out.push_back(UiEvent::Config(ConfigAction::OutputBitrateDelta(delta)));
            }
            UiHit::GraphNode(id) => {
                if mods.alt {
                    // Alt+click: quick disconnect of every cable on the node.
                    out.push_back(UiEvent::DisconnectNode(id));
                } else if mods.shift || mods.ctrl {
                    // Ctrl/Shift+click: add or remove from the selection set.
                    out.push_back(UiEvent::ToggleNodeSelection(id));
                } else {
                    if !hitmap.selected_nodes.contains(&id) {
                        out.push_back(UiEvent::SelectNode(id));
                    }
                    out.push_back(UiEvent::BeginNodeDrag(id));
                    self.pointer = Some(PointerAction::NodalDrag {
                        x,
                        y,
                        zoom: hitmap.graph_zoom_percent,
                    });
                }
            }
            UiHit::GraphPortOut { node, port } => {
                if mods.alt || mods.shift {
                    out.push_back(UiEvent::DisconnectPort {
                        node,
                        port,
                        out: true,
                    });
                } else {
                    out.push_back(UiEvent::BeginLink {
                        node,
                        port,
                        out: true,
                    });
                }
            }
            UiHit::GraphPortIn { node, port } => {
                if mods.alt || mods.shift {
                    out.push_back(UiEvent::DisconnectPort {
                        node,
                        port,
                        out: false,
                    });
                } else if mods.ctrl {
                    out.push_back(UiEvent::StudioControl(
                        liucast_ui_core::StudioControl::PinInput { node, port },
                    ));
                } else {
                    out.push_back(UiEvent::CompleteLink {
                        node,
                        port,
                        out: false,
                    });
                }
            }
            UiHit::GraphSubgraph(id) => out.push_back(UiEvent::ToggleSubgraph(id)),
            UiHit::GraphSnap => out.push_back(UiEvent::ToggleSnapGrid),
            UiHit::GraphSearch => {
                chrome::open_search(x, y);
                out.push_back(UiEvent::TogglePalette);
            }
            UiHit::GraphPaletteCategory(category) => {
                out.push_back(UiEvent::SetPaletteCategory(category));
            }
            UiHit::GraphPaletteAdd(kind) => {
                out.push_back(UiEvent::PaletteAdd(kind));
                if chrome::snapshot().search_open {
                    if let Some([gx, gy]) = hitmap.to_graph(hitmap.search_at.0, hitmap.search_at.1)
                    {
                        out.push_back(UiEvent::MoveNode {
                            node: hitmap.next_node_id,
                            x: gx.max(0),
                            y: gy.max(0),
                        });
                    }
                    chrome::close_search();
                }
            }
            UiHit::LibraryTab(tab) => {
                if let Some(tab) = LibraryTab::ALL.get(tab as usize).copied() {
                    chrome::set_library_tab(tab);
                    if let Some(category) = tab.category() {
                        out.push_back(UiEvent::SetPaletteCategory(category));
                    }
                }
            }
            UiHit::StudioPage(page) => {
                if let Some(page) = Page::ALL.get(page as usize).copied() {
                    chrome::set_page(page);
                }
            }
            UiHit::SingleViewer => chrome::toggle_single_viewer(),
            UiHit::ExpandViewers => chrome::toggle_viewers_expanded(),
            UiHit::ThemeMenu => theme::toggle_menu(),
            UiHit::ThemeSelect(index) => theme::select_index(index as usize),
            UiHit::ThemeSave => {
                if let Err(error) = theme::save_active() {
                    liucast_log::warn!("ui", "no se pudo guardar el tema: {error}");
                }
            }
            UiHit::CodecMenu => chrome::toggle_codec_menu(),
            UiHit::CodecSelect(target) => {
                chrome::close_codec_menu();
                if let Some(node) = hitmap.inspector_node {
                    let current = hitmap.inspector_codec.unwrap_or(0);
                    let steps = (i16::from(target) - i16::from(current)).rem_euclid(5);
                    for _ in 0..steps {
                        out.push_back(UiEvent::NodeParamCycle {
                            node,
                            control: liucast_ui_core::InspectorControl::Codec,
                        });
                    }
                }
            }
            UiHit::GraphGroup => out.push_back(UiEvent::GroupSelectedNodes),
            UiHit::SceneAdd => out.push_back(UiEvent::CreateScene),
            UiHit::SceneDup(id) => out.push_back(UiEvent::DuplicateScene(id)),
            UiHit::SceneRename(id) => out.push_back(UiEvent::BeginRenameScene(id)),
            UiHit::SelectListedNode(id) => out.push_back(UiEvent::SelectNode(id)),
            UiHit::SourceMove(id) => {
                if let Some((cx, cy)) = monitor_to_canvas(hitmap, x, y) {
                    out.push_back(UiEvent::BeginDrag {
                        widget: id,
                        x: cx,
                        y: cy,
                    });
                    self.pointer = Some(PointerAction::SourceDrag { id });
                }
            }
            UiHit::SourceResize(id) => {
                self.pointer = Some(PointerAction::SourceResize { id });
            }
            UiHit::SourceHide(id) => {
                out.push_back(UiEvent::SetSourceVisible {
                    source: id,
                    visible: false,
                });
            }
            UiHit::ThemeToken(index) => {
                if let Some(name) = theme::editor_tokens().get(index as usize) {
                    theme::editor_begin();
                    chrome::select_theme_token(name);
                }
            }
            UiHit::ThemeSlider { token, channel } => {
                let track = hitmap
                    .regions
                    .iter()
                    .rev()
                    .find(|region| region.hit == UiHit::ThemeSlider { token, channel })
                    .map(|region| (region.rect.x as i32, region.rect.width as i32));
                if let Some((track_x, track_w)) = track {
                    screens::apply_theme_slider(token, channel, x, track_x, track_w);
                    self.pointer = Some(PointerAction::ThemeSlider {
                        token,
                        channel,
                        track_x,
                        track_w,
                    });
                }
            }
            UiHit::ThemeApply => {
                chrome::apply_theme_editor();
            }
            UiHit::ThemeCancel => {
                chrome::close_theme_editor();
                screens::close_overlays();
            }
            UiHit::InspectorRow(control, action) => {
                if let Some(node) = hitmap.inspector_node {
                    match action {
                        InspectorRowAction::Dec => {
                            out.push_back(UiEvent::NodeParamStep {
                                node,
                                control,
                                delta: -control.step(),
                            });
                        }
                        InspectorRowAction::Inc => {
                            out.push_back(UiEvent::NodeParamStep {
                                node,
                                control,
                                delta: control.step(),
                            });
                        }
                        InspectorRowAction::Toggle => {
                            out.push_back(UiEvent::NodeParamToggle { node, control });
                        }
                        InspectorRowAction::Cycle => {
                            out.push_back(UiEvent::NodeParamCycle { node, control });
                        }
                        InspectorRowAction::Focus => {
                            if control.kind() == InspectorControlKind::Step {
                                let current = hitmap
                                    .inspector_steps
                                    .iter()
                                    .find(|(item, _)| *item == control)
                                    .map(|(_, value)| *value)
                                    .unwrap_or(0);
                                chrome::begin_numeric(node, control, current);
                            } else {
                                out.push_back(UiEvent::NodeParamTextFocus { node, control });
                            }
                        }
                        InspectorRowAction::Trigger => {
                            out.push_back(UiEvent::NodeParamTrigger { node, control });
                        }
                        InspectorRowAction::Reset => {
                            let current = hitmap
                                .inspector_steps
                                .iter()
                                .find(|(item, _)| *item == control)
                                .map(|(_, value)| *value)
                                .unwrap_or(0);
                            if control.kind() == InspectorControlKind::Step {
                                out.push_back(UiEvent::NodeParamStep {
                                    node,
                                    control,
                                    delta: -current,
                                });
                            } else if control.kind() == InspectorControlKind::Toggle {
                                out.push_back(UiEvent::NodeParamToggle { node, control });
                            }
                        }
                    }
                }
            }
        }
        self.redraw = true;
    }

    pub(crate) fn context_click(
        &mut self,
        hitmap: &HitMap,
        x: i32,
        y: i32,
        _out: &mut VecDeque<UiEvent>,
    ) {
        let (x, y) = hitmap.logical_point(x, y);
        let (x, y) = clamp_window(hitmap, x, y);
        chrome::set_cursor(x, y);
        if self.design_mode {
            screens::open_context(x, y);
            self.redraw = true;
            return;
        }
        if hitmap
            .graph_panel
            .contains(Point::new(f64::from(x), f64::from(y)))
            || chrome::snapshot().search_open
        {
            screens::open_context(x, y);
            self.redraw = true;
        }
    }

    pub(crate) fn pointer_move(
        &mut self,
        hitmap: &HitMap,
        x: i32,
        y: i32,
        out: &mut VecDeque<UiEvent>,
    ) {
        let (x, y) = hitmap.logical_point(x, y);
        chrome::set_cursor(x, y);
        self.redraw = true;
        let Some(action) = &self.pointer else {
            return;
        };
        if let PointerAction::NodalDrag {
            x: start_x,
            y: start_y,
            zoom,
        } = *action
        {
            let Some([dx, dy]) = super::graph_pointer(
                liucast_blood::GraphPointerTransform::Delta,
                zoom,
                [x, y],
                [start_x, start_y],
            ) else {
                self.cancel_node_drag(out);
                return;
            };
            if matches!(out.back(), Some(UiEvent::UpdateNodeDrag { .. })) {
                out.pop_back();
            }
            out.push_back(UiEvent::UpdateNodeDrag { dx, dy });
            self.redraw = true;
            return;
        }
        let (x, y) = clamp_window(hitmap, x, y);
        if let PointerAction::Pan {
            x: start_x,
            y: start_y,
            pan_x,
            pan_y,
            zoom,
        } = *action
        {
            let Some([pan_x, pan_y]) = super::graph_pointer(
                liucast_blood::GraphPointerTransform::Pan([pan_x, pan_y]),
                zoom,
                [x, y],
                [start_x, start_y],
            ) else {
                return;
            };
            out.push_back(UiEvent::SetGraphViewport {
                zoom_percent: zoom,
                pan_x,
                pan_y,
            });
            self.redraw = true;
            return;
        }
        if let PointerAction::DesignResize(action) = action {
            out.push_back(UiEvent::DesignAction {
                action: *action,
                x: x as u32,
                y: y as u32,
                size: self.design_size,
            });
            self.redraw = true;
            return;
        }
        if let PointerAction::Panels {
            left,
            right,
            monitors,
            axis,
        } = action
        {
            let (extent, cursor) = if *axis == 2 {
                (hitmap.window.1, y)
            } else {
                (hitmap.window.0, x)
            };
            if *axis == 2 {
                let useful = (hitmap.window.1 - 32 - 32).max(160);
                let flow_min = (useful * 30 / 100).max(220).min((useful - 128).max(96));
                let viewer_max = (useful - flow_min - 4).max(120);
                let height = (y - 32).clamp(160.min(viewer_max), viewer_max);
                chrome::set_viewer_height(height);
                out.push_back(UiEvent::SetStudioPanels {
                    left: *left,
                    right: *right,
                    monitors: height.clamp(100, 280) as u16,
                });
            } else {
                match liucast_blood::studio_panel_resize(*axis, extent as u32, cursor as u32) {
                    Ok(size) => {
                        let mut sizes = [*left, *right, *monitors];
                        sizes[usize::from(*axis)] = size;
                        let [left, right, monitors] = sizes;
                        out.push_back(UiEvent::SetStudioPanels {
                            left,
                            right,
                            monitors,
                        });
                    }
                    Err(error) => {
                        liucast_log::warn!("ui", "ajuste del panel no disponible: {error}");
                        return;
                    }
                }
            }
            self.redraw = true;
            return;
        }
        if let PointerAction::Marquee = action {
            let Some([gx, gy]) = hitmap.to_graph(x, y) else {
                return;
            };
            out.push_back(UiEvent::UpdateMarquee { x: gx, y: gy });
            self.redraw = true;
            return;
        }
        if let PointerAction::SourceDrag { .. } = action {
            if let Some((cx, cy)) = monitor_to_canvas(hitmap, x, y) {
                if matches!(out.back(), Some(UiEvent::DragTo { .. })) {
                    out.pop_back();
                }
                out.push_back(UiEvent::DragTo { x: cx, y: cy });
            }
            self.redraw = true;
            return;
        }
        if let PointerAction::SourceResize { id } = *action {
            if let (Some((cx, cy)), Some((ox, oy))) = (
                monitor_to_canvas(hitmap, x, y),
                widget_canvas_origin(hitmap, id, x, y),
            ) {
                if matches!(out.back(), Some(UiEvent::ResizeSource { source, .. }) if *source == id)
                {
                    out.pop_back();
                }
                out.push_back(UiEvent::ResizeSource {
                    source: id,
                    width: (cx - ox).max(16.0),
                    height: (cy - oy).max(16.0),
                });
            }
            self.redraw = true;
            return;
        }
        if let PointerAction::ThemeSlider {
            token,
            channel,
            track_x,
            track_w,
        } = *action
        {
            screens::apply_theme_slider(token, channel, x, track_x, track_w);
            self.redraw = true;
        }
    }

    pub(crate) fn pointer_up(&mut self, out: &mut VecDeque<UiEvent>) {
        if let Some(action) = self.pointer.take() {
            match action {
                PointerAction::Marquee => out.push_back(UiEvent::EndMarquee),
                PointerAction::NodalDrag { .. } => {
                    out.push_back(UiEvent::EndNodeDrag { commit: true })
                }
                PointerAction::SourceDrag { .. } => out.push_back(UiEvent::EndDrag),
                PointerAction::Pan { .. }
                | PointerAction::Panels { .. }
                | PointerAction::DesignResize(_)
                | PointerAction::SourceResize { .. }
                | PointerAction::ThemeSlider { .. } => {}
            }

            self.redraw = true;
        }
    }

    pub(crate) fn pointer_release(
        &mut self,
        map: &HitMap,
        x: i32,
        y: i32,
        out: &mut VecDeque<UiEvent>,
    ) {
        if matches!(self.pointer, Some(PointerAction::NodalDrag { .. })) {
            self.pointer_move(map, x, y, out);
        }
        self.pointer_up(out);
    }

    pub(crate) fn cancel_node_drag(&mut self, out: &mut VecDeque<UiEvent>) -> bool {
        if !matches!(self.pointer, Some(PointerAction::NodalDrag { .. })) {
            return false;
        }
        self.pointer = None;
        out.push_back(UiEvent::EndNodeDrag { commit: false });
        self.redraw = true;
        true
    }

    pub(crate) fn pan_start(&mut self, map: &HitMap, x: i32, y: i32) {
        let (x, y) = map.logical_point(x, y);
        if self.pointer.is_none() && Self::in_nodal_canvas(map, x, y) {
            self.pointer = Some(PointerAction::Pan {
                x,
                y,
                pan_x: map.graph_pan_x,
                pan_y: map.graph_pan_y,
                zoom: map.graph_zoom_percent,
            });
        }
    }

    pub(crate) fn pan_end(&mut self) {
        if matches!(self.pointer, Some(PointerAction::Pan { .. })) {
            self.pointer = None;
        }
    }

    pub(crate) fn wheel(
        &mut self,
        map: &HitMap,
        x: i32,
        y: i32,
        steps: i32,
        out: &mut VecDeque<UiEvent>,
    ) {
        let (x, y) = map.logical_point(x, y);
        if steps == 0 || self.pointer.is_some() || !Self::in_nodal_canvas(map, x, y) {
            return;
        }
        let pending = match out.back() {
            Some(UiEvent::SetGraphViewport {
                zoom_percent,
                pan_x,
                pan_y,
            }) => Some((*zoom_percent, *pan_x, *pan_y)),
            _ => None,
        };
        let (previous, pan_x, pan_y) =
            pending.unwrap_or((map.graph_zoom_percent, map.graph_pan_x, map.graph_pan_y));
        let (zoom, [pan_x, pan_y]) = match liucast_blood::studio_graph_zoom(
            previous,
            steps,
            [
                x.saturating_sub(map.graph_panel.x as i32),
                y.saturating_sub(map.graph_panel.y as i32),
            ],
            [pan_x, pan_y],
        ) {
            Ok(viewport) => viewport,
            Err(error) => {
                liucast_log::warn!("ui", "zoom del grafo no disponible: {error}");
                return;
            }
        };
        if zoom == previous {
            return;
        }
        if pending.is_some() {
            out.pop_back();
        }
        out.push_back(UiEvent::SetGraphViewport {
            zoom_percent: zoom,
            pan_x,
            pan_y,
        });
        self.redraw = true;
    }

    fn in_nodal_canvas(map: &HitMap, x: i32, y: i32) -> bool {
        map.nodal && map.graph_panel.contains(Point::new(x.into(), y.into()))
    }

    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn key(&mut self, key: Key, out: &mut VecDeque<UiEvent>) {
        self.key_with(key, Modifiers::default(), out);
    }

    pub(crate) fn key_with(&mut self, key: Key, mods: Modifiers, out: &mut VecDeque<UiEvent>) {
        if self.cancel_node_drag(out) && key == Key::Escape {
            return;
        }
        if chrome::numeric_focused() {
            match key {
                Key::Char(ch) => {
                    chrome::numeric_char(ch);
                    self.redraw = true;
                    return;
                }
                Key::Digit1 => {
                    chrome::numeric_char('1');
                    self.redraw = true;
                    return;
                }
                Key::Digit2 => {
                    chrome::numeric_char('2');
                    self.redraw = true;
                    return;
                }
                Key::Backspace => {
                    chrome::numeric_backspace();
                    self.redraw = true;
                    return;
                }
                Key::Enter => {
                    if let Some((node, control, current, parsed)) = chrome::take_numeric_commit() {
                        out.push_back(UiEvent::NodeParamStep {
                            node,
                            control,
                            delta: parsed - current,
                        });
                    }
                    self.redraw = true;
                    return;
                }
                Key::Escape => {
                    chrome::cancel_numeric();
                    self.redraw = true;
                    return;
                }
                _ => {}
            }
        }
        if self.design_mode {
            if self.design_lut_editing
                || self.design_oauth_editing
                || self.design_stream_keys_editing
            {
                match key {
                    Key::Char(ch) if !mods.ctrl && !mods.alt => {
                        out.push_back(UiEvent::InspectorChar(ch))
                    }
                    Key::Digit1 if !mods.ctrl && !mods.alt => {
                        out.push_back(UiEvent::InspectorChar('1'))
                    }
                    Key::Digit2 if !mods.ctrl && !mods.alt => {
                        out.push_back(UiEvent::InspectorChar('2'))
                    }
                    Key::Backspace => out.push_back(UiEvent::InspectorBackspace),
                    Key::Enter | Key::Escape => out.push_back(UiEvent::DesignAction {
                        action: if key == Key::Enter {
                            if self.design_stream_keys_editing {
                                260
                            } else if self.design_oauth_editing {
                                208
                            } else {
                                96
                            }
                        } else {
                            24
                        },
                        x: 0,
                        y: 0,
                        size: self.design_size,
                    }),
                    Key::Tab if self.design_oauth_editing || self.design_stream_keys_editing => out
                        .push_back(UiEvent::DesignAction {
                            action: if self.design_stream_keys_editing {
                                265
                            } else {
                                210
                            },
                            x: 0,
                            y: 0,
                            size: self.design_size,
                        }),
                    _ => {}
                }
                return;
            }
            if self.scene_renaming {
                match key {
                    Key::Char(ch) => out.push_back(UiEvent::SceneRenameChar(ch)),
                    Key::Backspace => out.push_back(UiEvent::SceneRenameBackspace),
                    Key::Enter | Key::Escape => out.push_back(UiEvent::SceneRenameCommit),
                    _ => {}
                }
                self.redraw = true;
                return;
            }
            if self.palette_open {
                match key {
                    Key::Char(ch) => out.push_back(UiEvent::PaletteChar(ch)),
                    Key::Digit1 => out.push_back(UiEvent::PaletteChar('1')),
                    Key::Digit2 => out.push_back(UiEvent::PaletteChar('2')),
                    Key::Backspace => out.push_back(UiEvent::PaletteBackspace),
                    Key::Escape | Key::Tab => out.push_back(UiEvent::TogglePalette),
                    _ => {}
                }
                self.redraw = true;
                return;
            }
            if self.inspector_text_focus {
                match key {
                    Key::Char(ch) => out.push_back(UiEvent::InspectorChar(ch)),
                    Key::Backspace => out.push_back(UiEvent::InspectorBackspace),
                    Key::Escape => out.push_back(UiEvent::BlurInspector),
                    _ => {}
                }
                self.redraw = true;
                return;
            }
            if mods.ctrl {
                if matches!(key, Key::Char('f' | 'F')) {
                    out.push_back(UiEvent::TogglePalette);
                    self.redraw = true;
                    return;
                }
                if matches!(key, Key::Char('g' | 'G')) {
                    out.push_back(UiEvent::GroupSelectedNodes);
                    self.redraw = true;
                    return;
                }
                let action = match key {
                    Key::Char('z' | 'Z') => Some(if mods.shift { 67 } else { 66 }),
                    Key::Char('y' | 'Y') => Some(67),
                    Key::Char('s' | 'S') => Some(94),
                    _ => None,
                };
                if let Some(action) = action {
                    out.push_back(UiEvent::DesignAction {
                        action,
                        x: 0,
                        y: 0,
                        size: self.design_size,
                    });
                }
                return;
            }
            let action = match key {
                Key::Escape => Some(24),
                Key::F1 => Some(23),
                Key::F2 => Some(20),
                Key::F3 => Some(21),
                Key::F4 => Some(22),
                Key::F5 => Some(3),
                Key::F6 => Some(1),
                Key::Tab => None,
                Key::Char('+') => Some(25),
                Key::Char('-') => Some(26),
                Key::Char('h') => Some(27),
                Key::Char('l') => Some(28),
                Key::Char('b') => Some(68),
                Key::Delete => Some(82),
                _ => None,
            };
            if key == Key::Tab {
                out.push_back(UiEvent::TogglePalette);
                self.redraw = true;
                return;
            }
            if screens::theme_editor_active() {
                match key {
                    Key::Backspace => {
                        chrome::theme_editor_backspace();
                        self.redraw = true;
                        return;
                    }
                    Key::Enter => {
                        let _ = chrome::commit_theme_token();
                        theme::apply_draft();
                        self.redraw = true;
                        return;
                    }
                    Key::Char(ch) if chrome::theme_editor_char(ch) => {
                        self.redraw = true;
                        return;
                    }
                    _ => {}
                }
            }
            if key == Key::Escape
                && (screens::settings_open()
                    || screens::error_log_open()
                    || screens::context_open())
            {
                screens::close_overlays();
                self.redraw = true;
                return;
            }
            if key == Key::Escape && screens::first_use_open() {
                screens::skip_first_use();
            }
            if let Some(action) = action {
                if action == 23 {
                    screens::handle_design_action(23);
                }
                if action == 21 {
                    self.design_stream_keys_editing = true;
                }
                out.push_back(UiEvent::DesignAction {
                    action,
                    x: 0,
                    y: 0,
                    size: self.design_size,
                });
            }
            return;
        }
        if mods.ctrl {
            if self.config_open
                || self.scene_renaming
                || self.palette_open
                || self.inspector_text_focus
            {
                return;
            }
            let event = match key {
                Key::Char('z' | 'Z') if mods.shift => Some(UiEvent::RedoGraph),
                Key::Char('z' | 'Z') => Some(UiEvent::UndoGraph),
                Key::Char('y' | 'Y') => Some(UiEvent::RedoGraph),
                Key::Char('s' | 'S') => Some(UiEvent::SaveLayout),
                Key::Char('f' | 'F') => Some(UiEvent::TogglePalette),
                Key::Char('g' | 'G') => Some(UiEvent::GroupSelectedNodes),
                _ => None,
            };
            if let Some(event) = event {
                out.push_back(event);
                self.redraw = true;
            }
            return;
        }
        if self.config_open {
            match key {
                Key::Escape => out.push_back(UiEvent::CloseConfig),
                Key::Char(ch) if self.text_focus => {
                    out.push_back(UiEvent::Config(ConfigAction::Char(ch)));
                }
                Key::Backspace if self.text_focus => {
                    out.push_back(UiEvent::Config(ConfigAction::Backspace));
                }
                _ => {}
            }
            self.redraw = true;
            return;
        }
        // A scene rename field owns typed characters until Enter/ESC commits.
        if self.scene_renaming {
            match key {
                Key::Char(ch) => {
                    out.push_back(UiEvent::SceneRenameChar(ch));
                    self.redraw = true;
                    return;
                }
                Key::Backspace => {
                    out.push_back(UiEvent::SceneRenameBackspace);
                    self.redraw = true;
                    return;
                }
                Key::Enter | Key::Escape => {
                    out.push_back(UiEvent::SceneRenameCommit);
                    self.redraw = true;
                    return;
                }
                _ => {}
            }
        }
        if mods.shift && matches!(key, Key::Char(' ')) {
            let (cx, cy) = chrome::snapshot().cursor;
            chrome::open_search(cx, cy);
            if !self.palette_open {
                out.push_back(UiEvent::TogglePalette);
            }
            self.redraw = true;
            return;
        }
        // The open palette owns typed characters for its search query.
        if self.palette_open {
            match key {
                Key::Char(ch) => {
                    out.push_back(UiEvent::PaletteChar(ch));
                    self.redraw = true;
                    return;
                }
                Key::Backspace => {
                    out.push_back(UiEvent::PaletteBackspace);
                    self.redraw = true;
                    return;
                }
                Key::Escape | Key::Tab => {
                    out.push_back(UiEvent::TogglePalette);
                    chrome::close_search();
                    if key == Key::Tab {
                        chrome::toggle_library();
                    }
                    self.redraw = true;
                    return;
                }
                Key::Digit1 | Key::Digit2 => {
                    out.push_back(UiEvent::PaletteChar(if key == Key::Digit1 {
                        '1'
                    } else {
                        '2'
                    }));
                    self.redraw = true;
                    return;
                }
                _ => {}
            }
        }
        // A focused inspector field owns typed characters until ESC blurs it.
        if self.inspector_text_focus {
            match key {
                Key::Char(ch) => {
                    out.push_back(UiEvent::InspectorChar(ch));
                    self.redraw = true;
                    return;
                }
                Key::Backspace => {
                    out.push_back(UiEvent::InspectorBackspace);
                    self.redraw = true;
                    return;
                }
                Key::Escape => {
                    out.push_back(UiEvent::BlurInspector);
                    self.redraw = true;
                    return;
                }
                _ => {}
            }
        }
        match key {
            Key::Escape if theme::menu_open() => {
                theme::close_menu();
                self.redraw = true;
                return;
            }
            Key::Escape if chrome::snapshot().codec_menu_open => {
                chrome::close_codec_menu();
                self.redraw = true;
                return;
            }
            Key::Escape => out.push_back(UiEvent::Quit),
            Key::F1 => out.push_back(UiEvent::SaveLayout),
            Key::F2 => out.push_back(UiEvent::ToggleDither),
            Key::F3 => out.push_back(UiEvent::ToggleNoise),
            Key::F4 => out.push_back(UiEvent::ToggleMock),
            Key::F5 => out.push_back(if self.recording {
                UiEvent::StopRecording
            } else {
                UiEvent::StartRecording
            }),
            Key::Digit1 => out.push_back(UiEvent::SelectCanvas(1)),
            Key::Digit2 => out.push_back(UiEvent::SelectCanvas(2)),
            Key::F6 => out.push_back(UiEvent::StudioCut),
            Key::Tab => {
                chrome::toggle_library();
                if self.palette_open {
                    out.push_back(UiEvent::TogglePalette);
                    chrome::close_search();
                }
            }
            Key::Char('z') => out.push_back(UiEvent::UndoGraph),
            Key::Char('y') => out.push_back(UiEvent::RedoGraph),
            Key::Delete => out.push_back(UiEvent::DeleteSelectedNodes),
            Key::Enter | Key::Backspace | Key::Char(_) => {}
        }
        self.redraw = true;
    }

    /// A window-server repaint request (expose/configure on X11, WM_SIZE on
    /// Win32).
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub(crate) fn request_redraw(&mut self) {
        self.redraw = true;
    }
}

/// Graph-local rectangle of the node, including the unclipped drag origin.
#[cfg(test)]
mod tests {
    #[test]
    fn stream_keys_capture_immediately_and_windows_printable_keys_are_not_duplicated() {
        use super::{Interaction, Key, Modifiers};
        use crate::UiEvent;
        let mut input = Interaction::new();
        input.set_design_mode(true, [1280, 720]);
        let mut events = std::collections::VecDeque::new();
        input.win32_key_down(Key::F3, Modifiers::default(), &mut events);
        assert!(matches!(
            events.pop_front(),
            Some(UiEvent::DesignAction { action: 21, .. })
        ));
        input.win32_key_down(Key::Digit1, Modifiers::default(), &mut events);
        input.key(Key::Char('1'), &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::InspectorChar('1')));
        assert!(events.is_empty());
        input.key_with(
            Key::Char('s'),
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
            &mut events,
        );
        assert!(events.is_empty());
        for (key, action) in [(Key::Tab, 265), (Key::Enter, 260), (Key::Escape, 24)] {
            input.key(key, &mut events);
            assert!(
                matches!(events.pop_front(), Some(UiEvent::DesignAction { action: actual, .. }) if actual == action)
            );
        }
        input.key(Key::Char('b'), &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::InspectorChar('b')));
        input.set_design_stream_keys_editing(false);
        input.key(Key::Char('b'), &mut events);
        assert!(matches!(
            events.pop_front(),
            Some(UiEvent::DesignAction { action: 68, .. })
        ));
    }

    #[test]
    fn oauth_form_keyboard_selects_fields_without_studio_shortcuts() {
        let mut interaction = super::Interaction::new();
        interaction.set_design_mode(true, [1280, 720]);
        interaction.set_design_oauth_editing(true);
        let mut events = std::collections::VecDeque::new();
        interaction.key(super::Key::Char('b'), &mut events);
        assert_eq!(events.pop_front(), Some(crate::UiEvent::InspectorChar('b')));
        interaction.key(super::Key::Backspace, &mut events);
        assert_eq!(events.pop_front(), Some(crate::UiEvent::InspectorBackspace));
        interaction.key_with(
            super::Key::Char('z'),
            super::Modifiers {
                ctrl: true,
                ..Default::default()
            },
            &mut events,
        );
        interaction.key(super::Key::F4, &mut events);
        assert!(events.is_empty());
        for (key, action) in [
            (super::Key::Tab, 210),
            (super::Key::Enter, 208),
            (super::Key::Escape, 24),
        ] {
            interaction.key(key, &mut events);
            assert_eq!(
                events.pop_front(),
                Some(crate::UiEvent::DesignAction {
                    action,
                    x: 0,
                    y: 0,
                    size: [1280, 720]
                })
            );
        }
    }

    #[test]
    fn blood_lut_keyboard_owns_text_and_suppresses_studio_shortcuts() {
        let mut interaction = super::Interaction::new();
        interaction.set_design_mode(true, [1280, 720]);
        interaction.set_design_lut_editing(true);
        let mut events = std::collections::VecDeque::new();
        for (key, expected) in [
            (super::Key::Char('b'), crate::UiEvent::InspectorChar('b')),
            (super::Key::Digit1, crate::UiEvent::InspectorChar('1')),
            (super::Key::Digit2, crate::UiEvent::InspectorChar('2')),
            (super::Key::Backspace, crate::UiEvent::InspectorBackspace),
        ] {
            interaction.key(key, &mut events);
            assert_eq!(events.pop_front(), Some(expected));
        }
        for key in [
            super::Key::Char('z'),
            super::Key::Digit1,
            super::Key::Digit2,
        ] {
            for mods in [
                super::Modifiers {
                    ctrl: true,
                    ..Default::default()
                },
                super::Modifiers {
                    alt: true,
                    ..Default::default()
                },
            ] {
                interaction.key_with(key, mods, &mut events);
                assert!(events.is_empty());
            }
        }
        for (key, action) in [(super::Key::Enter, 96), (super::Key::Escape, 24)] {
            interaction.key(key, &mut events);
            assert_eq!(
                events.pop_front(),
                Some(crate::UiEvent::DesignAction {
                    action,
                    x: 0,
                    y: 0,
                    size: [1280, 720],
                })
            );
        }
    }

    use super::*;
    use liucast_graph::{NodeKind, WidgetNodeKind};
    use liucast_ui_core::{InspectorControl, PaletteCategory, UiCore, UiCoreEvent, UiModuleKind};

    fn hitmap_for(core: &UiCore) -> HitMap {
        let snapshot = crate::UiSnapshot::from_core(core);
        super::super::render_ui(&snapshot).hitmap
    }

    fn center_of(hitmap: &HitMap, hit: UiHit) -> (i32, i32) {
        let region = hitmap
            .regions
            .iter()
            .find(|region| region.hit == hit)
            .unwrap_or_else(|| panic!("missing hit region {hit:?}"));
        (
            (region.rect.x + region.rect.width / 2.0) as i32,
            (region.rect.y + region.rect.height / 2.0) as i32,
        )
    }

    fn graph_core() -> UiCore {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        core
    }

    #[test]
    fn record_button_toggles_between_start_and_stop() {
        let core = UiCore::default();
        let hitmap = hitmap_for(&core);
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        let (x, y) = center_of(&hitmap, UiHit::Record);
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::StartRecording));
        interaction.sync(true, false, false, false, ViewMode::Rapido);
        let (x, y) = center_of(&hitmap, UiHit::Record);
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::StopRecording));
    }

    #[test]
    fn studio_control_shortcuts_respect_text_and_modal_focus() {
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        for (key, shift, expected) in [
            ('z', false, UiEvent::UndoGraph),
            ('z', true, UiEvent::RedoGraph),
            ('y', false, UiEvent::RedoGraph),
            ('s', false, UiEvent::SaveLayout),
            ('f', false, UiEvent::TogglePalette),
        ] {
            interaction.key_with(Key::Char(key), Modifiers { shift, ..ctrl }, &mut events);
            assert_eq!(events.pop_front(), Some(expected));
        }
        for focus in 0..4 {
            interaction.config_open = focus == 0;
            interaction.scene_renaming = focus == 1;
            interaction.palette_open = focus == 2;
            interaction.inspector_text_focus = focus == 3;
            interaction.key_with(Key::Char('z'), ctrl, &mut events);
            assert!(events.is_empty());
        }
    }

    #[test]
    fn emit_button_toggles_between_emit_and_stop() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::ToggleModule(UiModuleKind::Twitch))
            .unwrap();
        let hitmap = hitmap_for(&core);
        assert!(hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Emit));
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        let (x, y) = center_of(&hitmap, UiHit::Emit);
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::Emit));
        interaction.sync(false, true, false, false, ViewMode::Rapido);
        let (x, y) = center_of(&hitmap, UiHit::Emit);
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::StopEmit));
    }

    #[test]
    fn mixer_mute_buttons_map_to_audio_channels() {
        let core = UiCore::default();
        let hitmap = hitmap_for(&core);
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        let center = |hit: UiHit| -> (i32, i32) {
            let region = hitmap
                .regions
                .iter()
                .find(|region| region.hit == hit)
                .unwrap_or_else(|| panic!("missing region for {hit:?}"));
            (
                (region.rect.x + region.rect.width / 2.0) as i32,
                (region.rect.y + region.rect.height / 2.0) as i32,
            )
        };
        let (x, y) = center(UiHit::MuteMic);
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::ToggleMute(AudioChannel::Mic))
        );
        let (x, y) = center(UiHit::MuteSystem);
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::ToggleMute(AudioChannel::System))
        );
        let (x, y) = center(UiHit::MuteMaster);
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::ToggleMute(AudioChannel::Master))
        );
        let (x, y) = center(UiHit::Solo(AudioChannel::Mic));
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::ToggleSolo(AudioChannel::Mic))
        );
        let (x, y) = center(UiHit::GainDown(AudioChannel::Master));
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::ChannelGainDelta {
                channel: AudioChannel::Master,
                delta: -1,
            })
        );
        let (x, y) = center(UiHit::GainUp(AudioChannel::Master));
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::ChannelGainDelta {
                channel: AudioChannel::Master,
                delta: 1,
            })
        );
    }

    #[test]
    fn tab_opens_palette_and_f6_cuts_without_switching_view() {
        assert_eq!(Key::from_x11_keysym(0xff09), Some(Key::Tab));
        assert_eq!(Key::from_x11_keysym(0xffc3), Some(Key::F6));
        assert_eq!(Key::from_win32_vk(0x09), Some(Key::Tab));
        assert_eq!(Key::from_win32_vk(0x75), Some(Key::F6));
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        interaction.key(Key::Tab, &mut events);
        assert!(chrome::snapshot().library_collapsed);
        assert!(events.is_empty());
        interaction.sync(false, false, false, false, ViewMode::Nodos);
        interaction.key(Key::F6, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::StudioCut));
        assert!(events.is_empty());
    }

    #[test]
    fn empty_graph_canvas_click_cancels_a_pending_link() {
        use liucast_ui_core::graph::Graph;
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        core.apply(UiCoreEvent::BeginLink {
            node: 5,
            port: 0,
            out: true,
        })
        .unwrap();
        assert!(core.snapshot().link_source.is_some());
        // Build a hitmap from a graph whose nodes are all moved away so the
        // click lands on empty canvas.
        let snapshot = super::super::UiSnapshot::from_core(&core);
        let rendered = super::super::render_ui(&snapshot);
        let graph_panel = rendered.hitmap.graph_panel;
        assert!(graph_panel.width > 0.0);
        let _ = Graph::default();
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        interaction.sync(false, false, false, false, ViewMode::Nodos);
        // Bottom-right corner of the graph panel has no node or port hits.
        let x = (graph_panel.x + graph_panel.width - 2.0) as i32;
        let y = (graph_panel.y + graph_panel.height - 2.0) as i32;
        assert_eq!(rendered.hitmap.hit(x, y), None);
        interaction.pointer_down(&rendered.hitmap, x, y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::CancelLink));
        // The same press also opens a marquee box starting at the pointer.
        let gx = x - graph_panel.x.round() as i32;
        let gy = y - graph_panel.y.round() as i32;
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::BeginMarquee { x: gx, y: gy })
        );
    }

    #[test]
    fn modifier_clicks_toggle_selection_disconnect_and_ports() {
        let core = graph_core();
        let hitmap = hitmap_for(&core);
        let mut interaction = Interaction::new();
        interaction.sync(false, false, false, false, ViewMode::Nodos);
        let mut events = VecDeque::new();
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        // Shift+click and Ctrl+click add nodes to the selection set without
        // selecting alone or starting a drag.
        for (hit, modifiers) in [(UiHit::GraphNode(1), shift), (UiHit::GraphNode(3), ctrl)] {
            let (x, y) = center_of(&hitmap, hit);
            interaction.pointer_down_with(&hitmap, x, y, modifiers, &mut events);
            assert!(
                events.len() == 1,
                "expected only a selection event, got {events:?}"
            );
            assert!(matches!(
                events.pop_front(),
                Some(UiEvent::ToggleNodeSelection(_))
            ));
        }
        // Alt+click on a node disconnects every cable of that node.
        let (x, y) = center_of(&hitmap, UiHit::GraphNode(1));
        interaction.pointer_down_with(&hitmap, x, y, alt, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::DisconnectNode(1)));
        assert!(events.is_empty());
        // Alt+click on a port disconnects that port (out and in).
        let (ox, oy) = center_of(&hitmap, UiHit::GraphPortOut { node: 1, port: 0 });
        interaction.pointer_down_with(&hitmap, ox, oy, alt, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::DisconnectPort {
                node: 1,
                port: 0,
                out: true
            })
        );
        let (ix, iy) = center_of(&hitmap, UiHit::GraphPortIn { node: 4, port: 0 });
        interaction.pointer_down_with(&hitmap, ix, iy, alt, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::DisconnectPort {
                node: 4,
                port: 0,
                out: false
            })
        );
        interaction.pointer_down_with(&hitmap, ix, iy, ctrl, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::StudioControl(
                liucast_ui_core::StudioControl::PinInput { node: 4, port: 0 }
            ))
        );
        assert!(events.is_empty());
    }

    #[test]
    fn splitter_drag_changes_only_the_active_panel() {
        let hitmap = hitmap_for(&graph_core());
        let hit = hitmap
            .regions
            .iter()
            .find_map(|region| match region.hit {
                hit @ UiHit::PanelResize { axis: 1, .. } => Some(hit),
                _ => None,
            })
            .unwrap();
        let UiHit::PanelResize { left, monitors, .. } = hit else {
            unreachable!()
        };
        let (x, y) = center_of(&hitmap, hit);
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        interaction.pointer_down(&hitmap, x, y, &mut events);
        interaction.pointer_move(&hitmap, hitmap.window.0 - 151, y, &mut events);
        assert!(matches!(events.pop_front(), Some(UiEvent::SetStudioPanels {
            left: actual_left, right: 151, monitors: actual_monitors,
        }) if actual_left == left && actual_monitors == monitors));
        assert!(events.is_empty());
    }

    #[test]
    fn empty_canvas_drag_emits_marquee_begin_update_and_end() {
        let core = graph_core();
        let hitmap = hitmap_for(&core);
        let mut interaction = Interaction::new();
        interaction.sync(false, false, false, false, ViewMode::Nodos);
        let mut events = VecDeque::new();
        // (10, 250) graph-local lands on empty canvas below the preset nodes.
        let local_x = 10;
        let local_y = hitmap.graph_panel.height as i32 - 20;
        let px = hitmap.graph_panel.x as i32 + local_x;
        let py = hitmap.graph_panel.y as i32 + local_y;
        assert_eq!(hitmap.hit(px, py), None);
        interaction.pointer_down(&hitmap, px, py, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::CancelLink));
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::BeginMarquee {
                x: local_x,
                y: local_y
            })
        );
        interaction.pointer_move(&hitmap, px - 80, py - 60, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::UpdateMarquee {
                x: local_x - 80,
                y: local_y - 60
            })
        );
        interaction.pointer_up(&mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::EndMarquee));
    }

    #[test]
    fn palette_category_search_snap_and_add_are_hittable() {
        let mut core = graph_core();
        let hitmap = hitmap_for(&core);
        let mut interaction = Interaction::new();
        interaction.sync(false, false, false, false, ViewMode::Nodos);
        let mut events = VecDeque::new();
        let (cat_x, cat_y) = center_of(
            &hitmap,
            UiHit::GraphPaletteCategory(PaletteCategory::Widget),
        );
        interaction.pointer_down(&hitmap, cat_x, cat_y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::SetPaletteCategory(PaletteCategory::Widget))
        );
        let (sx, sy) = center_of(&hitmap, UiHit::GraphSnap);
        interaction.pointer_down(&hitmap, sx, sy, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::ToggleSnapGrid));
        let (search_x, search_y) = center_of(&hitmap, UiHit::GraphSearch);
        interaction.pointer_down(&hitmap, search_x, search_y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::TogglePalette));

        // Open the palette with a query and render its result rows.
        core.apply(UiCoreEvent::SetPaletteCategory(PaletteCategory::Widget))
            .unwrap();
        for ch in "chat".chars() {
            core.apply(UiCoreEvent::PaletteChar(ch)).unwrap();
        }
        let hitmap = hitmap_for(&core);
        interaction.sync_flags(true, false, false);
        // Typing goes to the palette query while it is open.
        interaction.key(Key::Char('x'), &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::PaletteChar('x')));
        interaction.key(Key::Backspace, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::PaletteBackspace));
        interaction.key(Key::Escape, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::TogglePalette));
        let (rx, ry) = center_of(
            &hitmap,
            UiHit::GraphPaletteAdd(NodeKind::Widget(WidgetNodeKind::Chat)),
        );
        interaction.pointer_down(&hitmap, rx, ry, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::PaletteAdd(NodeKind::Widget(WidgetNodeKind::Chat)))
        );
    }

    #[test]
    fn inspector_controls_and_keyboard_focus_map_to_events() {
        let mut core = graph_core();
        core.apply(UiCoreEvent::SelectNode(2)).unwrap();
        let hitmap = hitmap_for(&core);
        let mut interaction = Interaction::new();
        interaction.sync(false, false, false, false, ViewMode::Nodos);
        let mut events = VecDeque::new();
        let (inc_x, inc_y) = center_of(
            &hitmap,
            UiHit::InspectorRow(InspectorControl::Gain, InspectorRowAction::Inc),
        );
        interaction.pointer_down(&hitmap, inc_x, inc_y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::NodeParamStep {
                node: 2,
                control: InspectorControl::Gain,
                delta: 1
            })
        );
        let (dec_x, dec_y) = center_of(
            &hitmap,
            UiHit::InspectorRow(InspectorControl::Gain, InspectorRowAction::Dec),
        );
        interaction.pointer_down(&hitmap, dec_x, dec_y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::NodeParamStep {
                node: 2,
                control: InspectorControl::Gain,
                delta: -1
            })
        );
        let (mute_x, mute_y) = center_of(
            &hitmap,
            UiHit::InspectorRow(InspectorControl::Mute, InspectorRowAction::Toggle),
        );
        interaction.pointer_down(&hitmap, mute_x, mute_y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::NodeParamToggle {
                node: 2,
                control: InspectorControl::Mute
            })
        );

        // Output node: the ingest field focuses and owns typed characters.
        core.apply(UiCoreEvent::SelectNode(4)).unwrap();
        let hitmap = hitmap_for(&core);
        let (field_x, field_y) = center_of(
            &hitmap,
            UiHit::InspectorRow(InspectorControl::Ingest, InspectorRowAction::Focus),
        );
        interaction.pointer_down(&hitmap, field_x, field_y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::NodeParamTextFocus {
                node: 4,
                control: InspectorControl::Ingest
            })
        );
        interaction.sync_flags(false, true, false);
        interaction.key(Key::Char('z'), &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::InspectorChar('z')));
        interaction.key(Key::Backspace, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::InspectorBackspace));
        interaction.key(Key::Escape, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::BlurInspector));
        // Once blurred, ESC quits again and Delete deletes selected nodes.
        interaction.sync_flags(false, false, false);
        interaction.key(Key::Delete, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::DeleteSelectedNodes));
        interaction.key(Key::Escape, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::Quit));
        assert_eq!(Key::from_x11_keysym(0xffff), Some(Key::Delete));
        assert_eq!(Key::from_win32_vk(0x2e), Some(Key::Delete));
    }

    #[test]
    fn scene_renaming_owns_characters_and_enter_commits() {
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        interaction.sync_flags(false, false, true);
        interaction.key(Key::Char('A'), &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::SceneRenameChar('A')));
        interaction.key(Key::Backspace, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::SceneRenameBackspace));
        // Enter commits instead of triggering the global no-op.
        interaction.key(Key::Enter, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::SceneRenameCommit));
        // ESC also commits (never quits the app while renaming).
        interaction.key(Key::Escape, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::SceneRenameCommit));
        assert_eq!(Key::from_x11_keysym(0xff0d), Some(Key::Enter));
        assert_eq!(Key::from_win32_vk(0x0d), Some(Key::Enter));
        // Once the fields are blurred, ESC quits again.
        interaction.sync_flags(false, false, false);
        interaction.key(Key::Escape, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::Quit));
    }

    #[test]
    fn keys_map_escape_and_function_shortcuts() {
        assert_eq!(Key::from_x11_keysym(0xff1b), Some(Key::Escape));
        assert_eq!(Key::from_x11_keysym(0xff08), Some(Key::Backspace));
        assert_eq!(Key::from_x11_keysym(0x41), Some(Key::Char('A')));
        assert_eq!(Key::from_x11_keysym(0x31), Some(Key::Digit1));
        assert_eq!(Key::from_win32_vk(0x74), Some(Key::F5));
        assert_eq!(Key::from_win32_vk(0x08), Some(Key::Backspace));
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        interaction.key(Key::F2, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::ToggleDither));
        interaction.key(Key::Escape, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::Quit));
    }
}
