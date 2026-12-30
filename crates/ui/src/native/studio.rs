use super::*;

const BG: u32 = 0x080f20;
const PANEL: u32 = 0x101e32;
const TEXT: u32 = 0xe3f2ff;
const ACCENT: u32 = 0x47d7ea;
const MAGENTA: u32 = 0xef79d8;
const AMBER: u32 = 0xffc66d;

fn label(p: &mut [u32], w: usize, position: (i32, i32), text: &str, color: u32, end: i32) {
    let h = p.len() / w;
    let (x, y) = position;
    draw_text(p, w, h, x, y, 1, color, text, end);
}

pub(super) fn render(snapshot: &UiSnapshot, w: usize, h: usize) -> RenderedUi {
    let w = w.clamp(MIN_WIDTH, MAX_WIDTH);
    let h = h.clamp(MIN_HEIGHT, MAX_HEIGHT);
    let wi = w as i32;
    let hi = h as i32;
    let state = &snapshot.workspace;
    let geometry = liucast_blood::studio_geometry(
        w as u32,
        h as u32,
        state.left_panel_width,
        state.right_panel_width,
        state.monitor_height,
    );
    let (left, right, monitor_h, top, layout_error) = match geometry {
        Ok(geometry) => (
            i32::from(geometry.left_width),
            i32::from(geometry.right_width),
            i32::from(geometry.monitor_height),
            geometry.top,
            None,
        ),
        Err(error) => {
            static WARNED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                liucast_log::warn!(
                    "ui::studio",
                    "Blood layout unavailable; explicit Rust layout fallback: {error}"
                );
            }
            let monitors = i32::from(state.monitor_height).clamp(130, hi / 3);
            (
                i32::from(state.left_panel_width).clamp(148, wi / 4),
                i32::from(state.right_panel_width).clamp(180, wi / 4),
                monitors,
                56 + monitors,
                Some(error),
            )
        }
    };
    let mut layout = layout_for(w, h);
    layout.left_panel = (16, top, left, hi - top - 110);
    layout.right_panel = (wi - right - 16, top, right, hi - top - 110);
    layout.center_panel = (left + 24, top, wi - left - right - 56, hi - top - 110);
    layout.graph_origin = (layout.center_panel.0 + 8, top + 56);
    layout.graph_panel_w = layout.center_panel.2 - 16;
    layout.graph_panel_h = layout.center_panel.3 - 64;
    layout.graph_preset = (layout.center_panel.0 + 8, top + 6, 94, 16);
    for (index, (_, rect)) in layout.graph_cats.iter_mut().enumerate() {
        *rect = (
            layout.center_panel.0 + 106 + index as i32 * 52,
            top + 6,
            50,
            16,
        );
    }
    layout.graph_search = (
        layout.center_panel.0 + 8,
        top + 30,
        (layout.center_panel.2 - 240).max(100),
        18,
    );
    layout.graph_snap = (
        layout.graph_origin.0 + layout.graph_panel_w - 52,
        layout.graph_origin.1 + 3,
        48,
        12,
    );
    layout.palette = (24, top + 30, left - 16, 26);
    layout.layers_top = top + 32;
    layout.scenes_top = top + 32;
    let module_h =
        ((layout.right_panel.3 - 28) / snapshot.modules.len().max(1) as i32 - 1).clamp(36, 60);
    layout.module = (layout.right_panel.0 + 8, top + 24, right - 16, module_h);
    layout.module_step = module_h + 1;
    layout.bottom_panel = (16, hi - 102, wi - 32, 72);
    layout.mixed_rows_y = hi - 82;
    layout.chrome_hint_y = top;
    // The base pass keeps fixed chrome and overlays, but must never draw graph
    // content directly into the shared framebuffer outside its viewport.
    let mut chrome = snapshot.clone();
    chrome.graph.nodes.clear();
    chrome.graph.edges.clear();
    chrome.graph.subgraphs.clear();
    chrome.marquee = None;
    let setup_rect = layout.right_panel;
    let mut result = render_layout(&chrome, layout, &snapshot.graph);
    draw_viewport(&mut result, snapshot, w, h);
    let p = &mut result.pixels;
    // Replace the former selectable-layout toolbar; keep the existing functional panels.
    rectangle(p, w, h, 0, 0, wi, top - 4, BG);
    result
        .hitmap
        .regions
        .retain(|region| region.rect.y >= f64::from(top));
    label(
        p,
        w,
        (20, 14),
        "LIUCAST / ESTUDIO DE NODOS",
        ACCENT,
        wi - 430,
    );
    if layout_error.is_some() {
        label(
            p,
            w,
            (20, 28),
            "LAYOUT RUST / BLOOD NO DISPONIBLE",
            AMBER,
            wi - 430,
        );
    }
    for (x, title, hit, active) in [
        (
            wi - 434,
            "AYUDA",
            UiHit::Setup(!state.setup_open),
            state.setup_open,
        ),
        (
            wi - 330,
            "BRILLO",
            UiHit::ToggleDither,
            snapshot.chrome.dither_enabled,
        ),
        (
            wi - 226,
            "SCANLINES",
            UiHit::ToggleNoise,
            snapshot.chrome.noise_enabled,
        ),
        (wi - 110, "GUARDAR", UiHit::SaveLayout, false),
    ] {
        button(
            p,
            w,
            h,
            (x, 6, 96, 26),
            title,
            active,
            PANEL,
            TEXT,
            &mut result.hitmap.regions,
            hit,
        );
    }
    let monitor_w = (wi - 160) / 2;
    for (x, title, color, slot) in [
        (
            16,
            "PREVIEW / PREPARACION",
            ACCENT,
            snapshot.preview.slot(snapshot.active_canvas),
        ),
        (
            wi - 16 - monitor_w,
            "PROGRAMA / SALIDA",
            MAGENTA,
            state.program_preview.slot(snapshot.active_canvas),
        ),
    ] {
        rectangle(p, w, h, x, 42, monitor_w, monitor_h, PANEL);
        outline(p, w, h, x, 42, monitor_w, monitor_h, color);
        label(p, w, (x + 10, 50), title, color, x + monitor_w - 10);
        let available = Rect::new(
            f64::from(x + 8),
            66.0,
            f64::from(monitor_w - 16),
            f64::from(monitor_h - 32),
        );
        let spec = snapshot
            .canvases
            .iter()
            .find(|spec| spec.id == snapshot.active_canvas)
            .cloned()
            .unwrap_or_else(|| CanvasSpec::landscape_1080p(snapshot.active_canvas));
        let video = fit_canvas(spec.width, spec.height, available);
        draw_preview_monitor(p, w, h, video, slot, snapshot.mock_enabled);
        if x == 16 {
            result.hitmap.canvas_screen = video;
            result.hitmap.canvas_width = f64::from(spec.width);
            result.hitmap.canvas_height = f64::from(spec.height);
            paint_canvas_widgets(
                p,
                w,
                h,
                snapshot,
                &spec,
                video,
                true,
                &mut result.hitmap.regions,
            );
            for (index, id) in [CANVAS_LANDSCAPE, CANVAS_PORTRAIT].into_iter().enumerate() {
                small_button(
                    p,
                    w,
                    h,
                    (x + monitor_w - 110 + index as i32 * 50, 46, 46, 16),
                    if id == CANVAS_LANDSCAPE {
                        "16:9"
                    } else {
                        "9:16"
                    },
                    snapshot.active_canvas == id,
                    PANEL,
                    TEXT,
                    &mut result.hitmap.regions,
                    UiHit::Canvas(id),
                );
            }
        }
    }
    let cx = (wi - 112) / 2;
    let cut_enabled = snapshot.graph_valid && !snapshot.recording && !snapshot.streaming;
    if cut_enabled {
        button(
            p,
            w,
            h,
            (cx, 78, 112, 30),
            "CORTAR",
            false,
            PANEL,
            ACCENT,
            &mut result.hitmap.regions,
            UiHit::StudioCut,
        );
    } else {
        rectangle(p, w, h, cx, 78, 112, 30, PANEL);
        label(p, w, (cx + 8, 90), "CORTAR [--]", AMBER, cx + 110);
    }
    rectangle(p, w, h, cx, 118, 112, 30, PANEL);
    label(p, w, (cx + 8, 130), "FUNDIDO [--]", SHADOW, cx + 110);
    label(p, w, (cx, 156), "SIN MOTOR BLEND", AMBER, cx + 114);
    if !cut_enabled {
        label(p, w, (cx, 168), "DETENER SALIDA", AMBER, cx + 114);
    }
    let mut add = |rect, title, hit, enabled| {
        if enabled {
            small_button(
                p,
                w,
                h,
                rect,
                title,
                false,
                PANEL,
                TEXT,
                &mut result.hitmap.regions,
                hit,
            );
        } else {
            rectangle(p, w, h, rect.0, rect.1, rect.2, rect.3, PANEL);
            label(
                p,
                w,
                (rect.0 + 3, rect.1 + 4),
                title,
                SHADOW,
                rect.0 + rect.2,
            );
        }
    };
    let gx = result.hitmap.graph_panel.x as i32;
    let gy = result.hitmap.graph_panel.y as i32;
    let gw = result.hitmap.graph_panel.width as i32;
    add(
        (gx + gw - 218, gy - 26, 48, 18),
        "UNDO",
        UiHit::UndoGraph,
        state.can_undo,
    );
    add(
        (gx + gw - 168, gy - 26, 48, 18),
        "REDO",
        UiHit::RedoGraph,
        state.can_redo,
    );
    add(
        (gx + gw - 116, gy - 26, 36, 18),
        "-",
        UiHit::Viewport {
            zoom: state.graph_zoom_percent.saturating_sub(10).max(50),
            x: state.graph_pan_x,
            y: state.graph_pan_y,
        },
        true,
    );
    add(
        (gx + gw - 78, gy - 26, 36, 18),
        "+",
        UiHit::Viewport {
            zoom: (state.graph_zoom_percent + 10).min(200),
            x: state.graph_pan_x,
            y: state.graph_pan_y,
        },
        true,
    );
    add(
        (gx + gw - 40, gy - 26, 36, 18),
        "FIT",
        UiHit::Viewport {
            zoom: 100,
            x: 0,
            y: 0,
        },
        true,
    );
    for (index, title, dx, dy) in [
        (0, "<", -80, 0),
        (1, ">", 80, 0),
        (2, "^", 0, -80),
        (3, "V", 0, 80),
    ] {
        add(
            (gx + index * 24, gy - 26, 22, 18),
            title,
            UiHit::Viewport {
                zoom: state.graph_zoom_percent,
                x: state.graph_pan_x.saturating_add(dx),
                y: state.graph_pan_y.saturating_add(dy),
            },
            true,
        );
    }
    let record_x = wi - 250;
    button(
        p,
        w,
        h,
        (record_x, hi - 87, 112, 34),
        if snapshot.recording {
            "DETENER REC"
        } else {
            "GRABAR"
        },
        snapshot.recording,
        PANEL,
        MAGENTA,
        &mut result.hitmap.regions,
        UiHit::Record,
    );
    // Connecting ingest alone is not a working audiovisual stream.
    let emit_enabled = snapshot.streaming;
    if emit_enabled {
        button(
            p,
            w,
            h,
            (record_x + 120, hi - 87, 112, 34),
            if snapshot.streaming {
                "DETENER LIVE"
            } else {
                "EMITIR"
            },
            snapshot.streaming,
            PANEL,
            ACCENT,
            &mut result.hitmap.regions,
            UiHit::Emit,
        );
    } else {
        rectangle(p, w, h, record_x + 120, hi - 87, 112, 34, PANEL);
        label(
            p,
            w,
            (record_x + 128, hi - 74),
            "EMITIR [--]",
            SHADOW,
            wi - 12,
        );
        label(
            p,
            w,
            (record_x + 120, hi - 46),
            if snapshot.enabled_modules.is_empty() {
                "CONFIGURA SALIDA"
            } else {
                "PUENTE A/V PENDIENTE"
            },
            AMBER,
            wi - 12,
        );
    }
    rectangle(p, w, h, 0, hi - 26, wi, 26, BG);
    let status = format!(
        "{} | {} | DISCO: N/D",
        if snapshot.recording && snapshot.streaming {
            "GRABANDO / EN VIVO"
        } else if snapshot.recording && snapshot.recording_metrics.is_active() {
            "GRABANDO"
        } else if snapshot.recording {
            "INICIANDO REC"
        } else if snapshot.streaming {
            "EN VIVO"
        } else {
            "EN ESPERA"
        },
        telemetry_line(snapshot)
    );
    label(p, w, (20, hi - 17), &status, TEXT, wi - 16);
    for (rect, axis) in [
        ((left + 17, top, 6, hi - top - 110), 0),
        ((wi - right - 23, top, 6, hi - top - 110), 1),
        ((16, top - 6, wi - 32, 6), 2),
    ] {
        rectangle(p, w, h, rect.0, rect.1, rect.2, rect.3, ACCENT);
        result.hitmap.regions.push(HotRegion {
            rect: Rect::new(rect.0 as f64, rect.1 as f64, rect.2 as f64, rect.3 as f64),
            hit: UiHit::PanelResize {
                left: left as u16,
                right: right as u16,
                monitors: monitor_h as u16,
                axis,
            },
        });
    }
    if state.setup_open {
        let rect = setup_rect;
        result.hitmap.regions.retain(|region| {
            !(region.rect.x >= f64::from(rect.0)
                && region.rect.x < f64::from(rect.0 + rect.2)
                && region.rect.y >= f64::from(rect.1)
                && region.rect.y < f64::from(rect.1 + rect.3))
        });
        draw_setup(p, w, h, rect, snapshot, &mut result.hitmap.regions);
    }
    if let Some(config) = snapshot.config.as_ref() {
        let layout = layout_for(w, h);
        draw_config_modal(
            p,
            w,
            h,
            &layout,
            snapshot,
            config,
            &mut result.hitmap.regions,
        );
    }
    result
}

fn draw_setup(
    p: &mut [u32],
    w: usize,
    h: usize,
    rect: (i32, i32, i32, i32),
    snapshot: &UiSnapshot,
    regions: &mut Vec<HotRegion>,
) {
    let (x, y, width, height) = rect;
    rectangle(p, w, h, x, y, width, height, PANEL);
    outline(p, w, h, x, y, width, height, ACCENT);
    label(
        p,
        w,
        (x + 8, y + 8),
        "ASISTENTE INICIAL",
        ACCENT,
        x + width - 8,
    );
    let source = snapshot.graph.nodes.iter().find(|node| {
        matches!(
            node.kind,
            NodeKind::Capture(
                CaptureNodeKind::WaylandPortal
                    | CaptureNodeKind::PipeWire
                    | CaptureNodeKind::DrmKms
            )
        )
    });
    let real_preview = snapshot.preview.slot(snapshot.active_canvas).is_real();
    let cut = real_preview && snapshot.graph_valid && !snapshot.recording && !snapshot.streaming;
    let steps = [
        (
            "1 CONFIGURAR FUENTE",
            Some(source.map_or(
                UiHit::GraphPaletteCategory(PaletteCategory::Entrada),
                |node| UiHit::SourceNode(node.id),
            )),
        ),
        (
            if real_preview {
                "2 PREVIEW: VIDEO REAL"
            } else {
                "2 PREVIEW: SIN SENAL"
            },
            None,
        ),
        (
            if cut {
                "3 CORTAR A PROGRAMA"
            } else {
                "3 CORTAR: ESPERA VIDEO"
            },
            cut.then_some(UiHit::StudioCut),
        ),
        (
            "4 CONFIGURAR SALIDA",
            snapshot
                .modules
                .first()
                .map(|module| UiHit::ModuleConfig(module.kind)),
        ),
        ("5 GUARDAR DISENO", Some(UiHit::SaveLayout)),
    ];
    for (index, (text, hit)) in steps.into_iter().enumerate() {
        let row = (x + 8, y + 28 + index as i32 * 24, width - 16, 18);
        if let Some(hit) = hit {
            small_button(p, w, h, row, text, false, PANEL, TEXT, regions, hit);
        } else {
            label(p, w, (row.0 + 3, row.1 + 5), text, AMBER, x + width - 8);
        }
    }
    label(
        p,
        w,
        (x + 8, y + 153),
        "RTMPS: A/V PENDIENTE",
        AMBER,
        x + width - 8,
    );
    small_button(
        p,
        w,
        h,
        (x + 8, y + height - 24, width - 16, 18),
        "VOLVER AL ESTUDIO",
        false,
        PANEL,
        TEXT,
        regions,
        UiHit::Setup(false),
    );
}

fn clipped(rect: Rect, panel: Rect) -> Option<Rect> {
    let x = rect.x.max(panel.x);
    let y = rect.y.max(panel.y);
    let right = (rect.x + rect.width).min(panel.x + panel.width);
    let bottom = (rect.y + rect.height).min(panel.y + panel.height);
    (right > x && bottom > y).then(|| Rect::new(x, y, right - x, bottom - y))
}

fn draw_viewport(result: &mut RenderedUi, snapshot: &UiSnapshot, w: usize, h: usize) {
    let panel = result.hitmap.graph_panel;
    if panel.width <= 0.0 || panel.height <= 0.0 {
        return;
    }
    let zoom = snapshot.workspace.graph_zoom_percent.clamp(25, 200);
    let scale = f64::from(zoom) / 100.0;
    let pan_x = snapshot.workspace.graph_pan_x;
    let pan_y = snapshot.workspace.graph_pan_y;
    result.hitmap.graph_zoom_percent = zoom;
    result.hitmap.graph_pan_x = pan_x;
    result.hitmap.graph_pan_y = pan_y;
    result.hitmap.graph_nodes = snapshot
        .graph
        .nodes
        .iter()
        .filter(|node| node_visible(node, &snapshot.graph))
        .map(|node| (node.id, node.x, node.y))
        .collect();
    // Fixed controls and palette rows are restored after the world layer.
    let overlays: Vec<_> = result
        .hitmap
        .regions
        .iter()
        .filter_map(|region| {
            if matches!(region.hit, UiHit::GraphSnap | UiHit::GraphPaletteAdd(_)) {
                clipped(region.rect, panel)
            } else {
                None
            }
        })
        .map(|rect| {
            let saved: Vec<_> = (rect.y as usize..(rect.y + rect.height).ceil() as usize)
                .flat_map(|y| {
                    (rect.x as usize..(rect.x + rect.width).ceil() as usize).map(move |x| y * w + x)
                })
                .map(|index| result.pixels[index])
                .collect();
            (rect, saved)
        })
        .collect();
    let sw = (panel.width / scale).ceil() as usize;
    let sh = (panel.height / scale).ceil() as usize;
    let mut layer = vec![CANVAS_BG; sw * sh];
    let mut local = snapshot.clone();
    local.palette_open = false;
    local.graph_status.clear();
    for node in &mut local.graph.nodes {
        node.x = node.x.saturating_sub(pan_x);
        node.y = node.y.saturating_sub(pan_y);
    }
    local.marquee = snapshot
        .marquee
        .map(|(x0, y0, x1, y1)| (x0 - pan_x, y0 - pan_y, x1 - pan_x, y1 - pan_y));
    let mut layout = layout_for(w, h);
    layout.center_panel = (0, 0, sw as i32, sh as i32);
    layout.graph_origin = (0, 0);
    layout.graph_panel_w = sw as i32;
    layout.graph_panel_h = sh as i32;
    layout.graph_preset = (-1000, -1000, 1, 1);
    layout.graph_search = (-1000, -1000, 1, 1);
    layout.graph_snap = (-1000, -1000, 1, 1);
    for (_, rect) in &mut layout.graph_cats {
        *rect = (-1000, -1000, 1, 1);
    }
    let mut regions = Vec::new();
    draw_graph_panel(
        &mut layer,
        sw,
        sh,
        &layout,
        &local,
        &mut regions,
        &mut Vec::new(),
    );
    for y in 0..panel.height as usize {
        for x in 0..panel.width as usize {
            let sx = ((x as f64 / scale).floor() as usize).min(sw - 1);
            let sy = ((y as f64 / scale).floor() as usize).min(sh - 1);
            result.pixels[(panel.y as usize + y) * w + panel.x as usize + x] = layer[sy * sw + sx];
        }
    }
    for region in regions {
        if !matches!(
            region.hit,
            UiHit::GraphNode(_)
                | UiHit::GraphPortIn { .. }
                | UiHit::GraphPortOut { .. }
                | UiHit::NodeBypass(_)
                | UiHit::NodeMute(_)
                | UiHit::NodeSolo(_)
                | UiHit::GraphSubgraph(_)
        ) {
            continue;
        }
        let screen = Rect::new(
            panel.x + region.rect.x * scale,
            panel.y + region.rect.y * scale,
            region.rect.width * scale,
            region.rect.height * scale,
        );
        if let Some(rect) = clipped(screen, panel) {
            result.hitmap.regions.push(HotRegion {
                rect,
                hit: region.hit,
            });
        }
    }
    // Put fixed overlays above transformed nodes, both visually and for hits.
    let fixed: Vec<_> = result
        .hitmap
        .regions
        .iter()
        .copied()
        .filter(|region| matches!(region.hit, UiHit::GraphSnap | UiHit::GraphPaletteAdd(_)))
        .collect();
    result.hitmap.regions.extend(fixed);
    for (rect, saved) in overlays {
        let mut saved = saved.into_iter();
        for y in rect.y as usize..(rect.y + rect.height).ceil() as usize {
            for x in rect.x as usize..(rect.x + rect.width).ceil() as usize {
                result.pixels[y * w + x] =
                    saved.next().expect("saved overlay size matches rectangle");
            }
        }
    }
    draw_minimap(result, snapshot, w, h);
}

fn draw_minimap(result: &mut RenderedUi, snapshot: &UiSnapshot, w: usize, h: usize) {
    let panel = result.hitmap.graph_panel;
    let mw = 96.min(panel.width as i32 - 8);
    let mh = 54.min(panel.height as i32 - 8);
    if mw < 24 || mh < 24 {
        return;
    }
    let mx = (panel.x + panel.width) as i32 - mw - 4;
    let my = (panel.y + panel.height) as i32 - mh - 4;
    let scale = f64::from(result.hitmap.graph_zoom_percent) / 100.0;
    let visible_w = panel.width / scale;
    let visible_h = panel.height / scale;
    let world_w = snapshot
        .graph
        .nodes
        .iter()
        .map(|node| node.x + NODE_WIDTH)
        .max()
        .unwrap_or(1)
        .max(visible_w.ceil() as i32);
    let world_h = snapshot
        .graph
        .nodes
        .iter()
        .map(|node| node.y + NODE_HEIGHT)
        .max()
        .unwrap_or(1)
        .max(visible_h.ceil() as i32);
    let map_scale = (f64::from(mw) / f64::from(world_w)).min(f64::from(mh) / f64::from(world_h));
    rectangle(&mut result.pixels, w, h, mx, my, mw, mh, PANEL);
    for node in &snapshot.graph.nodes {
        if !node_visible(node, &snapshot.graph) {
            continue;
        }
        let rect = Rect::new(
            f64::from(mx) + f64::from(node.x) * map_scale,
            f64::from(my) + f64::from(node.y) * map_scale,
            f64::from(NODE_WIDTH) * map_scale,
            f64::from(NODE_HEIGHT) * map_scale,
        );
        if let Some(rect) = clipped(rect, Rect::new(mx as f64, my as f64, mw as f64, mh as f64)) {
            rectangle(
                &mut result.pixels,
                w,
                h,
                rect.x as i32,
                rect.y as i32,
                (rect.width as i32).max(1),
                (rect.height as i32).max(1),
                ACCENT,
            );
        }
    }
    let view = Rect::new(
        mx as f64 + result.hitmap.graph_pan_x as f64 * map_scale,
        my as f64 + result.hitmap.graph_pan_y as f64 * map_scale,
        visible_w * map_scale,
        visible_h * map_scale,
    );
    if let Some(rect) = clipped(view, Rect::new(mx as f64, my as f64, mw as f64, mh as f64)) {
        outline(
            &mut result.pixels,
            w,
            h,
            rect.x as i32,
            rect.y as i32,
            rect.width as i32,
            rect.height as i32,
            AMBER,
        );
    }
    outline(&mut result.pixels, w, h, mx, my, mw, mh, TEXT);
    // Small cells encode absolute pan targets without new interaction variants.
    for y in (0..mh).step_by(3) {
        for x in (0..mw).step_by(3) {
            result.hitmap.regions.push(HotRegion {
                rect: Rect::new(
                    (mx + x) as f64,
                    (my + y) as f64,
                    (mw - x).min(3) as f64,
                    (mh - y).min(3) as f64,
                ),
                hit: UiHit::Viewport {
                    zoom: result.hitmap.graph_zoom_percent,
                    x: (((x + 1) as f64 / map_scale - visible_w / 2.0).round() as i32).max(0),
                    y: (((y + 1) as f64 / map_scale - visible_h / 2.0).round() as i32).max(0),
                },
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::interaction::Interaction;
    use super::*;
    use liucast_ui_core::{UiCore, UiCoreEvent};
    use std::collections::VecDeque;

    fn snapshot() -> UiSnapshot {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        let mut snapshot = UiSnapshot::from_core(&core);
        snapshot.graph.nodes.truncate(1);
        snapshot.graph.edges.clear();
        snapshot.graph.subgraphs.clear();
        snapshot.graph.nodes[0].x = 100;
        snapshot.graph.nodes[0].y = 30;
        snapshot
    }

    #[test]
    fn viewport_zoom_pan_maps_hits_and_graph_coordinates() {
        let mut snapshot = snapshot();
        snapshot.workspace.graph_zoom_percent = 150;
        snapshot.workspace.graph_pan_x = 60;
        snapshot.workspace.graph_pan_y = 20;
        let rendered = render(&snapshot, 1280, 900);
        let panel = rendered.hitmap.graph_panel;
        let node = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::GraphNode(snapshot.graph.nodes[0].id))
            .unwrap();
        assert_eq!(node.rect.x, panel.x + 60.0);
        assert_eq!(node.rect.y, panel.y + 15.0);
        assert_eq!(node.rect.width, f64::from(NODE_WIDTH) * 1.5);
        let x = (node.rect.x + 15.0) as i32;
        let y = (node.rect.y + 15.0) as i32;
        assert_eq!(rendered.hitmap.to_graph(x, y), (110, 40));
        assert_eq!(rendered.hitmap.hit(x, y), Some(node.hit));
    }

    #[test]
    fn viewport_clips_pixels_and_regions_without_losing_partial_node_origin() {
        let mut snapshot = snapshot();
        snapshot.workspace.graph_pan_x = 140;
        snapshot.workspace.graph_pan_y = 40;
        let rendered = render(&snapshot, 1280, 900);
        let panel = rendered.hitmap.graph_panel;
        let node = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::GraphNode(snapshot.graph.nodes[0].id))
            .unwrap();
        assert_eq!(node.rect.x, panel.x);
        assert_eq!(node.rect.y, panel.y);
        assert_eq!(rendered.hitmap.graph_nodes[0].1, 100);
        let mut outside = snapshot.clone();
        outside.graph.nodes[0].x = 10_000;
        outside.graph.nodes[0].y = 10_000;
        let baseline = render(&outside, 1280, 900);
        for y in 0..900 {
            for x in 0..1280 {
                if x < panel.x as usize
                    || x >= (panel.x + panel.width) as usize
                    || y < panel.y as usize
                    || y >= (panel.y + panel.height) as usize
                {
                    // The minimap is part of the graph panel; the unchanged
                    // source list is outside it and must not be overwritten.
                    assert_eq!(rendered.pixels[y * 1280 + x], baseline.pixels[y * 1280 + x]);
                }
            }
        }
    }

    #[test]
    fn sidebar_sections_are_visible_sized_and_clickable_after_resize() {
        let mut core = UiCore::default();
        let widget = core.add_widget(WidgetKind::Chat).unwrap();
        core.apply(UiCoreEvent::SetViewMode(ViewMode::Nodos))
            .unwrap();
        for (w, h, left) in [
            (1280, 720, 180),
            (1280, 720, 148),
            (1600, 900, 300),
            (1920, 1080, 400),
        ] {
            core.apply(UiCoreEvent::SetStudioPanels {
                left,
                right: 220,
                monitors: 160,
            })
            .unwrap();
            let snapshot = UiSnapshot::from_core(&core);
            let rendered = render(&snapshot, w, h);
            let get = |hit| {
                rendered
                    .hitmap
                    .regions
                    .iter()
                    .find(|region| region.hit == hit)
                    .expect("sidebar action")
            };
            let scene = get(UiHit::Scene(1));
            let source = get(UiHit::SourceNode(1));
            let layer = get(UiHit::Widget { id: widget });
            let add = get(UiHit::AddWidget(WidgetKind::Chat));
            let actual_left =
                i32::from(snapshot.workspace.left_panel_width).clamp(148, w as i32 / 4);
            assert_eq!(scene.rect.width, f64::from(actual_left - 8));
            assert_eq!(source.rect.width, f64::from(actual_left - 8));
            assert_eq!(layer.rect.width, f64::from(actual_left - 8));
            assert_eq!(add.rect.width, f64::from((actual_left - 20) / 2));
            assert_eq!(
                (
                    scene.rect.height,
                    source.rect.height,
                    layer.rect.height,
                    add.rect.height
                ),
                (22.0, 12.0, 13.0, 12.0)
            );
            assert!(scene.rect.y + scene.rect.height <= source.rect.y);
            assert!(source.rect.y + source.rect.height <= layer.rect.y);
            assert!(layer.rect.y + layer.rect.height <= add.rect.y);
            assert!(add.rect.y + add.rect.height < h as f64 - 110.0);
            for region in [scene, source, layer, add] {
                assert!(region.rect.width >= 40.0 && region.rect.height >= 12.0);
                assert!(region.rect.x >= 16.0);
                assert!(region.rect.x + region.rect.width <= 16.0 + f64::from(actual_left));
                let (x, y) = (
                    (region.rect.x + 6.0) as i32,
                    (region.rect.y + region.rect.height / 2.0) as i32,
                );
                assert_eq!(rendered.hitmap.hit(x, y), Some(region.hit));
            }
            let mut interaction = Interaction::new();
            let mut events = VecDeque::new();
            interaction.pointer_down(
                &rendered.hitmap,
                (source.rect.x + 6.0) as i32,
                (source.rect.y + 6.0) as i32,
                &mut events,
            );
            assert_eq!(events.pop_front(), Some(UiEvent::SelectNode(1)));
            assert!(
                events.is_empty(),
                "source list selection must not drag a graph node"
            );

            let top = 56 + i32::from(snapshot.workspace.monitor_height);
            let sidebar_h = h as i32 - top - 110;
            let scene_h = (sidebar_h / 5).max(44).clamp(44, 96);
            for (text, y) in [("ESCENAS", top + 4), ("FUENTES", top + scene_h + 4)] {
                let mut expected = vec![0; w * h];
                draw_text(
                    &mut expected,
                    w,
                    h,
                    24,
                    y,
                    1,
                    LIGHT,
                    text,
                    16 + i32::from(left) - 24,
                );
                let mut glyph_pixels = 0;
                for (index, color) in expected.into_iter().enumerate() {
                    if color == LIGHT {
                        assert_eq!(rendered.pixels[index], LIGHT, "missing {text} glyph");
                        glyph_pixels += 1;
                    }
                }
                assert!(glyph_pixels > 50);
            }
        }
    }
    #[test]
    fn sidebar_paging_keeps_long_lists_reachable_and_clamps_stale_offsets() {
        let mut core = UiCore::default();
        for _ in 0..7 {
            core.apply(UiCoreEvent::CreateScene).unwrap();
        }
        let first = core.add_widget(WidgetKind::Chat).unwrap();
        for _ in 0..9 {
            core.add_widget(WidgetKind::Text).unwrap();
        }
        for target in 1..8 {
            let rendered = render(&UiSnapshot::from_core(&core), 1280, 720);
            let hit = UiHit::SidebarPage {
                scenes: target,
                sources: 0,
            };
            let region = rendered
                .hitmap
                .regions
                .iter()
                .find(|region| region.hit == hit)
                .expect("next scene page");
            let mut interaction = Interaction::new();
            let mut events = VecDeque::new();
            interaction.pointer_down(
                &rendered.hitmap,
                (region.rect.x + 8.0) as i32,
                (region.rect.y + 6.0) as i32,
                &mut events,
            );
            assert_eq!(
                events.pop_front(),
                Some(UiEvent::SetStudioSidebar {
                    scenes: target,
                    sources: 0
                })
            );
            core.apply(UiCoreEvent::SetStudioSidebar {
                scenes: target,
                sources: 0,
            })
            .unwrap();
            let rendered = render(&UiSnapshot::from_core(&core), 1280, 720);
            assert!(rendered
                .hitmap
                .regions
                .iter()
                .any(|region| region.hit == UiHit::Scene(u64::from(target) + 1)));
            assert!(rendered
                .hitmap
                .regions
                .iter()
                .any(|region| region.hit == UiHit::SourceNode(1)));
        }
        core.apply(UiCoreEvent::SetStudioSidebar {
            scenes: u16::MAX,
            sources: u16::MAX,
        })
        .unwrap();
        let rendered = render(&UiSnapshot::from_core(&core), 1280, 720);
        assert!(rendered
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::Scene(8)));
        let row = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::Widget { id: first })
            .expect("last source remains reachable");
        assert!(row.rect.y + row.rect.height < 610.0);
        assert_eq!(
            rendered
                .hitmap
                .hit((row.rect.x + 6.0) as i32, (row.rect.y + 6.0) as i32),
            Some(row.hit)
        );
    }

    #[test]
    fn viewport_minimap_clicks_emit_pan_and_drag_uses_inverse_zoom() {
        let mut snapshot = snapshot();
        snapshot.workspace.graph_zoom_percent = 200;
        snapshot.workspace.graph_pan_x = 60;
        let rendered = render(&snapshot, 1280, 900);
        let panel = rendered.hitmap.graph_panel;
        let target = rendered
            .hitmap
            .hit(
                (panel.x + panel.width - 6.0) as i32,
                (panel.y + panel.height - 6.0) as i32,
            )
            .unwrap();
        assert!(matches!(target, UiHit::Viewport { zoom: 200, x, .. } if x > 0));
        let node = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::GraphNode(snapshot.graph.nodes[0].id))
            .unwrap();
        let (x, y) = ((node.rect.x + 20.0) as i32, (node.rect.y + 20.0) as i32);
        let mut interaction = Interaction::new();
        let mut events = VecDeque::new();
        interaction.pointer_down(&rendered.hitmap, x, y, &mut events);
        interaction.pointer_move(&rendered.hitmap, x + 40, y + 20, &mut events);
        assert!(events
            .iter()
            .any(|event| matches!(event, UiEvent::MoveNode { x: 120, y: 40, .. })));
        interaction.pointer_up(&mut events);
        interaction.pointer_down(
            &rendered.hitmap,
            (panel.x + panel.width - 6.0) as i32,
            (panel.y + panel.height - 6.0) as i32,
            &mut events,
        );
        assert!(events.iter().any(|event| matches!(event,
            UiEvent::SetGraphViewport { zoom_percent: 200, pan_x, .. } if *pan_x > 0)));
    }
}
