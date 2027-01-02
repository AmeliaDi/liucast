//! Engine adapter for the independently authored Blood studio.
use super::*;
use liucast_ui_core::AudioChannel;

pub(super) fn initial_state(core: &UiCore) -> [u32; 8] {
    let snapshot = core.snapshot();
    let mut state = liucast_ui::blood_design_initial_state();
    state[0] = u32::from(snapshot.workspace.left_panel_width).max(292);
    state[1] = u32::from(snapshot.workspace.right_panel_width).max(260);
    state[2] = u32::from(snapshot.workspace.monitor_height).max(200);
    state[4] = 0;
    state[5] = u32::from(snapshot.workspace.graph_zoom_percent);
    state[6] = snapshot.workspace.graph_pan_x.clamp(0, 400) as u32;
    state[7] |= 1;
    state
}

pub(super) fn apply(
    core: &mut UiCore,
    recording: &mut UiRecording,
    layout: &Path,
    state: &mut [u32; 8],
    action: u32,
    pointer: [u32; 2],
    size: [u32; 2],
) -> Result<(), String> {
    use liucast_graph::{CaptureNodeKind, FilterKind, NodeKind, OutputNodeKind, WidgetNodeKind};
    let snapshot = core.snapshot();
    let node_page = ((state[7] >> 8) & 255) as usize;
    let scene_page = ((state[7] >> 16) & 255) as usize;
    let node_start = node_page.min(snapshot.graph.nodes.len().saturating_sub(1) / 6) * 6;
    let scene_start =
        scene_page.min(core.controller().profile().scenes.len().saturating_sub(1) / 2) * 2;
    let event = match action {
        1 => Some(UiEvent::StudioCut),
        2 => Some(UiEvent::StudioFade),
        3 => Some(if snapshot.recording {
            UiEvent::StopRecording
        } else {
            UiEvent::StartRecording
        }),
        4 => {
            return Err(
                "EMITIR deshabilitado: falta validar puente audiovisual RTMPS exclusivamente local"
                    .into(),
            )
        }
        32 => Some(UiEvent::CreateScene),
        33 => Some(UiEvent::BeginRenameScene(
            core.controller().profile().active_scene,
        )),
        34 => Some(UiEvent::DuplicateScene(
            core.controller().profile().active_scene,
        )),
        39 => Some(UiEvent::TogglePalette),
        41 => Some(UiEvent::ToggleMute(AudioChannel::System)),
        42 => Some(UiEvent::ChannelGainDelta {
            channel: AudioChannel::System,
            delta: -1,
        }),
        43 => Some(UiEvent::ChannelGainDelta {
            channel: AudioChannel::System,
            delta: 1,
        }),
        44 => Some(UiEvent::ToggleSolo(AudioChannel::Mic)),
        45 => Some(UiEvent::ToggleSolo(AudioChannel::System)),
        46 => Some(UiEvent::ToggleSolo(AudioChannel::Master)),
        69 => Some(UiEvent::ToggleNodeMute(
            snapshot
                .selected_node
                .ok_or("selecciona un nodo para silenciar")?,
        )),
        87 => Some(UiEvent::DisconnectNode(
            snapshot
                .selected_node
                .ok_or("selecciona un nodo para desconectar")?,
        )),
        95 => Some(UiEvent::ApplyGraphPreset),
        10..=15 => Some(UiEvent::SelectNode(
            snapshot
                .graph
                .nodes
                .get(node_start + (action - 10) as usize)
                .ok_or("nodo no encontrado en la pagina visible")?
                .id,
        )),
        29..=30 => Some(UiEvent::SelectScene(
            core.controller()
                .profile()
                .scenes
                .get(scene_start + (action - 29) as usize)
                .ok_or("escena no encontrada en la pagina visible")?
                .id,
        )),
        66 => Some(UiEvent::UndoGraph),
        67 => Some(UiEvent::RedoGraph),
        68 => Some(UiEvent::ToggleNodeBypass(
            snapshot
                .selected_node
                .ok_or("selecciona un nodo para bypass")?,
        )),
        70..=75 => {
            let kind = match action {
                70 if cfg!(target_os = "linux") => {
                    NodeKind::Capture(CaptureNodeKind::WaylandPortal)
                }
                70 => {
                    return Err("captura del nuevo estudio no disponible en esta plataforma".into())
                }
                71 => return Err("nodo ESCALA independiente no implementado".into()),
                72 => NodeKind::Filter(FilterKind::Lut),
                73 => NodeKind::Widget(WidgetNodeKind::Text),
                74 => NodeKind::Filter(FilterKind::AudioMix),
                75 => NodeKind::Output(OutputNodeKind::Mkv),
                _ => unreachable!(),
            };
            Some(UiEvent::PaletteAdd(kind))
        }
        80 => Some(UiEvent::ToggleMute(AudioChannel::Mic)),
        81 => Some(UiEvent::ToggleMute(AudioChannel::Master)),
        82 => Some(UiEvent::DeleteSelectedNodes),
        83..=86 => Some(UiEvent::ChannelGainDelta {
            channel: if action <= 84 {
                AudioChannel::Mic
            } else {
                AudioChannel::Master
            },
            delta: if action.is_multiple_of(2) { 1 } else { -1 },
        }),
        90..=93 => {
            let (shift, page, maximum) = if action <= 91 {
                (
                    8,
                    node_page,
                    snapshot.graph.nodes.len().saturating_sub(1) / 6,
                )
            } else {
                (
                    16,
                    scene_page,
                    core.controller().profile().scenes.len().saturating_sub(1) / 2,
                )
            };
            let next = if action.is_multiple_of(2) {
                page.saturating_add(1)
            } else {
                page.saturating_sub(1)
            }
            .min(maximum)
            .min(255);
            state[7] = (state[7] & !(255 << shift)) | ((next as u32) << shift);
            return Ok(());
        }
        94 => {
            save_ui_layout(core, layout);
            return Ok(());
        }
        100..=195 => {
            let slot = ((action - 100) / 16) as usize;
            let offset = (action - 100) % 16;
            let node = snapshot
                .graph
                .nodes
                .get(node_start + slot)
                .ok_or("puerto de nodo no encontrado")?;
            let port = (offset % 8) as u8;
            let out = offset >= 8;
            let ports = node.kind.ports();
            if (if out { ports.1 } else { ports.0 })
                .get(usize::from(port))
                .is_none()
            {
                return Err("puerto no encontrado".into());
            }
            Some(if snapshot.link_source.is_some() {
                UiEvent::CompleteLink {
                    node: node.id,
                    port,
                    out,
                }
            } else {
                UiEvent::BeginLink {
                    node: node.id,
                    port,
                    out,
                }
            })
        }
        _ => None,
    };
    let mut next =
        liucast_ui::blood_design_transition(*state, action, pointer[0], pointer[1], size)
            .map_err(|error| error.to_string())?;
    if let Some(event) = event {
        let mut quit = false;
        apply_ui_event(core, recording, layout, event, &mut quit);
        next[4] = 0;
        if (70..=75).contains(&action) {
            let current = core.snapshot();
            if let Some(index) = current
                .graph
                .nodes
                .iter()
                .position(|node| Some(node.id) == current.selected_node)
            {
                next[7] = (next[7] & !0xff00) | (((index / 6).min(255) as u32) << 8);
            }
        }
    }
    if (50..=52).contains(&action) {
        next[0] = next[0].min(320);
        next[1] = next[1].min(360);
        next[2] = next[2].min(280);
        core.apply(UiCoreEvent::SetStudioPanels {
            left: next[0] as u16,
            right: next[1] as u16,
            monitors: next[2] as u16,
        })
        .map_err(|error| error.to_string())?;
        save_ui_layout(core, layout);
    }
    if (25..=28).contains(&action) {
        core.apply(UiCoreEvent::SetGraphViewport {
            zoom_percent: next[5] as u16,
            pan_x: next[6] as i32,
            pan_y: 0,
        })
        .map_err(|error| error.to_string())?;
    }
    *state = next;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_actions_edit_preview_and_preserve_program_until_cut() {
        let mut core = UiCore::default();
        let mut recording = new_ui_recording();
        let path = temporary_output().with_extension("blood-layout.json");
        let mut state = initial_state(&core);
        let program = core.snapshot().workspace.program_graph;
        apply(
            &mut core,
            &mut recording,
            &path,
            &mut state,
            72,
            [0, 0],
            [1280, 720],
        )
        .unwrap();
        let added = core.snapshot();
        assert_eq!(added.graph.nodes.len(), program.nodes.len() + 1);
        assert_eq!(added.workspace.program_graph, program);
        assert_eq!(state[4], 0);
        let selected = added.selected_node.unwrap();
        apply(
            &mut core,
            &mut recording,
            &path,
            &mut state,
            68,
            [0, 0],
            [1280, 720],
        )
        .unwrap();
        assert!(core.snapshot().graph.node(selected).unwrap().bypass);
        assert_eq!(core.snapshot().workspace.program_graph, program);
        apply(
            &mut core,
            &mut recording,
            &path,
            &mut state,
            66,
            [0, 0],
            [1280, 720],
        )
        .unwrap();
        assert!(!core.snapshot().graph.node(selected).unwrap().bypass);
        for action in [91, 108, 90, 100] {
            apply(
                &mut core,
                &mut recording,
                &path,
                &mut state,
                action,
                [0, 0],
                [1280, 720],
            )
            .unwrap();
        }
        assert!(core
            .snapshot()
            .graph
            .edges
            .iter()
            .any(|edge| edge.from_node == 1 && edge.to_node == selected));
        core.set_preview_frame(liucast_ui_core::CANVAS_LANDSCAPE, 1, 1, 1, vec![0x123456])
            .unwrap();
        apply(
            &mut core,
            &mut recording,
            &path,
            &mut state,
            1,
            [0, 0],
            [1280, 720],
        )
        .unwrap();
        assert_eq!(
            core.snapshot().workspace.program_graph,
            core.snapshot().graph
        );
        assert_eq!(
            core.snapshot()
                .workspace
                .program_preview
                .landscape
                .pixel_at(0, 0),
            Some(0x123456)
        );
        let program = core.snapshot().workspace.program_graph;
        apply(
            &mut core,
            &mut recording,
            &path,
            &mut state,
            2,
            [0, 0],
            [1280, 720],
        )
        .unwrap();
        assert_eq!(core.snapshot().workspace.program_graph, program);
        assert!(core.snapshot().status.contains("FADE NO DISPONIBLE"));
        assert!(apply(
            &mut core,
            &mut recording,
            &path,
            &mut state,
            4,
            [0, 0],
            [1280, 720]
        )
        .is_err());
        assert!(!core.snapshot().telemetry.streaming);
    }

    #[test]
    fn panels_persist_and_mixer_actions_reach_engine_state() {
        let mut core = UiCore::default();
        let mut recording = new_ui_recording();
        let path = temporary_output().with_extension("blood-layout.json");
        let mut state = initial_state(&core);
        apply(
            &mut core,
            &mut recording,
            &path,
            &mut state,
            50,
            [300, 300],
            [1280, 720],
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let mut restored = UiCore::default();
        restored.load_layout(&text).unwrap();
        assert_eq!(initial_state(&restored)[0], 300);
        apply(
            &mut core,
            &mut recording,
            &path,
            &mut state,
            32,
            [0, 0],
            [1280, 720],
        )
        .unwrap();
        assert!(core.controller().profile().scenes.len() >= 2);
        apply(
            &mut core,
            &mut recording,
            &path,
            &mut state,
            80,
            [0, 0],
            [1280, 720],
        )
        .unwrap();
        assert!(core.snapshot().mic_muted);
        let gain = core.snapshot().mic_gain_db;
        apply(
            &mut core,
            &mut recording,
            &path,
            &mut state,
            84,
            [0, 0],
            [1280, 720],
        )
        .unwrap();
        assert_eq!(core.snapshot().mic_gain_db, gain + 1);
        apply(
            &mut core,
            &mut recording,
            &path,
            &mut state,
            90,
            [0, 0],
            [1280, 720],
        )
        .unwrap();
        assert_eq!((state[7] >> 8) & 255, 0, "one-page graph cannot advance");
        std::fs::remove_file(path).unwrap();
    }
}
