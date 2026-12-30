//! Independent Blood design host: command validation and rasterization only.
use super::*;

pub fn initial_state() -> [u32; 8] {
    [220, 260, 210, 0, 4, 100, 0, 0]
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

pub(super) fn render(state: [u32; 8], width: usize, height: usize) -> Result<RenderedUi, UiError> {
    let reply = liucast_blood::studio_design(width as u32, height as u32, state, 0, 0, 0)
        .map_err(|error| UiError::Native(error.to_string()))?;
    let mut pixels = vec![0; width * height];
    let mut hitmap = HitMap {
        window: (width as i32, height as i32),
        ..HitMap::default()
    };
    let mut cursor = 10;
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
            1 | 3 if length == 0 => {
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
                if kind == 3 && w >= 8 && h >= 8 {
                    for row in 0..4 {
                        let span = 4 - row;
                        for (cx, cy) in [
                            (x, y + row),
                            (x + w - span, y + row),
                            (x, y + h - row - 1),
                            (x + w - span, y + h - row - 1),
                        ] {
                            rectangle(
                                &mut pixels,
                                width,
                                height,
                                cx as i32,
                                cy as i32,
                                span as i32,
                                1,
                                0x050c18,
                            );
                        }
                    }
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
                            .filter(char::is_ascii)
                            .ok_or_else(|| UiError::Native("non-ASCII design label".into()))
                    })
                    .collect::<Result<String, UiError>>()?;
                draw_text(
                    &mut pixels,
                    width,
                    height,
                    x as i32,
                    y as i32,
                    1,
                    color,
                    &text,
                    (x + w) as i32,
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
    use std::collections::VecDeque;

    fn transition(state: [u32; 8], action: u32, x: u32, y: u32) -> Result<[u32; 8], UiError> {
        super::transition(state, action, x, y, [1280, 720])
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
                ui.pixels[100 * w + 24],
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
        let changed = transition(transition(state, 40, 0, 0).unwrap(), 41, 0, 0).unwrap();
        let decorated = render(changed, 1280, 720).unwrap();
        assert_ne!(plain.pixels, decorated.pixels);
        for y in 42..state[2] as usize + 42 {
            for x in 12..(1280 - 152) / 2 + 12 {
                assert_eq!(plain.pixels[y * 1280 + x], decorated.pixels[y * 1280 + x]);
                let right = 1280 - x - 1;
                assert_eq!(
                    plain.pixels[y * 1280 + right],
                    decorated.pixels[y * 1280 + right]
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
        }
        assert_eq!(transition(state, 30, 0, 0).unwrap()[7] & 4, 4);
        assert_eq!(transition(state, 10, 0, 0).unwrap()[3], 1);
    }

    #[test]
    fn design_modals_block_background_and_resize_uses_current_window() {
        let base = transition(initial_state(), 24, 0, 0).unwrap();
        for action in [20, 21, 22, 23, 31, 3] {
            let modal = transition(base, action, 0, 0).unwrap();
            let rendered = render(modal, 1280, 720).unwrap();
            assert!(rendered.hitmap.regions.iter().all(|region| {
                let UiHit::Design(id) = region.hit else {
                    return false;
                };
                matches!(id, 10..=15 | 24 | 60 | 61)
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
            for title in [
                "ESCENAS",
                "FUENTES",
                "NODOS // PREVIEW",
                "INSPECTOR",
                "MEZCLADOR / SIN AUDIO",
            ] {
                assert!(
                    labels.iter().any(|(text, _, _)| text == title),
                    "missing {title}"
                );
            }
            let preview = labels
                .iter()
                .find(|(text, _, _)| text == "PREVIEW / PREPARACION")
                .unwrap();
            let program = labels
                .iter()
                .find(|(text, _, _)| text == "PROGRAMA / SALIDA")
                .unwrap();
            assert_eq!((preview.1, preview.2), (24, 52));
            assert_eq!((program.1, program.2), (w - (w - 152) / 2, 52));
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
                assert!(node.rect.y >= f64::from(48 + state[2] + 68));
                assert!(node.rect.x + node.rect.width < f64::from(w - state[1]));
                assert!(node.rect.y + node.rect.height < f64::from(h - 112));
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
        ] {
            let ui = render(state, w, h).unwrap();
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
}
