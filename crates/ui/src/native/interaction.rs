//! Platform-independent pointer/keyboard interaction state shared by the
//! native window backends. Backends translate raw window-server events into
//! window pixels and key identifiers, then feed them here; the resulting
//! [`UiEvent`]s are what `liucast-app` applies to `UiCore`.

use std::collections::VecDeque;

use liucast_core::Point;
use liucast_ui_core::{AudioChannel, ConfigAction, InspectorControl, ViewMode};

use super::{HitMap, InspectorRowAction, UiHit};
use crate::UiEvent;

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
    DesignResize(u32),
    Panels {
        left: u16,
        right: u16,
        monitors: u16,
        axis: u8,
    },
    Drag,
    Resize {
        widget: u64,
        origin_x: f64,
        origin_y: f64,
    },
    /// Moves a graph node; the offset is the pointer position inside the node
    /// box in graph-local pixels, so the node never jumps to the cursor.
    DragNode {
        node: u64,
        off_x: i32,
        off_y: i32,
    },
    /// Moves every node of a multi-selection by the same delta, keeping the
    /// relative layout; `origins` holds graph-local positions at press time.
    DragNodes {
        anchor: u64,
        off_x: i32,
        off_y: i32,
        origins: Vec<(u64, i32, i32)>,
    },
    /// Marquee box selection over empty graph canvas.
    Marquee,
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
        let (x, y) = clamp_window(hitmap, x, y);
        let Some(hit) = hitmap.hit(x, y) else {
            // Clicking empty graph canvas cancels a pending link and starts a
            // marquee box that selects intersecting nodes on release.
            if hitmap.graph_panel.width > 0.0
                && hitmap
                    .graph_panel
                    .contains(Point::new(f64::from(x), f64::from(y)))
            {
                let (gx, gy) = hitmap.to_graph(x, y);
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
        match hit {
            UiHit::Design(action) => {
                if action == 21 {
                    self.design_stream_keys_editing = true;
                }
                if (50..=52).contains(&action) {
                    self.pointer = Some(PointerAction::DesignResize(action));
                } else {
                    out.push_back(UiEvent::DesignAction {
                        action,
                        x: x as u32,
                        y: y as u32,
                        size: self.design_size,
                    });
                }
            }
            UiHit::StudioCut => out.push_back(UiEvent::StudioCut),
            UiHit::SourceNode(id) => out.push_back(UiEvent::SelectNode(id)),
            UiHit::Setup(open) => out.push_back(UiEvent::ShowStudioSetup(open)),
            UiHit::SidebarPage { scenes, sources } => {
                out.push_back(UiEvent::SetStudioSidebar { scenes, sources })
            }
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
            UiHit::ToggleDither => out.push_back(UiEvent::ToggleDither),
            UiHit::ToggleNoise => out.push_back(UiEvent::ToggleNoise),
            UiHit::ToggleMock => out.push_back(UiEvent::ToggleMock),
            UiHit::SaveLayout => out.push_back(UiEvent::SaveLayout),
            UiHit::AddWidget(kind) => out.push_back(UiEvent::AddWidget(kind)),
            UiHit::SelectModule(kind) => out.push_back(UiEvent::SelectModule(kind)),
            UiHit::ModuleConfig(kind) => out.push_back(UiEvent::OpenConfigModule(kind)),
            UiHit::ModuleToggle(kind) => out.push_back(UiEvent::ToggleModule(kind)),
            UiHit::Scene(id) => out.push_back(UiEvent::SelectScene(id)),
            UiHit::LayerUp(id) => out.push_back(UiEvent::LayerUp(id)),
            UiHit::LayerDown(id) => out.push_back(UiEvent::LayerDown(id)),
            UiHit::LayerVisible(id) => out.push_back(UiEvent::LayerToggleVisible(id)),
            UiHit::LayerLock(id) => out.push_back(UiEvent::LayerToggleLock(id)),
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
            UiHit::ConfigFocusText => out.push_back(UiEvent::Config(ConfigAction::FocusText)),
            UiHit::ConfigWidgetSize(delta) => {
                out.push_back(UiEvent::Config(ConfigAction::WidgetSizeDelta(delta)));
            }
            UiHit::ConfigWidgetOpacity(delta) => {
                out.push_back(UiEvent::Config(ConfigAction::WidgetOpacityDelta(delta)));
            }
            UiHit::ConfigSafeSnap => {
                out.push_back(UiEvent::Config(ConfigAction::WidgetSafeSnapToggle));
            }
            UiHit::ConfigOutputFormat => {
                out.push_back(UiEvent::Config(ConfigAction::OutputFormatToggle));
            }
            UiHit::ConfigOutputBitrate(delta) => {
                out.push_back(UiEvent::Config(ConfigAction::OutputBitrateDelta(delta)));
            }
            UiHit::Widget { id } => {
                out.push_back(UiEvent::SelectWidget(id));
                // Only canvas widgets start a drag; layer rows in the left
                // panel merely select. `WidgetCanvas::begin_drag` stores the
                // pointer offset itself and `drag_to` expects raw canvas
                // pointer coordinates, so `DragTo` must not add it again.
                if hitmap
                    .canvas_screen
                    .contains(Point::new(f64::from(x), f64::from(y)))
                {
                    if let Some((cx, cy)) = hitmap.to_canvas(x, y) {
                        out.push_back(UiEvent::BeginDrag {
                            widget: id,
                            x: cx,
                            y: cy,
                        });
                        self.pointer = Some(PointerAction::Drag);
                    }
                }
            }
            UiHit::Grip { id } => {
                out.push_back(UiEvent::SelectWidget(id));
                if let Some((rx, ry)) = widget_canvas_origin(hitmap, id) {
                    self.pointer = Some(PointerAction::Resize {
                        widget: id,
                        origin_x: rx,
                        origin_y: ry,
                    });
                }
            }
            UiHit::ViewMode(mode) => out.push_back(UiEvent::SetViewMode(mode)),
            UiHit::GraphPreset => out.push_back(UiEvent::ApplyGraphPreset),
            UiHit::GraphNode(id) => {
                if mods.alt {
                    // Alt+click: quick disconnect of every cable on the node.
                    out.push_back(UiEvent::DisconnectNode(id));
                } else if mods.shift || mods.ctrl {
                    // Ctrl/Shift+click: add or remove from the selection set.
                    out.push_back(UiEvent::ToggleNodeSelection(id));
                } else if hitmap.selected_nodes.len() > 1 && hitmap.selected_nodes.contains(&id) {
                    // Drag the whole selection as one rigid group.
                    if let Some((nx, ny, nw, nh)) = graph_node_rect(hitmap, id) {
                        let (gx, gy) = hitmap.to_graph(x, y);
                        let off_x = gx - nx;
                        let off_y = gy - ny;
                        if off_x >= 0 && off_y >= 0 && off_x < nw && off_y < nh {
                            let origins: Vec<(u64, i32, i32)> = hitmap
                                .selected_nodes
                                .iter()
                                .filter_map(|selected| {
                                    hitmap
                                        .graph_nodes
                                        .iter()
                                        .find(|(node, _, _)| node == selected)
                                        .map(|(node, gx, gy)| (*node, *gx, *gy))
                                })
                                .collect();
                            self.pointer = Some(PointerAction::DragNodes {
                                anchor: id,
                                off_x,
                                off_y,
                                origins,
                            });
                        }
                    }
                } else {
                    out.push_back(UiEvent::SelectNode(id));
                    if let Some((nx, ny, nw, nh)) = graph_node_rect(hitmap, id) {
                        let (gx, gy) = hitmap.to_graph(x, y);
                        let off_x = gx - nx;
                        let off_y = gy - ny;
                        if off_x >= 0 && off_y >= 0 && off_x < nw && off_y < nh {
                            self.pointer = Some(PointerAction::DragNode {
                                node: id,
                                off_x,
                                off_y,
                            });
                        }
                    }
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
                } else {
                    out.push_back(UiEvent::CompleteLink {
                        node,
                        port,
                        out: false,
                    });
                }
            }
            UiHit::GraphSubgraph(id) => out.push_back(UiEvent::ToggleSubgraph(id)),
            UiHit::NodeBypass(node) => out.push_back(UiEvent::ToggleNodeBypass(node)),
            UiHit::NodeMute(node) => out.push_back(UiEvent::ToggleNodeMute(node)),
            UiHit::NodeSolo(node) => out.push_back(UiEvent::ToggleNodeSolo(node)),
            UiHit::GraphSnap => out.push_back(UiEvent::ToggleSnapGrid),
            UiHit::GraphSearch => out.push_back(UiEvent::TogglePalette),
            UiHit::GraphPaletteCategory(category) => {
                out.push_back(UiEvent::SetPaletteCategory(category));
            }
            UiHit::GraphPaletteAdd(kind) => out.push_back(UiEvent::PaletteAdd(kind)),
            UiHit::AddNode(kind) => out.push_back(UiEvent::PaletteAdd(kind)),
            UiHit::SceneAdd => out.push_back(UiEvent::CreateScene),
            UiHit::SceneDup(id) => out.push_back(UiEvent::DuplicateScene(id)),
            UiHit::SceneRename(id) => out.push_back(UiEvent::BeginRenameScene(id)),
            UiHit::LayerLink(id) => match hitmap.selected_node {
                Some(node) => out.push_back(UiEvent::LinkLayerNode { widget: id, node }),
                None => out.push_back(UiEvent::UnlinkLayerNode(id)),
            },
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
                            out.push_back(UiEvent::NodeParamTextFocus { node, control });
                        }
                        InspectorRowAction::Trigger => {
                            out.push_back(UiEvent::NodeParamTrigger { node, control });
                        }
                    }
                }
            }
            UiHit::InspectorDec(control) => {
                if let Some(node) = hitmap.inspector_node {
                    match control {
                        InspectorControl::Crop => {
                            out.push_back(UiEvent::NodeCropDelta { node, delta: -5 });
                        }
                        InspectorControl::Scale => {
                            out.push_back(UiEvent::NodeScaleDelta { node, delta: -1 });
                        }
                        InspectorControl::Gain => {
                            out.push_back(UiEvent::NodeGainDelta { node, delta: -1 });
                        }
                        _ => {}
                    }
                }
            }
            UiHit::InspectorInc(control) => {
                if let Some(node) = hitmap.inspector_node {
                    match control {
                        InspectorControl::Crop => {
                            out.push_back(UiEvent::NodeCropDelta { node, delta: 5 });
                        }
                        InspectorControl::Scale => {
                            out.push_back(UiEvent::NodeScaleDelta { node, delta: 1 });
                        }
                        InspectorControl::Gain => {
                            out.push_back(UiEvent::NodeGainDelta { node, delta: 1 });
                        }
                        _ => {}
                    }
                }
            }
            UiHit::InspectorToggle(control) => {
                if let Some(node) = hitmap.inspector_node {
                    match control {
                        InspectorControl::Mute => {
                            out.push_back(UiEvent::ToggleNodeParamMute(node));
                        }
                        InspectorControl::Mock => out.push_back(UiEvent::ToggleNodeMock(node)),
                        _ => {}
                    }
                }
            }
            UiHit::InspectorFocus(control) => {
                if let Some(node) = hitmap.inspector_node {
                    match control {
                        InspectorControl::Text => {
                            out.push_back(UiEvent::ToggleNodeTextFocus(node));
                        }
                        InspectorControl::Ingest => {
                            out.push_back(UiEvent::ToggleNodeIngestFocus(node));
                        }
                        _ => {}
                    }
                }
            }
        }
        self.redraw = true;
    }

    pub(crate) fn pointer_move(
        &mut self,
        hitmap: &HitMap,
        x: i32,
        y: i32,
        out: &mut VecDeque<UiEvent>,
    ) {
        let Some(action) = &self.pointer else {
            return;
        };
        let (x, y) = clamp_window(hitmap, x, y);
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
            out.push_back(UiEvent::SetStudioPanels {
                left: if *axis == 0 {
                    (x - 17).clamp(148, hitmap.window.0 / 4) as u16
                } else {
                    *left
                },
                right: if *axis == 1 {
                    (hitmap.window.0 - x - 23).clamp(180, hitmap.window.0 / 4) as u16
                } else {
                    *right
                },
                monitors: if *axis == 2 {
                    (y - 50).clamp(130, hitmap.window.1 / 3) as u16
                } else {
                    *monitors
                },
            });
            self.redraw = true;
            return;
        }
        if let PointerAction::DragNode { node, off_x, off_y } = action {
            let (gx, gy) = hitmap.to_graph(x, y);
            let (gx, gy) = (gx - off_x, gy - off_y);
            out.push_back(UiEvent::MoveNode {
                node: *node,
                x: gx.max(0),
                y: gy.max(0),
            });
            self.redraw = true;
            return;
        }
        if let PointerAction::DragNodes {
            anchor,
            off_x,
            off_y,
            origins,
        } = action
        {
            let (gx, gy) = hitmap.to_graph(x, y);
            let (gx, gy) = (gx - off_x, gy - off_y);
            let Some((_, anchor_x, anchor_y)) =
                origins.iter().find(|(node, _, _)| node == anchor).copied()
            else {
                return;
            };
            let dx = gx - anchor_x;
            let dy = gy - anchor_y;
            let positions: Vec<(u64, i32, i32)> = origins
                .iter()
                .map(|(node, ox, oy)| (*node, (ox + dx).max(0), (oy + dy).max(0)))
                .collect();
            out.push_back(UiEvent::MoveNodes(positions));
            self.redraw = true;
            return;
        }
        if let PointerAction::Marquee = action {
            let (gx, gy) = hitmap.to_graph(x, y);
            out.push_back(UiEvent::UpdateMarquee { x: gx, y: gy });
            self.redraw = true;
            return;
        }
        let Some((cx, cy)) = hitmap.to_canvas(x, y) else {
            return;
        };
        match action {
            PointerAction::Drag => out.push_back(UiEvent::DragTo { x: cx, y: cy }),
            PointerAction::Resize {
                widget,
                origin_x,
                origin_y,
            } => out.push_back(UiEvent::ResizeWidget {
                widget: *widget,
                width: (cx - origin_x).max(16.0),
                height: (cy - origin_y).max(16.0),
            }),
            PointerAction::DragNode { .. }
            | PointerAction::DragNodes { .. }
            | PointerAction::Marquee
            | PointerAction::Panels { .. }
            | PointerAction::DesignResize(_) => {}
        }
        self.redraw = true;
    }

    pub(crate) fn pointer_up(&mut self, out: &mut VecDeque<UiEvent>) {
        if let Some(action) = self.pointer.take() {
            match action {
                PointerAction::Drag => out.push_back(UiEvent::EndDrag),
                PointerAction::Marquee => out.push_back(UiEvent::EndMarquee),
                PointerAction::DragNode { .. }
                | PointerAction::DragNodes { .. }
                | PointerAction::Resize { .. }
                | PointerAction::Panels { .. }
                | PointerAction::DesignResize(_) => {}
            }
            self.redraw = true;
        }
    }

    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn key(&mut self, key: Key, out: &mut VecDeque<UiEvent>) {
        self.key_with(key, Modifiers::default(), out);
    }

    pub(crate) fn key_with(&mut self, key: Key, mods: Modifiers, out: &mut VecDeque<UiEvent>) {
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
            if mods.ctrl {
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
                Key::Tab => Some(31),
                Key::Char('+') => Some(25),
                Key::Char('-') => Some(26),
                Key::Char('h') => Some(27),
                Key::Char('l') => Some(28),
                Key::Char('b') => Some(68),
                Key::Delete => Some(82),
                _ => None,
            };
            if let Some(action) = action {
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
                Key::Escape => {
                    out.push_back(UiEvent::TogglePalette);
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
            Key::Tab => out.push_back(UiEvent::TogglePalette),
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
fn graph_node_rect(hitmap: &HitMap, id: u64) -> Option<(i32, i32, i32, i32)> {
    if hitmap.graph_panel.width <= 0.0 {
        return None;
    }
    hitmap.graph_nodes.iter().find_map(|(node, x, y)| {
        (*node == id).then_some((*x, *y, super::NODE_WIDTH, super::NODE_HEIGHT))
    })
}

/// Top-left corner of a canvas widget's on-screen rectangle, expressed in
/// canvas pixels, derived from the rendered hit map. Layer rows in the left
/// panel also expose `UiHit::Widget`; those live outside the canvas screen rect
/// and are skipped.
fn widget_canvas_origin(hitmap: &HitMap, id: u64) -> Option<(f64, f64)> {
    let sx = hitmap.canvas_screen.width;
    let sy = hitmap.canvas_screen.height;
    if sx <= 0.0 || sy <= 0.0 {
        return None;
    }
    hitmap.regions.iter().find_map(|region| match region.hit {
        UiHit::Widget { id: found } if found == id => {
            let inside_canvas = region.rect.x >= hitmap.canvas_screen.x - 0.5
                && region.rect.y >= hitmap.canvas_screen.y - 0.5
                && region.rect.x + region.rect.width
                    <= hitmap.canvas_screen.x + hitmap.canvas_screen.width + 0.5
                && region.rect.y + region.rect.height
                    <= hitmap.canvas_screen.y + hitmap.canvas_screen.height + 0.5;
            if !inside_canvas {
                return None;
            }
            Some((
                (region.rect.x - hitmap.canvas_screen.x) / sx * hitmap.canvas_width,
                (region.rect.y - hitmap.canvas_screen.y) / sy * hitmap.canvas_height,
            ))
        }
        _ => None,
    })
}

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
    use liucast_ui_core::{LeftTab, PaletteCategory, UiCore, UiCoreEvent, UiModuleKind};
    use liucast_widget::WidgetKind;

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
        let mut hitmap = hitmap_for(&core);
        assert!(!hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Emit));
        // Keep the event contract covered without exposing an unfinished start control.
        hitmap.regions.push(super::super::HotRegion {
            rect: liucast_core::Rect::new(0.0, 0.0, 20.0, 20.0),
            hit: UiHit::Emit,
        });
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
    fn dragging_a_widget_sends_raw_pointer_coordinates() {
        let mut core = UiCore::default();
        let id = core.add_widget(WidgetKind::Camera).unwrap();
        let hitmap = hitmap_for(&core);
        let widget_region = hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::Widget { id } && region.rect.height > 13.0)
            .unwrap();
        let x = (widget_region.rect.x + widget_region.rect.width / 2.0) as i32;
        let y = (widget_region.rect.y + widget_region.rect.height / 2.0) as i32;
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert!(events.contains(&UiEvent::SelectWidget(id)));
        let begin = events
            .iter()
            .find_map(|event| match event {
                UiEvent::BeginDrag { widget, x, y } if *widget == id => Some((*x, *y)),
                _ => None,
            })
            .expect("begin drag");
        events.clear();
        interaction.pointer_move(&hitmap, x + 20, y + 5, &mut events);
        let dragged = events
            .iter()
            .find_map(|event| match event {
                UiEvent::DragTo { x, y } => Some((*x, *y)),
                _ => None,
            })
            .expect("drag move");
        let (end_x, end_y) = hitmap.to_canvas(x + 20, y + 5).unwrap();
        assert!((dragged.0 - end_x).abs() < 1e-6);
        assert!((dragged.1 - end_y).abs() < 1e-6);
        assert!(dragged.0 > begin.0, "pointer moved right in canvas coords");
        events.clear();
        interaction.pointer_up(&mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::EndDrag));
    }

    #[test]
    fn layer_rows_select_without_starting_a_drag() {
        let mut core = UiCore::default();
        let id = core.add_widget(WidgetKind::Alert).unwrap();
        core.apply(UiCoreEvent::SelectLeftTab(LeftTab::Layers))
            .unwrap();
        let hitmap = hitmap_for(&core);
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        let (x, y) = center_of(&hitmap, UiHit::Widget { id });
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::SelectWidget(id)));
        assert!(events.is_empty(), "panel rows must not begin a canvas drag");
    }

    #[test]
    fn layer_buttons_and_simultaneous_scenes_map_to_core_events() {
        let mut core = UiCore::default();
        let id = core.add_widget(WidgetKind::Alert).unwrap();
        core.apply(UiCoreEvent::SelectLeftTab(LeftTab::Layers))
            .unwrap();
        let hitmap = hitmap_for(&core);
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        let (x, y) = center_of(&hitmap, UiHit::LayerUp(id));
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::LayerUp(id)));
        let (x, y) = center_of(&hitmap, UiHit::LayerDown(id));
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::LayerDown(id)));
        let (x, y) = center_of(&hitmap, UiHit::LayerVisible(id));
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::LayerToggleVisible(id)));
        let (x, y) = center_of(&hitmap, UiHit::LayerLock(id));
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::LayerToggleLock(id)));
        let (x, y) = center_of(&hitmap, UiHit::Scene(1));
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::SelectScene(1)));
    }

    #[test]
    fn module_card_cfg_and_toggle_are_separate_targets() {
        let core = UiCore::default();
        let hitmap = hitmap_for(&core);
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        let (x, y) = center_of(&hitmap, UiHit::ModuleConfig(UiModuleKind::Twitch));
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::OpenConfigModule(UiModuleKind::Twitch))
        );
        let (x, y) = center_of(&hitmap, UiHit::ModuleToggle(UiModuleKind::Twitch));
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::ToggleModule(UiModuleKind::Twitch))
        );
        let (x, y) = center_of(&hitmap, UiHit::SelectModule(UiModuleKind::Twitch));
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::SelectModule(UiModuleKind::Twitch))
        );
    }

    #[test]
    fn mixer_mute_buttons_map_to_audio_channels() {
        let core = UiCore::default();
        let mut hitmap = hitmap_for(&core);
        assert!(!hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::MuteSystem));
        // Preserve future loopback handler coverage without exposing inactive UI controls.
        for (x, hit) in [
            (0.0, UiHit::MuteSystem),
            (24.0, UiHit::GainUp(AudioChannel::System)),
        ] {
            hitmap.regions.push(super::super::HotRegion {
                rect: liucast_core::Rect::new(x, 0.0, 20.0, 20.0),
                hit,
            });
        }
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
        let (x, y) = center(UiHit::GainUp(AudioChannel::System));
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::ChannelGainDelta {
                channel: AudioChannel::System,
                delta: 1,
            })
        );
    }

    #[test]
    fn open_config_modal_blocks_base_clicks_and_accepts_typing() {
        let mut core = UiCore::default();
        let id = core.add_widget(WidgetKind::Text).unwrap();
        core.apply(UiCoreEvent::OpenConfigWidget(id)).unwrap();
        let hitmap = hitmap_for(&core);
        let mut interaction = Interaction::new();
        interaction.sync(false, false, true, false, ViewMode::Rapido);
        let mut events = VecDeque::new();
        // EMITIR / GRABAR under the modal must not fire while it is open.
        interaction.pointer_down(&hitmap, 640, 64, &mut events);
        interaction.pointer_down(&hitmap, 60, 64, &mut events);
        assert!(events.is_empty(), "modal must block base clicks");
        // Typing only reaches the title field after [EDITAR] is clicked.
        interaction.key(Key::Char('a'), &mut events);
        assert!(events.is_empty(), "chars ignored until text focus");
        interaction.pointer_down(&hitmap, 240 + 12 + 268 + 38, 100 + 30 + 10 + 7, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::Config(ConfigAction::FocusText))
        );
        interaction.sync(false, false, true, true, ViewMode::Rapido);
        interaction.key(Key::Char('H'), &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::Config(ConfigAction::Char('H')))
        );
        interaction.key(Key::Backspace, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::Config(ConfigAction::Backspace))
        );
        interaction.key(Key::Escape, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::CloseConfig));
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
        assert_eq!(events.pop_front(), Some(UiEvent::TogglePalette));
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
    fn multi_selection_drag_moves_every_selected_node_by_the_same_delta() {
        let mut core = graph_core();
        core.apply(UiCoreEvent::ToggleNodeSelection(1)).unwrap();
        core.apply(UiCoreEvent::ToggleNodeSelection(3)).unwrap();
        let hitmap = hitmap_for(&core);
        let (x, y) = center_of(&hitmap, UiHit::GraphNode(1));
        let mut interaction = Interaction::new();
        interaction.sync(false, false, false, false, ViewMode::Nodos);
        let mut events = VecDeque::new();
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert!(
            events.is_empty(),
            "clicking inside a multi-selection must not reselect: {events:?}"
        );
        interaction.pointer_move(&hitmap, x + 24, y + 12, &mut events);
        let moved = events
            .iter()
            .find_map(|event| match event {
                UiEvent::MoveNodes(positions) => Some(positions.clone()),
                _ => None,
            })
            .expect("group move event");
        let orig = |id: u64| {
            hitmap
                .graph_nodes
                .iter()
                .find(|(node, _, _)| *node == id)
                .map(|(_, gx, gy)| (*gx, *gy))
                .unwrap()
        };
        assert_eq!(moved.len(), 2);
        let (ox1, oy1) = orig(1);
        let (ox3, oy3) = orig(3);
        assert!(moved.contains(&(1, (ox1 + 24).max(0), (oy1 + 12).max(0))));
        assert!(moved.contains(&(3, (ox3 + 24).max(0), (oy3 + 12).max(0))));
        interaction.pointer_up(&mut events);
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
        let (inc_x, inc_y) = center_of(&hitmap, UiHit::InspectorInc(InspectorControl::Gain));
        interaction.pointer_down(&hitmap, inc_x, inc_y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::NodeGainDelta { node: 2, delta: 1 })
        );
        let (dec_x, dec_y) = center_of(&hitmap, UiHit::InspectorDec(InspectorControl::Gain));
        interaction.pointer_down(&hitmap, dec_x, dec_y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::NodeGainDelta { node: 2, delta: -1 })
        );
        let (mute_x, mute_y) = center_of(&hitmap, UiHit::InspectorToggle(InspectorControl::Mute));
        interaction.pointer_down(&hitmap, mute_x, mute_y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::ToggleNodeParamMute(2)));

        // Output node: the ingest field focuses and owns typed characters.
        core.apply(UiCoreEvent::SelectNode(4)).unwrap();
        let hitmap = hitmap_for(&core);
        let (field_x, field_y) =
            center_of(&hitmap, UiHit::InspectorFocus(InspectorControl::Ingest));
        interaction.pointer_down(&hitmap, field_x, field_y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::ToggleNodeIngestFocus(4)));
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
