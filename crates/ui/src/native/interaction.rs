//! Platform-independent pointer/keyboard interaction state shared by the
//! native window backends. Backends translate raw window-server events into
//! window pixels and key identifiers, then feed them here; the resulting
//! [`UiEvent`]s are what `liucast-app` applies to `UiCore`.

use std::collections::VecDeque;

use super::{HitMap, UiHit, NATIVE_HEIGHT, NATIVE_WIDTH};
use crate::UiEvent;

/// Physical key identifiers normalized across window servers. X11 loads real
/// X keycodes through `XLookupKeysym`; Win32 maps virtual-key codes to the
/// same small set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Key {
    Escape,
    F1,
    F2,
    F3,
    F4,
    F5,
    Digit1,
    Digit2,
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
            0x31 => Some(Self::Digit1),
            0x32 => Some(Self::Digit2),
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
            0x31 => Some(Self::Digit1),
            0x32 => Some(Self::Digit2),
            _ => None,
        }
    }
}

enum PointerAction {
    Drag {
        offset_x: f64,
        offset_y: f64,
    },
    Resize {
        widget: u64,
        origin_x: f64,
        origin_y: f64,
    },
}

fn clamp_window(x: i32, y: i32) -> (i32, i32) {
    (
        x.clamp(0, NATIVE_WIDTH as i32 - 1),
        y.clamp(0, NATIVE_HEIGHT as i32 - 1),
    )
}

pub(crate) struct Interaction {
    pointer: Option<PointerAction>,
    recording: bool,
    redraw: bool,
}

impl Interaction {
    pub(crate) fn new() -> Self {
        Self {
            pointer: None,
            recording: false,
            redraw: true,
        }
    }

    pub(crate) fn take_redraw(&mut self) -> bool {
        std::mem::replace(&mut self.redraw, false)
    }

    /// Updates the state mirrored from the latest snapshot (used for the
    /// record button's toggle behaviour).
    pub(crate) fn sync(&mut self, recording: bool) {
        self.recording = recording;
    }

    pub(crate) fn pointer_down(
        &mut self,
        hitmap: &HitMap,
        x: i32,
        y: i32,
        out: &mut VecDeque<UiEvent>,
    ) {
        let (x, y) = clamp_window(x, y);
        let Some(hit) = hitmap.hit(x, y) else {
            return;
        };
        match hit {
            UiHit::Record => out.push_back(if self.recording {
                UiEvent::StopRecording
            } else {
                UiEvent::StartRecording
            }),
            UiHit::Canvas(id) => out.push_back(UiEvent::SelectCanvas(id)),
            UiHit::ToggleDither => out.push_back(UiEvent::ToggleDither),
            UiHit::ToggleNoise => out.push_back(UiEvent::ToggleNoise),
            UiHit::ToggleMock => out.push_back(UiEvent::ToggleMock),
            UiHit::SaveLayout => out.push_back(UiEvent::SaveLayout),
            UiHit::AddWidget(kind) => out.push_back(UiEvent::AddWidget(kind)),
            UiHit::Module(kind) => out.push_back(UiEvent::SelectModule(kind)),
            UiHit::Widget { id } => {
                out.push_back(UiEvent::SelectWidget(id));
                if let Some((cx, cy)) = hitmap.to_canvas(x, y) {
                    out.push_back(UiEvent::BeginDrag {
                        widget: id,
                        x: cx,
                        y: cy,
                    });
                    if let Some((rx, ry)) = widget_canvas_origin(hitmap, id) {
                        self.pointer = Some(PointerAction::Drag {
                            offset_x: cx - rx,
                            offset_y: cy - ry,
                        });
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
        let (x, y) = clamp_window(x, y);
        let Some((cx, cy)) = hitmap.to_canvas(x, y) else {
            return;
        };
        match action {
            PointerAction::Drag {
                offset_x, offset_y, ..
            } => out.push_back(UiEvent::DragTo {
                x: cx + offset_x,
                y: cy + offset_y,
            }),
            PointerAction::Resize {
                widget,
                origin_x,
                origin_y,
            } => out.push_back(UiEvent::ResizeWidget {
                widget: *widget,
                width: (cx - origin_x).max(16.0),
                height: (cy - origin_y).max(16.0),
            }),
        }
        self.redraw = true;
    }

    pub(crate) fn pointer_up(&mut self, out: &mut VecDeque<UiEvent>) {
        if let Some(action) = self.pointer.take() {
            if matches!(action, PointerAction::Drag { .. }) {
                out.push_back(UiEvent::EndDrag);
            }
            self.redraw = true;
        }
    }

    pub(crate) fn key(&mut self, key: Key, out: &mut VecDeque<UiEvent>) {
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
        }
        self.redraw = true;
    }

    /// A window-server repaint request (expose/configure on X11).
    #[cfg(target_os = "linux")]
    pub(crate) fn request_redraw(&mut self) {
        self.redraw = true;
    }
}

/// Top-left corner of a widget's on-screen rectangle, expressed in canvas
/// pixels, derived from the rendered hit map.
fn widget_canvas_origin(hitmap: &HitMap, id: u64) -> Option<(f64, f64)> {
    hitmap.regions.iter().find_map(|region| match region.hit {
        UiHit::Widget { id: found } if found == id => {
            let sx = hitmap.canvas_screen.width;
            let sy = hitmap.canvas_screen.height;
            if sx <= 0.0 || sy <= 0.0 {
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
    use super::*;
    use liucast_ui_core::UiCore;
    use liucast_widget::WidgetKind;

    fn hitmap_for(core: &UiCore) -> HitMap {
        let snapshot = crate::UiSnapshot::from_core(core);
        super::super::render_ui(&snapshot).hitmap
    }

    #[test]
    fn record_button_toggles_between_start_and_stop() {
        let core = UiCore::default();
        let hitmap = hitmap_for(&core);
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        interaction.pointer_down(&hitmap, 60, 64, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::StartRecording));
        interaction.sync(true);
        interaction.pointer_down(&hitmap, 60, 64, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::StopRecording));
    }

    #[test]
    fn dragging_a_widget_emits_drag_and_end_events() {
        let mut core = UiCore::default();
        let id = core.add_widget(WidgetKind::Camera).unwrap();
        let hitmap = hitmap_for(&core);
        let widget_region = hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::Widget { id })
            .unwrap();
        let x = (widget_region.rect.x + widget_region.rect.width / 2.0) as i32;
        let y = (widget_region.rect.y + widget_region.rect.height / 2.0) as i32;
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        interaction.pointer_down(&hitmap, x, y, &mut events);
        assert!(events.contains(&UiEvent::SelectWidget(id)));
        assert!(events
            .iter()
            .any(|event| matches!(event, UiEvent::BeginDrag { widget, .. } if *widget == id)));
        interaction.pointer_move(&hitmap, x + 20, y + 5, &mut events);
        assert!(events
            .iter()
            .any(|event| matches!(event, UiEvent::DragTo { .. })));
        events.clear();
        interaction.pointer_up(&mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::EndDrag));
    }

    #[test]
    fn keys_map_escape_and_function_shortcuts() {
        assert_eq!(Key::from_x11_keysym(0xff1b), Some(Key::Escape));
        assert_eq!(Key::from_win32_vk(0x74), Some(Key::F5));
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        interaction.key(Key::F2, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::ToggleDither));
        interaction.key(Key::Escape, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::Quit));
    }
}
