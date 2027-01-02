//! Contextual inspector and output configuration.

use liucast_ui_core::{ConfigState, ConfigTarget};

use super::super::chrome;
use super::super::*;
use super::layout::Area;
use super::paint::{outline, wrap_words, Paint};

pub(super) fn draw_inspector(
    p: &mut Paint,
    snapshot: &UiSnapshot,
    panel: Area,
    chrome: &chrome::StudioChrome,
) {
    p.fill(panel, p.theme.panel);
    p.fill(Area(panel.0, panel.1, 1, panel.3), p.theme.border);
    let (x, y, w) = (panel.0 + 10, panel.1 + 8, panel.2 - 20);
    p.text(
        Area(x, y, w, 16),
        p.theme.text,
        "Inspector",
        font::PX_HEAD,
        false,
    );
    let Some(inspector) = &snapshot.node_inspector else {
        p.text(
            Area(x, y + 24, w, 14),
            p.theme.muted,
            "Resumen de salida",
            font::PX_LABEL,
            false,
        );
        let lines = [
            format!(
                "Programa  {}",
                if snapshot.streaming {
                    "EN VIVO"
                } else {
                    "EN ESPERA"
                }
            ),
            format!(
                "Grabacion  {}",
                if snapshot.recording { "ACTIVA" } else { "IDLE" }
            ),
            format!("Salidas  {}", snapshot.active_outputs),
            format!("MIC  {:.0}%", snapshot.mic_level * 100.0),
            format!("MASTER  {:.0}%", snapshot.master_level * 100.0),
            snapshot.graph_status.clone(),
        ];
        let mut line_y = y + 48;
        for (i, line) in lines.iter().enumerate() {
            let color = if i == 0 && snapshot.streaming {
                p.theme.program
            } else if (3..=4).contains(&i) {
                p.theme.audio_ok
            } else {
                p.theme.text
            };
            let wrapped = if i == 5 {
                wrap_words(line, w, font::PX_CTRL)
            } else {
                vec![line.clone()]
            };
            for part in wrapped {
                p.text(
                    Area(x, line_y, w, 16),
                    color,
                    &part,
                    font::PX_CTRL,
                    (3..=4).contains(&i),
                );
                line_y += 18;
            }
        }
        draw_mix_strip(p, panel);
        return;
    };
    p.text(
        Area(x, y + 20, w, 16),
        p.theme.text,
        &inspector.title,
        font::PX_CTRL,
        false,
    );
    p.text(
        Area(x, y + 38, w, 14),
        p.theme.muted,
        inspector
            .state_label
            .as_deref()
            .unwrap_or(inspector.availability.label_es()),
        font::PX_META,
        false,
    );
    let row_height = 28;
    let max_rows = ((panel.bottom() - 56 - (y + 58)) / row_height).max(1) as usize;
    let start = 0usize;
    for (index, &control) in inspector.rows.iter().skip(start).take(max_rows).enumerate() {
        let row_y = y + 58 + index as i32 * row_height;
        if row_y + row_height > panel.bottom() - 56 {
            break;
        }
        draw_inspector_row(
            p,
            snapshot,
            inspector,
            control,
            Area(x, row_y, w, row_height - 2),
            chrome,
        );
    }
    draw_mix_strip(p, panel);
}

fn draw_mix_strip(p: &mut Paint, panel: Area) {
    let mix_y = panel.bottom() - 26;
    p.button(
        Area(panel.0 + 8, mix_y, 36, 20),
        "MIC",
        Some(UiHit::MuteMic),
        false,
    );
    p.button(
        Area(panel.0 + 46, mix_y, 36, 20),
        "SYS",
        Some(UiHit::MuteSystem),
        false,
    );
    p.button(
        Area(panel.0 + 84, mix_y, 36, 20),
        "OUT",
        Some(UiHit::MuteMaster),
        false,
    );
    p.button(
        Area(panel.0 + 122, mix_y, 22, 20),
        "S",
        Some(UiHit::Solo(AudioChannel::Mic)),
        false,
    );
    p.button(
        Area(panel.0 + 146, mix_y, 20, 20),
        "-",
        Some(UiHit::GainDown(AudioChannel::Master)),
        false,
    );
    p.button(
        Area(panel.0 + 168, mix_y, 20, 20),
        "+",
        Some(UiHit::GainUp(AudioChannel::Master)),
        false,
    );
}

fn draw_inspector_row(
    p: &mut Paint,
    snapshot: &UiSnapshot,
    inspector: &NodeInspector,
    control: InspectorControl,
    Area(x, y, w, row_height): Area,
    chrome: &chrome::StudioChrome,
) {
    p.text(
        Area(x, y + 6, w / 2 - 4, 14),
        p.theme.muted,
        control.label_es(),
        font::PX_LABEL,
        false,
    );
    let value = if control == InspectorControl::Bypass {
        let enabled = snapshot
            .graph
            .node(inspector.node)
            .is_some_and(|node| node.bypass);
        if enabled { "SI" } else { "NO" }.into()
    } else if chrome.numeric_focus == Some(control) {
        format!("{}_", chrome.numeric_buffer)
    } else {
        inspector_row_value(&inspector.params, control)
    };
    let action = |action| Some(UiHit::InspectorRow(control, action));
    match control.kind() {
        InspectorControlKind::Step => {
            let track = Area(x + w / 2, y + 10, w / 2 - 52, 6);
            p.fill(track, p.theme.border);
            let current = chrome::step_value(&inspector.params, control).unsigned_abs() as i32;
            let span = current.clamp(0, 100);
            p.fill(
                Area(track.0, track.1, (track.2 * span / 100).max(0), track.3),
                p.theme.preview,
            );
            p.button(
                Area(x + w - 48, y + 2, 14, row_height - 4),
                "-",
                action(InspectorRowAction::Dec),
                false,
            );
            p.hit(
                Area(x + w / 2, y + 2, (w / 2 - 52).max(24), row_height - 4),
                UiHit::InspectorRow(control, InspectorRowAction::Focus),
            );
            p.text(
                Area(x + w / 2, y + 6, (w / 2 - 52).max(24), 14),
                p.theme.text,
                &value,
                font::PX_META,
                true,
            );
            p.button(
                Area(x + w - 14, y + 2, 14, row_height - 4),
                "+",
                action(InspectorRowAction::Inc),
                false,
            );
        }
        InspectorControlKind::Toggle => {
            p.button(
                Area(x + w / 2, y + 2, w / 2 - 22, row_height - 4),
                if value.is_empty() { "NO" } else { &value },
                action(InspectorRowAction::Toggle),
                false,
            );
            p.button(
                Area(x + w - 20, y + 2, 18, row_height - 4),
                "R",
                action(InspectorRowAction::Reset),
                false,
            );
        }
        InspectorControlKind::Cycle
        | InspectorControlKind::Text
        | InspectorControlKind::Trigger => {
            if control == InspectorControl::Codec {
                let button = Area(x + w / 2, y + 2, w / 2, row_height - 4);
                p.button(button, &value, Some(UiHit::CodecMenu), false);
                chrome::set_codec_menu_at(button.0, button.bottom());
            } else {
                let row_action = match control.kind() {
                    InspectorControlKind::Cycle => InspectorRowAction::Cycle,
                    InspectorControlKind::Text => InspectorRowAction::Focus,
                    _ => InspectorRowAction::Trigger,
                };
                p.button(
                    Area(x + w / 2, y + 2, w / 2, row_height - 4),
                    if value.is_empty() { "EDITAR" } else { &value },
                    action(row_action),
                    false,
                );
            }
            if snapshot.inspector_focus_control == Some(control) {
                p.fill(
                    Area(x + w / 2, y + row_height - 4, w / 2, 2),
                    p.theme.preview,
                );
            }
        }
    }
}

pub(super) fn draw_output_config(p: &mut Paint, s: &UiSnapshot, config: ConfigState) {
    let area = Area(
        p.size.0 as i32 / 2 - 150,
        p.size.1 as i32 / 2 - 60,
        300,
        120,
    );
    let Area(x, y, w, _) = area;
    p.round(area, p.theme.radius_panel, p.theme.panel);
    outline(p, area, p.theme.border);
    p.text(
        Area(x + 12, y + 12, w - 24, 16),
        p.theme.text,
        "Configurar salida",
        font::PX_HEAD,
        false,
    );
    if let ConfigTarget::Module(kind) = config.target {
        if let Some((_, draft)) = s.output_drafts.iter().find(|(module, _)| *module == kind) {
            p.text(
                Area(x + 12, y + 32, w - 24, 14),
                p.theme.muted,
                &draft.ingest,
                font::PX_LABEL,
                true,
            );
            p.button(
                Area(x + 12, y + 50, 56, 22),
                draft.format.label_es(),
                Some(UiHit::ConfigOutputFormat),
                false,
            );
            p.button(
                Area(x + 74, y + 50, 22, 22),
                "-",
                Some(UiHit::ConfigOutputBitrate(-500)),
                false,
            );
            p.text(
                Area(x + 102, y + 54, 85, 14),
                p.theme.text,
                &format!("{} kbps", draft.bitrate_kbps),
                font::PX_CTRL,
                true,
            );
            p.button(
                Area(x + 190, y + 50, 22, 22),
                "+",
                Some(UiHit::ConfigOutputBitrate(500)),
                false,
            );
        }
    }
    p.button(
        Area(x + 12, y + 86, 78, 22),
        "CERRAR",
        Some(UiHit::ConfigClose),
        false,
    );
}

pub(super) fn draw_codec_menu(p: &mut Paint, snapshot: &UiSnapshot) {
    let chrome = chrome::snapshot();
    if !chrome.codec_menu_open {
        return;
    }
    let Some(inspector) = &snapshot.node_inspector else {
        return;
    };
    if !inspector.rows.contains(&InspectorControl::Codec) {
        return;
    }
    let labels = [
        codec_label(0),
        codec_label(1),
        codec_label(2),
        codec_label(3),
        codec_label(4),
    ];
    let menu_w = 128;
    let menu_h = 8 + labels.len() as i32 * 24;
    let x = chrome
        .codec_menu_at
        .0
        .clamp(4, (p.size.0 as i32 - menu_w - 4).max(4));
    let mut y = chrome.codec_menu_at.1 + 2;
    if y + menu_h > p.size.1 as i32 - 4 {
        y = (chrome.codec_menu_at.1 - menu_h - 24).max(4);
    }
    let menu = Area(x, y, menu_w, menu_h);
    p.round(menu, p.theme.radius_panel, p.theme.card);
    outline(p, menu, p.theme.border);
    for (index, label) in labels.into_iter().enumerate() {
        let row = Area(menu.0 + 4, menu.1 + 4 + index as i32 * 24, menu.2 - 8, 22);
        let active = inspector.params.codec == index as u8;
        p.button(row, label, Some(UiHit::CodecSelect(index as u8)), active);
    }
}
