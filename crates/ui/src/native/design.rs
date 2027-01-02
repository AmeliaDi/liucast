//! Independent Blood design host: command validation and rasterization only.
use super::*;

#[path = "screens.rs"]
pub(crate) mod screens;

pub fn initial_state() -> [u32; 8] {
    [292, 260, 210, 0, 0, 100, 0, 1]
}

pub fn transition(
    state: [u32; 8],
    action: u32,
    x: u32,
    y: u32,
    size: [u32; 2],
) -> Result<[u32; 8], UiError> {
    let reply = liucast_blood::studio_design(size[0], size[1], state, action, x, y)
        .map_err(|error| UiError::Native(error.to_string()))?;
    reply[2..10]
        .try_into()
        .map_err(|_| UiError::Native("malformed Blood design state".into()))
}

#[cfg(test)]
pub(super) fn render(state: [u32; 8], width: usize, height: usize) -> Result<RenderedUi, UiError> {
    let reply = liucast_blood::studio_design(width as u32, height as u32, state, 0, 0, 0)
        .map_err(|error| UiError::Native(error.to_string()))?;
    let mut rendered = render_commands(&reply, width, height, None)?;
    screens::overlay_demo(&mut rendered, state, width, height);
    Ok(rendered)
}

pub(super) fn render_live(
    snapshot: &UiSnapshot,
    state: [u32; 8],
    width: usize,
    height: usize,
) -> Result<RenderedUi, UiError> {
    use liucast_graph::{CaptureNodeKind, NodeKind};
    let node_start = (((state[7] >> 8) & 255) as usize)
        .min(snapshot.graph.nodes.len().saturating_sub(1) / 6)
        * 6;
    let scene_start =
        (((state[7] >> 16) & 255) as usize).min(snapshot.scenes.len().saturating_sub(1) / 2) * 2;
    let record_available = snapshot.target_os == "linux"
        && snapshot.workspace.program_graph.nodes.iter().any(|node| {
            !node.bypass
                && !node.muted
                && matches!(
                    node.kind,
                    NodeKind::Capture(
                        CaptureNodeKind::WaylandPortal
                            | CaptureNodeKind::PipeWire
                            | CaptureNodeKind::DrmKms
                    )
                )
        });
    let flags = u32::from(snapshot.recording)
        | (u32::from(snapshot.graph_valid && !snapshot.recording && !snapshot.streaming) << 1)
        | (u32::from(snapshot.workspace.can_undo) << 2)
        | (u32::from(snapshot.workspace.can_redo) << 3)
        | (u32::from(record_available) << 5)
        | (u32::from(node_start + 6 < snapshot.graph.nodes.len()) << 7)
        | (u32::from(node_start > 0) << 8)
        | (u32::from(scene_start + 2 < snapshot.scenes.len()) << 9)
        | (u32::from(scene_start > 0) << 10)
        | (u32::from(
            snapshot
                .node_inspector
                .as_ref()
                .is_some_and(|inspector| inspector.kind == NodeKind::Filter(FilterKind::Lut)),
        ) << 11)
        | (u32::from(
            snapshot
                .design_lut_editor
                .as_ref()
                .is_some_and(|editor| editor.loading),
        ) << 12)
        | (u32::from(snapshot.design_oauth.twitch_ready) << 13)
        | (u32::from(snapshot.design_oauth.youtube_ready) << 14)
        | (u32::from(snapshot.design_oauth.busy) << 15)
        | (u32::from(snapshot.design_oauth.twitch_validated) << 17)
        | (u32::from(snapshot.design_oauth.youtube_validated) << 18)
        | (u32::from(snapshot.design_oauth.forget_youtube) << 19)
        | (u32::from(
            snapshot
                .design_stream_keys
                .as_ref()
                .is_some_and(|view| view.busy),
        ) << 20)
        | (u32::from(
            snapshot
                .design_stream_keys
                .as_ref()
                .is_some_and(|view| view.characters > 0),
        ) << 21)
        | (u32::from(
            snapshot
                .design_oauth
                .configuration
                .as_ref()
                .is_some_and(|config| config.selected == 1),
        ) << 16);
    let mut payload = vec![
        flags,
        snapshot.graph.nodes.len().saturating_sub(node_start).min(6) as u32,
        snapshot.scenes.len().saturating_sub(scene_start).min(2) as u32,
        snapshot
            .graph
            .nodes
            .iter()
            .skip(node_start)
            .take(6)
            .position(|node| Some(node.id) == snapshot.selected_node)
            .map_or(0, |index| index as u32 + 1),
        snapshot
            .scenes
            .iter()
            .skip(scene_start)
            .take(2)
            .position(|scene| scene.id == snapshot.active_scene)
            .map_or(0, |index| index as u32 + 1),
        u32::from(snapshot.mic_muted),
        u32::from(snapshot.master_muted),
        (snapshot.mic_level.clamp(0.0, 1.0) * 1000.0) as u32,
        (snapshot.master_level.clamp(0.0, 1.0) * 1000.0) as u32,
    ];
    for index in 0..6 {
        let ports = snapshot
            .graph
            .nodes
            .get(node_start + index)
            .map(|node| node.kind.ports());
        for side in [
            ports.map_or(&[][..], |ports| ports.0),
            ports.map_or(&[][..], |ports| ports.1),
        ] {
            if side.len() > 8 {
                return Err(UiError::Native(
                    "Blood node card supports at most eight ports per side".into(),
                ));
            }
            let mut packed = 0;
            for (index, port) in side.iter().enumerate() {
                let kind = match port.kind {
                    PortKind::Video => 1,
                    PortKind::Audio => 2,
                    PortKind::Widget => 3,
                    PortKind::Control => 4,
                };
                packed |= kind << (index * 4);
            }
            payload.push(packed);
        }
    }
    let mut labels = Vec::new();
    for index in 0..2 {
        labels.push(
            snapshot
                .scenes
                .get(scene_start + index)
                .map_or("", |scene| scene.name.as_str())
                .to_string(),
        );
    }
    for index in 0..6 {
        labels.push(
            snapshot
                .graph
                .nodes
                .get(node_start + index)
                .map_or("", |node| node.kind.name())
                .to_string(),
        );
    }
    labels.push(snapshot.status.clone());
    labels.push(format!(
        "{} | {}",
        if snapshot.recording {
            "GRABANDO"
        } else {
            "EN ESPERA"
        },
        telemetry_line(snapshot)
    ));
    if let Some(keys) = &snapshot.design_stream_keys {
        labels.push(
            match keys.target {
                crate::StreamKeyTarget::Twitch => "TWITCH",
                crate::StreamKeyTarget::YouTube => "YOUTUBE",
                crate::StreamKeyTarget::Generic => "RTMP PERSONALIZADO",
            }
            .into(),
        );
        labels.push(format!(
            "{}{}",
            "*".repeat(keys.characters.min(48)),
            if keys.busy { "" } else { "_" }
        ));
        labels.push(format!(
            "{} CARACTERES / NO SE LEEN CLAVES EXISTENTES",
            keys.characters
        ));
    } else if let Some(editor) = &snapshot.design_lut_editor {
        let count = editor.path.chars().count();
        let tail: String = editor.path.chars().skip(count.saturating_sub(76)).collect();
        labels.push(format!("{}{}_", if count > 76 { "..." } else { "" }, tail));
        labels.push(editor.error.clone().unwrap_or_else(|| {
            if editor.loading {
                "VALIDANDO .cube FUERA DEL HILO UI".into()
            } else {
                "ENTER valida el archivo; QUITAR desactiva esta LUT.".into()
            }
        }));
        labels.push(
            snapshot
                .node_inspector
                .as_ref()
                .filter(|inspector| inspector.node == editor.node)
                .map_or_else(
                    || "NODO LUT NO ENCONTRADO".to_string(),
                    |inspector| {
                        let p = &inspector.params;
                        format!(
                            "INT {}% | TETRA {} | {} | {} > {} | A/B --",
                            p.lut_intensity,
                            if p.lut_tetrahedral { "SI" } else { "NO" },
                            lut_order_label(p.lut_order),
                            lut_space_label(p.lut_space_in),
                            lut_space_label(p.lut_space_out)
                        )
                    },
                ),
        );
    } else if let Some(config) = &snapshot.design_oauth.configuration {
        for (index, value) in config.client_ids.iter().enumerate() {
            let start = value.chars().count().saturating_sub(76);
            let tail: String = value.chars().skip(start).collect();
            labels.push(format!(
                "{}{}{}",
                if start > 0 { "..." } else { "" },
                tail,
                if config.selected == index { "_" } else { "" }
            ));
        }
        labels.push("TAB cambia campo. ENTER aplica. Vaciar deshabilita proveedor.".into());
    }
    for label in labels {
        let ascii: Vec<u32> = label
            .chars()
            .take(512)
            .map(|ch| u32::from(if ch.is_control() { '?' } else { ch }))
            .collect();
        payload.push(ascii.len() as u32);
        payload.extend(ascii);
    }
    let visible = &snapshot.graph.nodes[node_start..snapshot.graph.nodes.len().min(node_start + 6)];
    let mut edges = Vec::new();
    for edge in &snapshot.graph.edges {
        if let (Some(from), Some(to)) = (
            visible.iter().position(|node| node.id == edge.from_node),
            visible.iter().position(|node| node.id == edge.to_node),
        ) {
            let ports = visible[from].kind.ports().1;
            let port = ports
                .get(usize::from(edge.from_port))
                .ok_or_else(|| UiError::Native("graph edge source port not found".into()))?;
            let color = match port.kind {
                PortKind::Video => 1,
                PortKind::Audio => 2,
                PortKind::Widget => 3,
                PortKind::Control => 4,
            };
            edges.extend_from_slice(&[
                from as u32,
                u32::from(edge.from_port),
                to as u32,
                u32::from(edge.to_port),
                color,
            ]);
        }
    }
    payload.push((edges.len() / 5) as u32);
    payload.extend(edges);
    let reply = if snapshot.design_lut_editor.is_some()
        || snapshot.design_oauth.configuration.is_some()
        || snapshot.design_stream_keys.is_some()
    {
        liucast_blood::studio_design_editor(width as u32, height as u32, state, &payload)
    } else {
        liucast_blood::studio_design_live(width as u32, height as u32, state, &payload)
    }
    .map_err(|error| UiError::Native(error.to_string()))?;
    let mut rendered = render_commands(&reply, width, height, Some(snapshot))?;
    screens::blit_actual(&mut rendered, snapshot, state, width, height, false);
    screens::blit_actual(&mut rendered, snapshot, state, width, height, true);
    screens::overlay_live(&mut rendered, snapshot, state, width, height);
    Ok(rendered)
}

#[allow(clippy::too_many_arguments)]
fn fill_round(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    radius: i32,
    color: u32,
) {
    let r = radius.clamp(0, w.min(h) / 2);
    if r <= 1 {
        rectangle(pixels, width, height, x, y, w, h, color);
        return;
    }
    rectangle(pixels, width, height, x + r, y, w - 2 * r, h, color);
    rectangle(pixels, width, height, x, y + r, r, h - 2 * r, color);
    rectangle(pixels, width, height, x + w - r, y + r, r, h - 2 * r, color);
    for dy in 0..r {
        for dx in 0..r {
            let cx = dx as f32 + 0.5 - r as f32;
            let cy = dy as f32 + 0.5 - r as f32;
            if (cx * cx + cy * cy).sqrt() > r as f32 {
                continue;
            }
            rectangle(pixels, width, height, x + dx, y + dy, 1, 1, color);
            rectangle(pixels, width, height, x + w - 1 - dx, y + dy, 1, 1, color);
            rectangle(pixels, width, height, x + dx, y + h - 1 - dy, 1, 1, color);
            rectangle(
                pixels,
                width,
                height,
                x + w - 1 - dx,
                y + h - 1 - dy,
                1,
                1,
                color,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stroke_round(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    radius: i32,
    stroke: i32,
    color: u32,
) {
    for inset in 0..stroke {
        let r = (radius - inset).max(1);
        let x = x + inset;
        let y = y + inset;
        let w = w - inset * 2;
        let h = h - inset * 2;
        if w < 4 || h < 4 {
            break;
        }
        rectangle(pixels, width, height, x + r, y, w - 2 * r, 1, color);
        rectangle(pixels, width, height, x + r, y + h - 1, w - 2 * r, 1, color);
        rectangle(pixels, width, height, x, y + r, 1, h - 2 * r, color);
        rectangle(pixels, width, height, x + w - 1, y + r, 1, h - 2 * r, color);
        for dy in 0..r {
            for dx in 0..r {
                let cx = dx as f32 + 0.5 - r as f32;
                let cy = dy as f32 + 0.5 - r as f32;
                let d = (cx * cx + cy * cy).sqrt();
                if d > r as f32 || d < (r - 1) as f32 {
                    continue;
                }
                rectangle(pixels, width, height, x + dx, y + dy, 1, 1, color);
                rectangle(pixels, width, height, x + w - 1 - dx, y + dy, 1, 1, color);
                rectangle(pixels, width, height, x + dx, y + h - 1 - dy, 1, 1, color);
                rectangle(
                    pixels,
                    width,
                    height,
                    x + w - 1 - dx,
                    y + h - 1 - dy,
                    1,
                    1,
                    color,
                );
            }
        }
    }
}

fn render_commands(
    reply: &[u32],
    width: usize,
    height: usize,
    snapshot: Option<&UiSnapshot>,
) -> Result<RenderedUi, UiError> {
    let mut pixels = vec![0; width * height];
    let mut hitmap = HitMap {
        window: (width as i32, height as i32),
        ..HitMap::default()
    };
    let mut cursor = 10;
    let mut border = 0x002a_241c;
    while cursor < reply.len() {
        let command = reply
            .get(cursor..cursor + 8)
            .ok_or_else(|| UiError::Native("truncated Blood drawing command".into()))?;
        let [kind, x, y, w, h, color, hit, length]: [u32; 8] = command
            .try_into()
            .map_err(|_| UiError::Native("invalid command header".into()))?;
        cursor += 8;
        if x.checked_add(w).is_none_or(|end| end > width as u32)
            || y.checked_add(h).is_none_or(|end| end > height as u32)
        {
            return Err(UiError::Native(
                "Blood drawing command outside size limits".into(),
            ));
        }
        match kind {
            4 if length == 0 && hit == 0 => hitmap.regions.clear(),
            5 if length == 0 && hit <= 1 => {
                let snapshot = snapshot.ok_or_else(|| {
                    UiError::Native("live monitor without engine snapshot".into())
                })?;
                let slot = if hit == 0 {
                    snapshot.preview.slot(snapshot.active_canvas)
                } else {
                    snapshot
                        .workspace
                        .program_preview
                        .slot(snapshot.active_canvas)
                };
                let available = Rect::new(f64::from(x), f64::from(y), f64::from(w), f64::from(h));
                let spec = snapshot
                    .canvases
                    .iter()
                    .find(|canvas| canvas.id == snapshot.active_canvas)
                    .ok_or_else(|| UiError::Native("live monitor canvas not found".into()))?;
                let video = fit_canvas(spec.width, spec.height, available);
                draw_preview_monitor(&mut pixels, width, height, video, slot, false);
            }
            1 | 3 if length == 0 => {
                if kind == 1 && x == 0 && y == 0 && w == width as u32 && h == height as u32 {
                    border = if color == 0x001a_1b1e {
                        0x00f3_ede4
                    } else {
                        0x001c_1915
                    };
                }
                if kind == 3 && w >= 12 && h >= 12 {
                    fill_round(
                        &mut pixels,
                        width,
                        height,
                        x as i32,
                        y as i32,
                        w as i32,
                        h as i32,
                        4,
                        color,
                    );
                    stroke_round(
                        &mut pixels,
                        width,
                        height,
                        x as i32,
                        y as i32,
                        w as i32,
                        h as i32,
                        4,
                        2,
                        border,
                    );
                } else {
                    rectangle(
                        &mut pixels,
                        width,
                        height,
                        x as i32,
                        y as i32,
                        w as i32,
                        h as i32,
                        color,
                    );
                }
                if hit > 0 {
                    hitmap.regions.push(HotRegion {
                        rect: Rect::new(f64::from(x), f64::from(y), f64::from(w), f64::from(h)),
                        hit: UiHit::Design(hit),
                    });
                }
            }
            2 if hit == 0 => {
                let letters = reply
                    .get(cursor..cursor + length as usize)
                    .ok_or_else(|| UiError::Native("truncated Blood text".into()))?;
                let text = letters
                    .iter()
                    .map(|value| {
                        char::from_u32(*value)
                            .filter(|ch| !ch.is_control())
                            .ok_or_else(|| UiError::Native("invalid design label".into()))
                    })
                    .collect::<Result<String, UiError>>()?;
                let px = if (12..=20).contains(&h) { h as i32 } else { 14 };
                // FreeType glyphs are `px + 4` tall so Spanish descenders such as
                // the `g` in "Elige" stay inside the clip instead of looking cut.
                let max_y = (y as i32 + px + 6).min(height as i32);
                draw_text_ex(
                    &mut pixels,
                    width,
                    height,
                    x as i32,
                    y as i32,
                    px,
                    false,
                    color,
                    &text,
                    (x + w) as i32,
                    max_y,
                );
                cursor += length as usize;
            }
            _ => return Err(UiError::Native("unsupported Blood drawing command".into())),
        }
    }
    Ok(RenderedUi { pixels, hitmap })
}

#[cfg(test)]
mod tests {
    use super::super::interaction::{Interaction, Key, Modifiers};
    use super::*;
    use liucast_ui_core::{UiCore, UiCoreEvent};
    use std::collections::VecDeque;

    fn transition(state: [u32; 8], action: u32, x: u32, y: u32) -> Result<[u32; 8], UiError> {
        super::transition(state, action, x, y, [1280, 720])
    }

    #[test]
    fn blood_design_starts_dark_without_blocking_modal() {
        let state = initial_state();
        assert_eq!(state[4], 0, "studio must open without the first-use modal");
        assert_eq!(state[7] & 1, 1, "studio must open in the dark theme");
        let ui = render(state, 1280, 720).unwrap();
        assert_eq!(ui.pixels[0], 0x001a_1b1e);
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Design(32)));
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Design(1)));
    }

    #[test]
    fn blood_design_navigation_resize_and_video_isolation() {
        let mut state = transition(initial_state(), 24, 0, 0).unwrap();
        for (w, h) in [(1280, 720), (1600, 900), (1920, 1080)] {
            let ui = render(state, w, h).unwrap();
            for id in [1, 2, 3, 4, 20, 21, 22, 23, 25, 26, 50, 51, 52] {
                assert!(
                    ui.hitmap
                        .regions
                        .iter()
                        .any(|region| region.hit == UiHit::Design(id)),
                    "missing action {id}"
                );
            }
            assert_eq!(ui.pixels.len(), w * h);
            assert_eq!(
                ui.pixels[120 * w + 40],
                0,
                "preview must remain undecorated black"
            );
            let mut interaction = Interaction::new();
            interaction.set_design_mode(true, [w as u32, h as u32]);
            let mut events = VecDeque::new();
            let login = ui
                .hitmap
                .regions
                .iter()
                .find(|region| region.hit == UiHit::Design(20))
                .unwrap();
            interaction.pointer_down(
                &ui.hitmap,
                login.rect.x as i32 + 10,
                login.rect.y as i32 + 10,
                &mut events,
            );
            assert_eq!(
                events.pop_front(),
                Some(UiEvent::DesignAction {
                    action: 20,
                    x: login.rect.x as u32 + 10,
                    y: login.rect.y as u32 + 10,
                    size: [w as u32, h as u32],
                })
            );
            interaction.key_with(Key::F4, Modifiers::default(), &mut events);
            assert_eq!(
                events.pop_front(),
                Some(UiEvent::DesignAction {
                    action: 22,
                    x: 0,
                    y: 0,
                    size: [w as u32, h as u32],
                })
            );
        }
        state = transition(state, 50, 9999, 0).unwrap();
        assert_eq!(state[0], 320);
        state = transition(state, 20, 0, 0).unwrap();
        assert_eq!(state[4], 1);
        state = transition(state, 60, 0, 0).unwrap();
        assert_eq!(state[4], 5, "OAuth is deliberately not connected");
        assert!(render(state, 0, 720).is_err());
    }

    #[test]
    fn design_panel_drag_keyboard_and_chrome_do_not_touch_monitors() {
        let state = transition(initial_state(), 24, 0, 0).unwrap();
        let plain = render(state, 1280, 720).unwrap();
        let changed = transition(state, 40, 0, 0).unwrap();
        let decorated = render(changed, 1280, 720).unwrap();
        assert_ne!(plain.pixels, decorated.pixels);
        let mw = (1280 - 128 - 40) / 2;
        for y in 86..86 + state[2] as usize - 46 {
            for x in 20..20 + mw - 16 {
                assert_eq!(plain.pixels[y * 1280 + x], decorated.pixels[y * 1280 + x]);
                let right_x = 1280 - mw - 12 + 8 + (x - 20);
                assert_eq!(
                    plain.pixels[y * 1280 + right_x],
                    decorated.pixels[y * 1280 + right_x]
                );
            }
        }
        let mut interaction = Interaction::new();
        interaction.set_design_mode(true, [1280, 720]);
        let mut events = VecDeque::new();
        let divider = plain
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::Design(50))
            .unwrap();
        interaction.pointer_down(
            &plain.hitmap,
            divider.rect.x as i32 + 2,
            divider.rect.y as i32 + 20,
            &mut events,
        );
        interaction.pointer_move(&plain.hitmap, 300, 300, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::DesignAction {
                action: 50,
                x: 300,
                y: 300,
                size: [1280, 720]
            })
        );
        let resized = transition(state, 50, 300, 300).unwrap();
        assert_eq!(resized[0], 300);
        for (key, action) in [
            (Key::F1, 23),
            (Key::F2, 20),
            (Key::F3, 21),
            (Key::F4, 22),
            (Key::Escape, 24),
        ] {
            interaction.key_with(key, Modifiers::default(), &mut events);
            assert_eq!(
                events.pop_front(),
                Some(UiEvent::DesignAction {
                    action,
                    x: 0,
                    y: 0,
                    size: [1280, 720]
                })
            );
            if action == 21 {
                interaction.key(Key::Escape, &mut events);
                assert_eq!(
                    events.pop_front(),
                    Some(UiEvent::DesignAction {
                        action: 24,
                        x: 0,
                        y: 0,
                        size: [1280, 720]
                    })
                );
                interaction.set_design_stream_keys_editing(false);
            }
        }
        assert_eq!(transition(state, 30, 0, 0).unwrap()[7] & 4, 4);
        assert_eq!(transition(state, 10, 0, 0).unwrap()[3], 1);
    }

    #[test]
    fn design_modals_block_background_and_resize_uses_current_window() {
        let base = transition(initial_state(), 24, 0, 0).unwrap();
        for action in [20, 21, 22, 31, 3] {
            let modal = transition(base, action, 0, 0).unwrap();
            let rendered = render(modal, 1280, 720).unwrap();
            assert!(rendered.hitmap.regions.iter().all(|region| {
                let UiHit::Design(id) = region.hit else {
                    return false;
                };
                matches!(
                    id,
                    10..=15 | 24 | 60 | 61 | 62 | 221 | 222 | 230 | 231 | 240 | 241
                )
            }));
            let close = rendered
                .hitmap
                .regions
                .iter()
                .find(|region| region.hit == UiHit::Design(24))
                .unwrap();
            assert_eq!(
                rendered
                    .hitmap
                    .hit(close.rect.x as i32 + 10, close.rect.y as i32 + 10),
                Some(UiHit::Design(24))
            );
            assert_eq!(transition(modal, 24, 0, 0).unwrap()[4], 0);
        }
        let resized = super::transition(base, 51, 1540, 400, [1920, 1080]).unwrap();
        assert_eq!(resized[1], 380);
        let resized = super::transition(resized, 52, 0, 330, [1920, 1080]).unwrap();
        assert_eq!(resized[2], 330);
        render(resized, 1920, 1080).unwrap();
        for (w, h) in [(1280, 720), (1600, 900), (1920, 1080), (3840, 2160)] {
            for zoom in [50, 180] {
                let mut state = base;
                state[0] = w as u32 / 4;
                state[1] = w as u32 / 4;
                state[2] = h as u32 / 3;
                state[5] = zoom;
                state[7] = 3;
                render(state, w, h).unwrap();
            }
        }
    }

    #[test]
    fn design_blood_labels_and_panel_positions_match_studio_contract() {
        let state = transition(initial_state(), 24, 0, 0).unwrap();
        for (w, h) in [(1280, 720), (1600, 900), (1920, 1080)] {
            let reply = liucast_blood::studio_design(w, h, state, 0, 0, 0).unwrap();
            let mut cursor = 10;
            let mut labels = Vec::new();
            while cursor < reply.len() {
                let header = &reply[cursor..cursor + 8];
                let length = header[7] as usize;
                cursor += 8;
                if header[0] == 2 {
                    let text: String = reply[cursor..cursor + length]
                        .iter()
                        .map(|value| char::from_u32(*value).unwrap())
                        .collect();
                    labels.push((text, header[1], header[2]));
                }
                cursor += length;
            }
            for title in ["Escenas", "Fuentes", "Nodos", "Inspector", "Mezclador"] {
                assert!(
                    labels.iter().any(|(text, _, _)| text == title),
                    "missing {title}"
                );
            }
            for title in ["Nueva", "Elige un nodo", "Anadir fuente"] {
                assert!(
                    labels.iter().any(|(text, _, _)| text == title),
                    "missing {title}"
                );
            }
            let preview = labels
                .iter()
                .find(|(text, _, _)| text == "PREVIEW")
                .unwrap();
            let program = labels
                .iter()
                .find(|(text, _, _)| text == "PROGRAMA")
                .unwrap();
            let mw = (w - 128 - 40) / 2;
            assert_eq!((preview.1, preview.2), (24, 64));
            assert_eq!((program.1, program.2), (w - mw, 64));
            let ui = render(state, w as usize, h as usize).unwrap();
            for id in 10..=15 {
                let node = ui
                    .hitmap
                    .regions
                    .iter()
                    .find(|region| {
                        region.hit == UiHit::Design(id) && region.rect.x > f64::from(state[0])
                    })
                    .unwrap();
                assert!(node.rect.x > f64::from(state[0]));
                assert!(node.rect.y >= f64::from(56 + state[2] + 84));
                assert!(node.rect.x + node.rect.width < f64::from(w - state[1]));
                assert!(node.rect.y + node.rect.height < f64::from(h - 108));
            }
        }
    }

    #[test]
    #[ignore]
    fn export_blood_design_captures_without_opening() {
        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/capturas");
        std::fs::create_dir_all(&directory).unwrap();
        let base = transition(initial_state(), 24, 0, 0).unwrap();
        for (name, w, h, state) in [
            ("blood-estudio-1280x720", 1280, 720, base),
            ("blood-estudio-1600x900", 1600, 900, base),
            (
                "blood-login-1280x720",
                1280,
                720,
                transition(base, 20, 0, 0).unwrap(),
            ),
            (
                "blood-lut-1280x720",
                1280,
                720,
                transition(base, 22, 0, 0).unwrap(),
            ),
            ("blood-inicio-1280x720", 1280, 720, initial_state()),
            ("blood-motor-1280x720", 1280, 720, base),
            (
                "blood-oauth-pendiente-1280x720",
                1280,
                720,
                transition(base, 20, 0, 0).unwrap(),
            ),
            (
                "blood-oauth-configurado-1280x720",
                1280,
                720,
                transition(base, 20, 0, 0).unwrap(),
            ),
            ("blood-oauth-formulario-1280x720", 1280, 720, {
                let mut state = base;
                state[4] = 7;
                state
            }),
            (
                "blood-sesiones-contrato-1280x720",
                1280,
                720,
                transition(base, 20, 0, 0).unwrap(),
            ),
            ("blood-borrado-local-1280x720", 1280, 720, {
                let mut state = base;
                state[4] = 8;
                state
            }),
            (
                "blood-restauracion-local-1280x720",
                1280,
                720,
                transition(base, 20, 0, 0).unwrap(),
            ),
            (
                "blood-renovacion-local-1280x720",
                1280,
                720,
                transition(base, 20, 0, 0).unwrap(),
            ),
            ("blood-claves-manual-1280x720", 1280, 720, {
                let mut state = base;
                state[4] = 9;
                state
            }),
            ("blood-lut-editor-1280x720", 1280, 720, {
                let mut state = base;
                state[4] = 3;
                state
            }),
        ] {
            let ui = if name == "blood-claves-manual-1280x720" {
                let mut snapshot = UiSnapshot::from_core(&UiCore::default());
                snapshot.design_stream_keys = Some(crate::StreamKeyView {
                    target: crate::StreamKeyTarget::Twitch,
                    characters: 12,
                    busy: false,
                });
                snapshot.status = "CONTRATO LOCAL / SIN CLAVE REAL / SIN GUARDADO REAL".into();
                render_live(&snapshot, state, w, h).unwrap()
            } else if name == "blood-lut-editor-1280x720" {
                render_live(&lut_editor_snapshot(), state, w, h).unwrap()
            } else if matches!(
                name,
                "blood-restauracion-local-1280x720" | "blood-renovacion-local-1280x720"
            ) {
                let mut snapshot = UiSnapshot::from_core(&UiCore::default());
                snapshot.design_oauth.twitch_ready = true;
                snapshot.design_oauth.youtube_ready = true;
                snapshot.status = if name == "blood-renovacion-local-1280x720" {
                    "CONTRATO LOCAL / SIN CUENTAS / SIN RENOVACION REAL"
                } else {
                    "CONTRATO LOCAL / SIN CUENTAS / TOKENS NO LEIDOS"
                }
                .into();
                render_live(&snapshot, state, w, h).unwrap()
            } else if name == "blood-borrado-local-1280x720" {
                let mut snapshot = UiSnapshot::from_core(&UiCore::default());
                snapshot.design_oauth.forget_youtube = true;
                snapshot.status = "CONTRATO LOCAL / SIN CUENTA REAL / SIN BORRADO REAL".into();
                render_live(&snapshot, state, w, h).unwrap()
            } else if name == "blood-sesiones-contrato-1280x720" {
                let mut snapshot = UiSnapshot::from_core(&UiCore::default());
                snapshot.design_oauth.twitch_ready = true;
                snapshot.design_oauth.youtube_ready = true;
                snapshot.design_oauth.twitch_validated = true;
                snapshot.design_oauth.youtube_validated = true;
                snapshot.status = "CONTRATO LOCAL / NO ES CUENTA REAL / EMITIR BLOQUEADO".into();
                render_live(&snapshot, state, w, h).unwrap()
            } else if name == "blood-oauth-formulario-1280x720" {
                render_live(&oauth_config_snapshot(), state, w, h).unwrap()
            } else if name == "blood-oauth-configurado-1280x720" {
                let mut core = UiCore::default();
                core.set_status(
                    "OAuth: Client IDs configurados; autoriza en el navegador. EMITIR bloqueado.",
                );
                let mut snapshot = UiSnapshot::from_core(&core);
                snapshot.design_oauth.twitch_ready = true;
                snapshot.design_oauth.youtube_ready = true;
                render_live(&snapshot, state, w, h).unwrap()
            } else if name == "blood-motor-1280x720" || name == "blood-oauth-pendiente-1280x720" {
                render_live(&UiSnapshot::from_core(&UiCore::default()), state, w, h).unwrap()
            } else {
                render(state, w, h).unwrap()
            };
            let stride = (w * 3 + 3) & !3;
            let mut bytes = vec![0; 54 + stride * h];
            bytes[..2].copy_from_slice(b"BM");
            let size = bytes.len() as u32;
            bytes[2..6].copy_from_slice(&size.to_le_bytes());
            bytes[10..14].copy_from_slice(&54u32.to_le_bytes());
            bytes[14..18].copy_from_slice(&40u32.to_le_bytes());
            bytes[18..22].copy_from_slice(&(w as u32).to_le_bytes());
            bytes[22..26].copy_from_slice(&(h as u32).to_le_bytes());
            bytes[26..28].copy_from_slice(&1u16.to_le_bytes());
            bytes[28..30].copy_from_slice(&24u16.to_le_bytes());
            for y in 0..h {
                for x in 0..w {
                    let p = ui.pixels[(h - y - 1) * w + x].to_le_bytes();
                    let i = 54 + y * stride + x * 3;
                    bytes[i..i + 3].copy_from_slice(&p[..3]);
                }
            }

            std::fs::write(directory.join(format!("{name}.bmp")), bytes).unwrap();
        }
    }

    #[test]
    #[ignore]
    fn export_nueva_ui_captures_without_opening() {
        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/capturas");
        std::fs::create_dir_all(&directory).unwrap();
        let base = transition(initial_state(), 24, 0, 0).unwrap();
        let live = UiSnapshot::from_core(&UiCore::default());
        let shots: [(&str, usize, usize, [u32; 8], bool); 8] = [
            ("nueva-inicio-1280x720", 1280, 720, initial_state(), true),
            ("nueva-estudio-1280x720", 1280, 720, base, true),
            ("nueva-estudio-1600x900", 1600, 900, base, true),
            (
                "nueva-login-1280x720",
                1280,
                720,
                transition(base, 20, 0, 0).unwrap(),
                true,
            ),
            (
                "nueva-claves-1280x720",
                1280,
                720,
                transition(base, 21, 0, 0).unwrap(),
                true,
            ),
            (
                "nueva-lut-1280x720",
                1280,
                720,
                transition(base, 22, 0, 0).unwrap(),
                true,
            ),
            (
                "nueva-oscuro-1280x720",
                1280,
                720,
                transition(base, 40, 0, 0).unwrap(),
                true,
            ),
            (
                "nueva-anadir-1280x720",
                1280,
                720,
                transition(base, 31, 0, 0).unwrap(),
                true,
            ),
        ];
        for (name, w, h, state, engine) in shots {
            let ui = if engine {
                render_live(&live, state, w, h).unwrap()
            } else {
                render(state, w, h).unwrap()
            };
            let stride = (w * 3 + 3) & !3;
            let mut bytes = vec![0; 54 + stride * h];
            bytes[..2].copy_from_slice(b"BM");
            let size = bytes.len() as u32;
            bytes[2..6].copy_from_slice(&size.to_le_bytes());
            bytes[10..14].copy_from_slice(&54u32.to_le_bytes());
            bytes[14..18].copy_from_slice(&40u32.to_le_bytes());
            bytes[18..22].copy_from_slice(&(w as u32).to_le_bytes());
            bytes[22..26].copy_from_slice(&(h as u32).to_le_bytes());
            bytes[26..28].copy_from_slice(&1u16.to_le_bytes());
            bytes[28..30].copy_from_slice(&24u16.to_le_bytes());
            for y in 0..h {
                for x in 0..w {
                    let p = ui.pixels[(h - y - 1) * w + x].to_le_bytes();
                    let i = 54 + y * stride + x * 3;
                    bytes[i..i + 3].copy_from_slice(&p[..3]);
                }
            }
            std::fs::write(directory.join(format!("{name}.bmp")), bytes).unwrap();
        }
    }

    #[test]
    #[ignore]
    fn export_rebuild_ui_captures_without_opening() {
        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/capturas");
        std::fs::create_dir_all(&directory).unwrap();
        let live = UiSnapshot::from_core(&UiCore::default());
        let estudio = transition(initial_state(), 24, 0, 0).unwrap();
        let oscuro = transition(estudio, 40, 0, 0).unwrap();
        let shots: [(&str, [u32; 8], bool, bool); 5] = [
            ("rebuild-inicio-1280x720", initial_state(), false, false),
            ("rebuild-estudio-1280x720", estudio, false, false),
            ("rebuild-ajustes-1280x720", estudio, true, false),
            ("rebuild-oscuro-1280x720", oscuro, false, false),
            ("rebuild-estudio-disabled-1280x720", estudio, false, true),
        ];
        for (name, state, ajustes, disabled) in shots {
            screens::reset();
            if ajustes {
                screens::toggle_settings();
            }
            let mut snapshot = live.clone();
            if disabled {
                snapshot.status =
                    "FADE NO DISPONIBLE: falta compositor de transicion real; usa CUT".into();
            }
            let ui = render_live(&snapshot, state, 1280, 720).unwrap();
            let w = 1280usize;
            let h = 720usize;
            let stride = (w * 3 + 3) & !3;
            let mut bytes = vec![0; 54 + stride * h];
            bytes[..2].copy_from_slice(b"BM");
            let size = bytes.len() as u32;
            bytes[2..6].copy_from_slice(&size.to_le_bytes());
            bytes[10..14].copy_from_slice(&54u32.to_le_bytes());
            bytes[14..18].copy_from_slice(&40u32.to_le_bytes());
            bytes[18..22].copy_from_slice(&(w as u32).to_le_bytes());
            bytes[22..26].copy_from_slice(&(h as u32).to_le_bytes());
            bytes[26..28].copy_from_slice(&1u16.to_le_bytes());
            bytes[28..30].copy_from_slice(&24u16.to_le_bytes());
            for y in 0..h {
                for x in 0..w {
                    let p = ui.pixels[(h - y - 1) * w + x].to_le_bytes();
                    let i = 54 + y * stride + x * 3;
                    bytes[i..i + 3].copy_from_slice(&p[..3]);
                }
            }
            std::fs::write(directory.join(format!("{name}.bmp")), bytes).unwrap();
        }
        screens::reset();
    }

    fn lut_editor_snapshot() -> UiSnapshot {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::PaletteAdd(NodeKind::Filter(FilterKind::Lut)))
            .unwrap();
        let mut snapshot = UiSnapshot::from_core(&core);
        snapshot.design_lut_editor = Some(crate::LutEditorView {
            node: snapshot.selected_node.unwrap(),
            path: "grado.cube".into(),
            error: None,
            loading: false,
        });
        snapshot
    }

    #[test]
    fn oauth_config_geometry_text_and_clicks_keep_monitors_and_block_background() {
        let snapshot = oauth_config_snapshot();
        let mut state = initial_state();
        state[4] = 7;
        for (w, h) in [(1280, 720), (1920, 1080), (2560, 1440)] {
            let ui = render_live(&snapshot, state, w, h).unwrap();
            let mut interaction = Interaction::new();
            interaction.set_design_mode(true, [w as u32, h as u32]);
            interaction.set_design_oauth_editing(true);
            let mut events = VecDeque::new();
            for action in [24, 206, 207, 208, 209] {
                let region = ui
                    .hitmap
                    .regions
                    .iter()
                    .find(|region| region.hit == UiHit::Design(action))
                    .unwrap();
                assert!(region.rect.x >= 0.0 && region.rect.y >= 48.0 + state[2] as f64);
                assert!(region.rect.x + region.rect.width <= w as f64);
                assert!(region.rect.y + region.rect.height <= h as f64);
                assert_eq!(
                    ui.hitmap
                        .hit(region.rect.x as i32 + 10, region.rect.y as i32 + 10),
                    Some(UiHit::Design(action))
                );
                interaction.pointer_down(
                    &ui.hitmap,
                    region.rect.x as i32 + 10,
                    region.rect.y as i32 + 10,
                    &mut events,
                );
                assert_eq!(
                    events.pop_front(),
                    Some(UiEvent::DesignAction {
                        action,
                        x: region.rect.x as u32 + 10,
                        y: region.rect.y as u32 + 10,
                        size: [w as u32, h as u32]
                    })
                );
            }
            assert!(ui
                .hitmap
                .regions
                .iter()
                .all(|region| matches!(region.hit, UiHit::Design(24 | 206..=209))));
            assert_eq!(ui.hitmap.hit(20, 400), None);
        }
        let mut busy = snapshot.clone();
        busy.design_oauth.busy = true;
        let ui = render_live(&busy, state, 1280, 720).unwrap();
        assert!(ui
            .hitmap
            .regions
            .iter()
            .all(|region| region.hit != UiHit::Design(208)));
        for action in [24, 206, 207, 209] {
            assert!(ui
                .hitmap
                .regions
                .iter()
                .any(|region| region.hit == UiHit::Design(action)));
        }
        let mut payload = vec![0; 21];
        for index in 0..13 {
            let value = match index {
                10 => "public-client_",
                11 => "public.apps.googleusercontent.com",
                _ => "",
            };
            payload.push(value.len() as u32);
            payload.extend(value.bytes().map(u32::from));
        }
        payload.push(0);
        let reply = liucast_blood::studio_design_editor(1280, 720, state, &payload).unwrap();
        let mut cursor = 10;
        let mut texts = Vec::new();
        let mut monitors = 0;
        while cursor < reply.len() {
            let length = reply[cursor + 7] as usize;
            if reply[cursor] == 2 {
                texts.push(
                    reply[cursor + 8..cursor + 8 + length]
                        .iter()
                        .map(|word| char::from(*word as u8))
                        .collect::<String>(),
                );
            }
            if reply[cursor] == 5 {
                monitors += 1;
            }
            cursor += 8 + length;
        }
        assert_eq!(monitors, 2);
        for expected in [
            "public-client_",
            "public.apps.googleusercontent.com",
            "No pegues secretos, tokens ni claves.",
            "Aplicar",
        ] {
            assert!(texts.iter().any(|text| text == expected));
        }
    }

    fn oauth_config_snapshot() -> UiSnapshot {
        let mut snapshot = UiSnapshot::from_core(&UiCore::default());
        snapshot.design_oauth.configuration = Some(crate::OAuthConfigView {
            client_ids: [
                "fixture-public-client".into(),
                "fixture.apps.googleusercontent.com".into(),
            ],
            selected: 1,
        });
        snapshot.status = "Solo IDs publicos de apps registradas. Sin login de prueba.".into();
        snapshot
    }

    #[test]
    fn live_lut_popup_geometry_actions_and_busy_barrier() {
        let mut snapshot = lut_editor_snapshot();
        let mut state = transition(initial_state(), 24, 0, 0).unwrap();
        state[4] = 3;
        for (w, h) in [(1280, 720), (1920, 1080)] {
            let ui = render_live(&snapshot, state, w, h).unwrap();
            for action in [24, 96, 97, 98, 99, 200, 202, 203, 204] {
                let region = ui
                    .hitmap
                    .regions
                    .iter()
                    .find(|r| r.hit == UiHit::Design(action))
                    .unwrap();
                assert!(region.rect.x >= 0.0 && region.rect.y >= 0.0);
                assert!(region.rect.x + region.rect.width <= w as f64);
                assert!(region.rect.y + region.rect.height <= h as f64);
                assert_eq!(
                    ui.hitmap
                        .hit(region.rect.x as i32 + 10, region.rect.y as i32 + 10),
                    Some(UiHit::Design(action))
                );
            }
            assert!(ui
                .hitmap
                .regions
                .iter()
                .all(|r| matches!(r.hit, UiHit::Design(24 | 96..=99 | 200 | 202..=204))));
            assert_eq!(ui.hitmap.hit(20, 400), None);
        }
        snapshot.design_lut_editor.as_mut().unwrap().loading = true;
        let ui = render_live(&snapshot, state, 1280, 720).unwrap();
        assert!(!ui.hitmap.regions.is_empty());
        assert!(ui.hitmap.regions.iter().all(|r| r.hit == UiHit::Design(24)));
    }
    #[test]
    fn session_labels_require_freshness_flags_without_implying_emission() {
        let state = transition(initial_state(), 20, 0, 0).unwrap();
        let mut payload = vec![0; 32];
        for fresh in [true, false] {
            payload[0] = (1 << 13) | (1 << 14) | if fresh { (1 << 17) | (1 << 18) } else { 0 };
            let reply = liucast_blood::studio_design_live(1280, 720, state, &payload).unwrap();
            let mut cursor = 10;
            let mut texts = Vec::new();
            while cursor < reply.len() {
                let length = reply[cursor + 7] as usize;
                if reply[cursor] == 2 {
                    texts.push(
                        reply[cursor + 8..cursor + 8 + length]
                            .iter()
                            .map(|word| char::from(*word as u8))
                            .collect::<String>(),
                    );
                }
                cursor += 8 + length;
            }
            for label in if fresh {
                ["Twitch listo", "YouTube listo"]
            } else {
                ["Entrar con Twitch", "Entrar con YouTube"]
            } {
                assert!(texts.iter().any(|text| text == label));
            }
            assert!(texts.iter().any(|text| text == "Emitir"));
            assert!(!texts.iter().any(|text| text == "EN VIVO"));
        }
    }

    #[test]
    fn live_oauth_modal_disables_unconnected_providers_and_retains_close() {
        let state = transition(initial_state(), 20, 0, 0).unwrap();
        let ui = render_live(&UiSnapshot::from_core(&UiCore::default()), state, 1280, 720).unwrap();
        assert!(!ui.hitmap.regions.is_empty());
        assert!(ui
            .hitmap
            .regions
            .iter()
            .all(|region| matches!(region.hit, UiHit::Design(24 | 62 | 221 | 222))));
        assert_eq!(ui.hitmap.regions.len(), 4);
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Design(62)));
        let mut snapshot = UiSnapshot::from_core(&UiCore::default());
        snapshot.design_oauth.twitch_ready = true;
        let ui = render_live(&snapshot, state, 1280, 720).unwrap();
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Design(240)));
        assert!(!ui
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Design(241)));
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Design(230)));
        assert!(ui
            .hitmap
            .regions
            .iter()
            .all(|region| region.hit != UiHit::Design(231)));
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Design(60)));
        assert!(ui
            .hitmap
            .regions
            .iter()
            .all(|region| region.hit != UiHit::Design(61)));
        snapshot.design_oauth.youtube_ready = true;
        let ui = render_live(&snapshot, state, 1280, 720).unwrap();
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Design(241)));
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Design(231)));
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Design(61)));
        snapshot.design_oauth.busy = true;
        let ui = render_live(&snapshot, state, 1280, 720).unwrap();
        assert!(ui
            .hitmap
            .regions
            .iter()
            .all(|region| region.hit == UiHit::Design(24)));
    }

    #[test]
    fn stored_session_controls_have_real_clicks_and_remain_below_maximum_monitors() {
        for (w, h) in [(1280, 720), (1920, 1080), (2560, 1440)] {
            let mut state = initial_state();
            state[4] = 1;
            state[2] = h as u32 / 3;
            let mut snapshot = UiSnapshot::from_core(&UiCore::default());
            snapshot.design_oauth.twitch_ready = true;
            snapshot.design_oauth.youtube_ready = true;
            let ui = render_live(&snapshot, state, w, h).unwrap();
            assert_eq!(ui.hitmap.regions.len(), 10);
            let mut interaction = Interaction::new();
            interaction.set_design_mode(true, [w as u32, h as u32]);
            let mut events = VecDeque::new();
            for action in [230, 231, 240, 241, 24] {
                let region = ui
                    .hitmap
                    .regions
                    .iter()
                    .find(|region| region.hit == UiHit::Design(action))
                    .unwrap();
                assert!(region.rect.y >= 48.0 + state[2] as f64);
                assert!(region.rect.y + region.rect.height <= (h - 112) as f64);
                assert!(region.rect.x >= 0.0 && region.rect.x + region.rect.width <= w as f64);
                let x = region.rect.x as i32 + 10;
                let y = region.rect.y as i32 + 10;
                interaction.pointer_down(&ui.hitmap, x, y, &mut events);
                assert_eq!(
                    events.pop_front(),
                    Some(UiEvent::DesignAction {
                        action,
                        x: x as u32,
                        y: y as u32,
                        size: [w as u32, h as u32]
                    })
                );
            }
            assert_eq!(ui.hitmap.hit(20, 400), None);
            let mut payload = vec![0; 35];
            payload[0] = (1 << 13) | (1 << 14);
            let reply =
                liucast_blood::studio_design_editor(w as u32, h as u32, state, &payload).unwrap();
            let mut cursor = 10;
            let mut texts = Vec::new();
            let mut monitors = 0;
            while cursor < reply.len() {
                let length = reply[cursor + 7] as usize;
                if reply[cursor] == 2 {
                    texts.push(
                        reply[cursor + 8..cursor + 8 + length]
                            .iter()
                            .map(|word| char::from(*word as u8))
                            .collect::<String>(),
                    );
                }
                if reply[cursor] == 5 {
                    monitors += 1;
                }
                cursor += 8 + length;
            }
            assert_eq!(monitors, 2);
            for expected in [
                "Restaurar Twitch",
                "Restaurar YouTube",
                "Renovar Twitch",
                "Renovar YouTube",
                "Usa el ID publico. Nunca pegues el secreto.",
            ] {
                assert!(texts.iter().any(|text| text == expected));
            }
        }
    }

    #[test]
    fn stream_key_form_is_masked_clickable_and_below_video_with_busy_barrier() {
        for (w, h) in [(1280, 720), (1920, 1080), (2560, 1440)] {
            let mut state = initial_state();
            state[4] = 9;
            state[2] = h as u32 / 3;
            let mut snapshot = UiSnapshot::from_core(&UiCore::default());
            snapshot.design_stream_keys = Some(crate::StreamKeyView {
                target: crate::StreamKeyTarget::Twitch,
                characters: 7,
                busy: false,
            });
            let ui = render_live(&snapshot, state, w, h).unwrap();
            assert_eq!(ui.hitmap.regions.len(), 7);
            let mut interaction = Interaction::new();
            interaction.set_design_mode(true, [w as u32, h as u32]);
            interaction.set_design_stream_keys_editing(true);
            let mut events = VecDeque::new();
            for action in [260, 261, 262, 263, 264, 266, 24] {
                let hit = ui
                    .hitmap
                    .regions
                    .iter()
                    .find(|hit| hit.hit == UiHit::Design(action))
                    .unwrap();
                assert!(hit.rect.y >= 48.0 + state[2] as f64);
                assert!(hit.rect.y + hit.rect.height <= (h - 112) as f64);
                assert!(hit.rect.x >= 0.0 && hit.rect.x + hit.rect.width <= w as f64);
                let x = hit.rect.x as i32 + 8;
                let y = hit.rect.y as i32 + 8;
                interaction.pointer_down(&ui.hitmap, x, y, &mut events);
                assert_eq!(
                    events.pop_front(),
                    Some(UiEvent::DesignAction {
                        action,
                        x: x as u32,
                        y: y as u32,
                        size: [w as u32, h as u32]
                    })
                );
            }
            assert_eq!(ui.hitmap.hit(20, 400), None);
            let mut payload = vec![0; 21];
            payload[0] = 1 << 21;
            for index in 0..13 {
                let label = match index {
                    10 => "TWITCH",
                    11 => "*******_",
                    12 => "7 CARACTERES / NO SE LEEN CLAVES EXISTENTES",
                    _ => "",
                };
                payload.push(label.len() as u32);
                payload.extend(label.bytes().map(u32::from));
            }
            payload.push(0);
            let reply =
                liucast_blood::studio_design_editor(w as u32, h as u32, state, &payload).unwrap();
            let mut cursor = 10;
            let mut texts = Vec::new();
            let mut monitors = 0;
            while cursor < reply.len() {
                let length = reply[cursor + 7] as usize;
                if reply[cursor] == 2 {
                    texts.push(
                        reply[cursor + 8..cursor + 8 + length]
                            .iter()
                            .map(|word| char::from(*word as u8))
                            .collect::<String>(),
                    );
                }
                if reply[cursor] == 5 {
                    monitors += 1;
                }
                cursor += 8 + length;
            }
            assert_eq!(monitors, 2);
            for expected in [
                "*******_",
                "Guardar reemplaza la clave local. No emite.",
                "Pega la clave. Nunca se muestra completa.",
            ] {
                assert!(texts.iter().any(|text| text == expected));
            }
            snapshot.design_stream_keys.as_mut().unwrap().characters = 0;
            let empty = render_live(&snapshot, state, w, h).unwrap();
            assert_eq!(empty.hitmap.regions.len(), 5);
            assert!(!empty
                .hitmap
                .regions
                .iter()
                .any(|hit| matches!(hit.hit, UiHit::Design(260 | 264))));
            snapshot.design_stream_keys.as_mut().unwrap().busy = true;
            assert!(render_live(&snapshot, state, w, h)
                .unwrap()
                .hitmap
                .regions
                .is_empty());
        }
    }

    #[test]
    fn confirmed_local_removal_has_only_explicit_clicks_and_never_covers_video() {
        use super::super::interaction::{Interaction, Key};
        for (width, height) in [(1280, 720), (1920, 1080), (2560, 1440)] {
            let mut state = initial_state();
            state[4] = 8;
            state[2] = height as u32 / 3;
            for youtube in [false, true] {
                let mut snapshot = UiSnapshot::from_core(&UiCore::default());
                snapshot.design_oauth.forget_youtube = youtube;
                let ui = render_live(&snapshot, state, width, height).unwrap();
                assert_eq!(ui.hitmap.regions.len(), 2);
                let mut texts = Vec::new();
                let mut payload = vec![0; 35];
                payload[0] = u32::from(youtube) << 19;
                let commands = liucast_blood::studio_design_editor(
                    width as u32,
                    height as u32,
                    state,
                    &payload,
                )
                .unwrap();
                let mut cursor = 10;
                let mut monitors = Vec::new();
                let mut modal = None;
                while cursor < commands.len() {
                    let command = &commands[cursor..];
                    let length = command[7] as usize;
                    if command[0] == 2 {
                        texts.push(
                            String::from_utf8(
                                command[8..8 + length]
                                    .iter()
                                    .map(|word| *word as u8)
                                    .collect(),
                            )
                            .unwrap(),
                        );
                    }
                    if command[6] == 223 || command[6] == 24 {
                        assert!(command[2] >= 48 + state[2]);
                        assert!(command[2] + command[4] <= height as u32 - 112);
                    }
                    if command[0] == 5 {
                        monitors.push((command[1], command[2], command[3], command[4]));
                    }
                    if command[0] == 3 && command[3] == 560 && command[4] == 230 {
                        modal = Some((command[1], command[2], command[3], command[4]));
                    }
                    cursor += 8 + length;
                }
                assert_eq!(monitors.len(), 2);
                let (mx, my, mw, mh) = modal.unwrap();
                for (x, y, w, h) in monitors {
                    assert!(x + w <= mx || mx + mw <= x || y + h <= my || my + mh <= y);
                }
                assert!(texts.iter().any(|text| text.ends_with(if youtube {
                    "YouTube"
                } else {
                    "Twitch"
                })));
                assert!(texts
                    .iter()
                    .any(|text| text.contains("No cierra tu cuenta")));
                assert!(texts.iter().any(|text| text.contains("Esc cancela")));
                assert!(texts.iter().any(|text| text.contains("No borra claves")));
                for region in &ui.hitmap.regions {
                    assert!(matches!(region.hit, UiHit::Design(223 | 24)));
                    assert!(
                        region.rect.x >= 0.0 && region.rect.x + region.rect.width <= width as f64
                    );
                    let mut interaction = Interaction::new();
                    interaction.set_design_mode(true, [width as u32, height as u32]);
                    let mut events = VecDeque::new();
                    let x = region.rect.x as i32 + 10;
                    let y = region.rect.y as i32 + 10;
                    interaction.pointer_down(&ui.hitmap, x, y, &mut events);
                    assert_eq!(
                        events.pop_front(),
                        Some(UiEvent::DesignAction {
                            action: match region.hit {
                                UiHit::Design(id) => id,
                                _ => unreachable!(),
                            },
                            x: x as u32,
                            y: y as u32,
                            size: [width as u32, height as u32]
                        })
                    );
                    interaction.pointer_up(&mut events);
                    interaction.key(Key::Enter, &mut events);
                    assert!(events.is_empty());
                    interaction.key(Key::Escape, &mut events);
                    assert!(matches!(
                        events.pop_front(),
                        Some(UiEvent::DesignAction { action: 24, .. })
                    ));
                }
                snapshot.design_oauth.busy = true;
                let busy = render_live(&snapshot, state, width, height).unwrap();
                assert_eq!(busy.hitmap.regions.len(), 1);
                assert_eq!(busy.hitmap.regions[0].hit, UiHit::Design(24));
            }
        }
    }

    #[test]
    fn live_monitors_use_independent_engine_frames_without_chrome_or_copies() {
        let mut core = UiCore::default();
        core.set_preview_frame(CANVAS_LANDSCAPE, 1, 1, 1, vec![0x112233])
            .unwrap();
        core.apply(UiCoreEvent::StudioCut).unwrap();
        core.set_preview_frame(CANVAS_LANDSCAPE, 2, 1, 1, vec![0x445566])
            .unwrap();
        let snapshot = UiSnapshot::from_core(&core);
        let state = transition(initial_state(), 24, 0, 0).unwrap();
        let rendered = render_live(&snapshot, state, 1280, 720).unwrap();
        assert_eq!(rendered.pixels[120 * 1280 + 300], 0x445566);
        assert_eq!(rendered.pixels[120 * 1280 + 980], 0x112233);
        let decorated =
            render_live(&snapshot, transition(state, 40, 0, 0).unwrap(), 1280, 720).unwrap();
        let mw = (1280 - 128 - 40) / 2;
        for y in 86..86 + state[2] as usize - 46 {
            for x in 20..20 + mw - 16 {
                assert_eq!(
                    rendered.pixels[y * 1280 + x],
                    decorated.pixels[y * 1280 + x]
                );
                let right_x = 1280 - mw - 12 + 8 + (x - 20);
                assert_eq!(
                    rendered.pixels[y * 1280 + right_x],
                    decorated.pixels[y * 1280 + right_x]
                );
            }
        }
        assert!(std::sync::Arc::ptr_eq(
            &snapshot.preview.landscape.pixels,
            &core.preview().landscape.pixels
        ));
        let mut unsupported = snapshot.clone();
        unsupported.target_os = "windows".into();
        assert!(
            render_live(&unsupported, state, 1280, 720)
                .unwrap()
                .hitmap
                .regions
                .iter()
                .all(|region| region.hit != UiHit::Design(3)),
            "unsupported platform must not enable real recording"
        );
        for (index, node) in snapshot.graph.nodes.iter().take(6).enumerate() {
            let (inputs, outputs) = node.kind.ports();
            for (offset, ports) in [(0, inputs), (8, outputs)] {
                for port in 0..ports.len() {
                    let id = 100 + index as u32 * 16 + offset + port as u32;
                    assert!(
                        rendered
                            .hitmap
                            .regions
                            .iter()
                            .any(|region| region.hit == UiHit::Design(id)),
                        "missing actual port {id}"
                    );
                }
            }
        }
        let mut renamed = snapshot.clone();
        renamed.scenes[0].name = "ACTUAL ENGINE SCENE".into();
        assert_ne!(
            render_live(&renamed, state, 1280, 720).unwrap().pixels,
            rendered.pixels
        );
        let mut disconnected = snapshot.clone();
        disconnected.graph.edges.clear();
        let without_wires = render_live(&disconnected, state, 1280, 720).unwrap();
        assert!(
            (state[2] as usize + 140..608).any(|y| (240..1000)
                .any(|x| rendered.pixels[y * 1280 + x] != without_wires.pixels[y * 1280 + x])),
            "editor must draw actual graph edges, not preset wires"
        );
    }

    #[test]
    #[ignore]
    fn benchmark_blood_live_renderer() {
        let mut core = UiCore::default();
        core.set_preview_frame(CANVAS_LANDSCAPE, 1, 320, 180, vec![0x112233; 320 * 180])
            .unwrap();
        core.apply(UiCoreEvent::StudioCut).unwrap();
        let snapshot = UiSnapshot::from_core(&core);
        let state = transition(initial_state(), 24, 0, 0).unwrap();
        let rss_before = liucast_sys::rss_kb();
        for live in [false, true] {
            let start = std::time::Instant::now();
            for _ in 0..100 {
                let frame = if live {
                    render_live(&snapshot, state, 1280, 720).unwrap()
                } else {
                    super::super::nodal::render(&snapshot, 1280, 720).unwrap()
                };
                std::hint::black_box(frame);
            }
            eprintln!(
                "renderer={} frames=100 average_ms={:.3}",
                if live { "blood-live" } else { "studio-lite" },
                start.elapsed().as_secs_f64() * 10.0
            );
        }
        eprintln!("RSS before/after kB: {:?}/{:?}; fixture frames shared, no recording or physical capture", rss_before, liucast_sys::rss_kb());
    }

    #[test]
    fn live_buscar_and_error_log_use_distinct_hits() {
        screens::reset();
        let snapshot = UiSnapshot::from_core(&UiCore::default());
        let state = transition(initial_state(), 24, 0, 0).unwrap();
        let ui = render_live(&snapshot, state, 1280, 720).unwrap();
        let buscar = ui
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::Design(39))
            .expect("Buscar");
        let errores = ui
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::Design(54))
            .expect("Errores");
        assert_ne!(buscar.rect.y, errores.rect.y);
        let mut interaction = Interaction::new();
        interaction.set_design_mode(true, [1280, 720]);
        let mut events = VecDeque::new();
        let bx = buscar.rect.x as i32 + 8;
        let by = buscar.rect.y as i32 + 8;
        interaction.pointer_down(&ui.hitmap, bx, by, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(crate::UiEvent::DesignAction {
                action: 39,
                x: bx as u32,
                y: by as u32,
                size: [1280, 720]
            })
        );
        assert!(!screens::error_log_open());
        let ui = render_live(&snapshot, state, 1280, 720).unwrap();
        let errores = ui
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::Design(54))
            .expect("Errores");
        events.clear();
        interaction.pointer_down(
            &ui.hitmap,
            errores.rect.x as i32 + 8,
            errores.rect.y as i32 + 8,
            &mut events,
        );
        assert!(events.is_empty());
        assert!(screens::error_log_open());
        screens::close_overlays();
        screens::reset();
    }

    #[test]
    fn live_1280_fuentes_and_inspector_hits_stay_inside_their_panels() {
        screens::reset();
        let snapshot = UiSnapshot::from_core(&UiCore::default());
        let state = transition(initial_state(), 24, 0, 0).unwrap();
        let ui = render_live(&snapshot, state, 1280, 720).unwrap();
        let left = f64::from(state[0]);
        let right = 1280.0 - f64::from(state[1]);
        let bottom = 720.0 - 108.0;
        for region in &ui.hitmap.regions {
            if matches!(region.hit, UiHit::SelectListedNode(_)) {
                assert!(region.rect.x >= 0.0 && region.rect.x + region.rect.width <= left);
                assert!(region.rect.y + region.rect.height <= bottom - 48.0);
            }
            if matches!(region.hit, UiHit::InspectorRow(_, _)) {
                assert!(region.rect.x >= right);
                assert!(region.rect.y + region.rect.height <= bottom);
            }
        }
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| matches!(region.hit, UiHit::SelectListedNode(_))));
        screens::reset();
    }
}
