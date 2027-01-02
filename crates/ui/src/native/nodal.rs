//! Native node workspace. This renderer consumes snapshots, never media workers.

use std::cell::Cell;
use std::collections::BTreeMap;

use liucast_ui_core::{ConfigState, ConfigTarget, StudioControl, StudioMonitor};

use super::*;

/// Native-only monitor stage. Dual keeps PREVIEW and PROGRAM side by side.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum MonitorStage {
    #[default]
    Dual,
    SinglePreview,
    SingleProgram,
    GraphHidden,
}

impl MonitorStage {
    pub(super) fn cycle(self) -> Self {
        match self {
            Self::Dual => Self::SinglePreview,
            Self::SinglePreview => Self::SingleProgram,
            Self::SingleProgram => Self::GraphHidden,
            Self::GraphHidden => Self::Dual,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Dual => "DUAL F7",
            Self::SinglePreview => "PREVIEW F7",
            Self::SingleProgram => "PROGRAM F7",
            Self::GraphHidden => "VISORES F7",
        }
    }
}

thread_local! {
    static MONITOR_STAGE: Cell<MonitorStage> = const { Cell::new(MonitorStage::Dual) };
    static MONITOR_OVERRIDE: Cell<Option<i32>> = const { Cell::new(None) };
}

pub(super) fn publish_monitor_layout(stage: MonitorStage, monitors: Option<i32>) {
    MONITOR_STAGE.with(|cell| cell.set(stage));
    MONITOR_OVERRIDE.with(|cell| cell.set(monitors));
}

fn monitor_stage() -> MonitorStage {
    MONITOR_STAGE.with(Cell::get)
}

fn monitor_override() -> Option<i32> {
    MONITOR_OVERRIDE.with(Cell::get)
}

fn useful_height(height: i32) -> i32 {
    (height - 42 - 24).max(1)
}

fn default_monitor_height(height: i32) -> i32 {
    let useful = useful_height(height);
    let graph_min = 34 + 140;
    let target = (useful * 48) / 100;
    target
        .min(useful - 3 - graph_min)
        .clamp(100, (height / 2).max(100))
}

fn apply_native_layout(
    mut geometry: liucast_blood::StudioLiteGeometry,
) -> liucast_blood::StudioLiteGeometry {
    let height = geometry.logical[1] as i32;
    let stage = monitor_stage();
    let monitors = if stage == MonitorStage::GraphHidden {
        (useful_height(height) - 30).clamp(100, height / 2)
    } else {
        monitor_override()
            .unwrap_or_else(|| default_monitor_height(height))
            .clamp(100, height / 2)
    };
    let graph_floor = if stage == MonitorStage::GraphHidden {
        0
    } else {
        140
    };
    let monitors = monitors.min(height - 103 - graph_floor).max(100);
    geometry.panels[2] = monitors;
    let [x, _, canvas_w, _] = geometry.canvas;
    let canvas_h = if stage == MonitorStage::GraphHidden {
        0
    } else {
        (height - 103 - monitors).max(0)
    };
    geometry.canvas = [x, monitors + 79, canvas_w, canvas_h];
    geometry
}

const BG: u32 = 0x001a_1c1f;
const PANEL: u32 = 0x0022_2528;
const CARD: u32 = 0x002a_2d31;
const GRID: u32 = 0x0032_353a;
const TEXT: u32 = 0x00e2_e4e5;
const MUTED: u32 = 0x00a3_acb1;
const ACCENT: u32 = 0x00d5_b48b;

const BASE: [NodeKind; 6] = [
    NodeKind::Capture(CaptureNodeKind::WaylandPortal),
    NodeKind::Capture(CaptureNodeKind::AlsaAudio),
    NodeKind::Filter(FilterKind::Lut),
    NodeKind::Filter(FilterKind::ChromaKey),
    NodeKind::Filter(FilterKind::AudioMix),
    NodeKind::Output(OutputNodeKind::Mkv),
];

#[derive(Clone, Copy)]
struct Area(i32, i32, i32, i32);

impl Area {
    fn right(self) -> i32 {
        self.0 + self.2
    }
    fn bottom(self) -> i32 {
        self.1 + self.3
    }

    fn intersect(self, other: Self) -> Option<Self> {
        let x = self.0.max(other.0);
        let y = self.1.max(other.1);
        let w = self.right().min(other.right()) - x;
        let h = self.bottom().min(other.bottom()) - y;
        (w > 0 && h > 0).then_some(Self(x, y, w, h))
    }

    fn rect(self) -> Rect {
        Rect::new(self.0.into(), self.1.into(), self.2.into(), self.3.into())
    }
}

struct Paint {
    out: RenderedUi,
    size: (usize, usize),
    clip: Area,
}

impl Paint {
    fn fill(&mut self, area: Area, color: u32) {
        if let Some(Area(x, y, w, h)) = area.intersect(self.clip) {
            rectangle(
                &mut self.out.pixels,
                self.size.0,
                self.size.1,
                x,
                y,
                w,
                h,
                color,
            );
        }
    }

    fn text(&mut self, area: Area, color: u32, text: &str, scale: i32) {
        let Area(x, y, _, _) = area;
        if x >= self.clip.0 && y >= self.clip.1 && y + 7 * scale <= self.clip.bottom() {
            draw_text(
                &mut self.out.pixels,
                self.size.0,
                self.size.1,
                x,
                y,
                scale,
                color,
                text,
                area.right().min(self.clip.right()),
            );
        }
    }

    fn hit(&mut self, area: Area, hit: UiHit) {
        if let Some(area) = area.intersect(self.clip) {
            self.out.hitmap.regions.push(HotRegion {
                rect: area.rect(),
                hit,
            });
        }
    }

    fn button(&mut self, area: Area, text: &str, hit: Option<UiHit>) {
        self.fill(area, CARD);
        self.fill(Area(area.0, area.bottom() - 1, area.2, 1), GRID);
        self.text(
            Area(area.0 + 5, area.1 + (area.3 - 7) / 2, area.2 - 8, 7),
            if hit.is_some() { TEXT } else { MUTED },
            text,
            1,
        );
        if let Some(hit) = hit {
            self.hit(area, hit);
        }
    }

    fn bitmap(&mut self, area: Area, width: u32, height: u32, pixels: &[u32]) {
        let Some(Area(x, y, w, h)) = area.intersect(self.clip) else {
            return;
        };
        if width == 0 || height == 0 || width as usize * height as usize != pixels.len() {
            return;
        }
        let sw = width as usize;
        let sh = height as usize;
        // Bilinear interpolation: smooth upscale (eliminates blocky artefacts).
        for row in y..y + h {
            let fy = if area.3 == height as i32 {
                (row - area.1) as f64
            } else {
                (row - area.1) as f64 * sh as f64 / area.3 as f64
            };
            let y0 = fy as usize; // truncation = floor for non-negative
            let y1 = (y0 + 1).min(sh - 1);
            let wy = ((fy - y0 as f64) * 256.0).clamp(0.0, 255.0) as u32;
            let iwy = 256 - wy;
            let dst = row as usize * self.size.0;
            for col in x..x + w {
                let fx = if area.2 == width as i32 {
                    (col - area.0) as f64
                } else {
                    (col - area.0) as f64 * sw as f64 / area.2 as f64
                };
                let x0 = fx as usize;
                let x1 = (x0 + 1).min(sw - 1);
                let wx = ((fx - x0 as f64) * 256.0).clamp(0.0, 255.0) as u32;
                let iwx = 256 - wx;
                // Blend four taps: (x0,y0), (x1,y0), (x0,y1), (x1,y1)
                let p00 = pixels[y0 * sw + x0.min(sw - 1)];
                let p10 = pixels[y0 * sw + x1];
                let p01 = pixels[y1 * sw + x0.min(sw - 1)];
                let p11 = pixels[y1 * sw + x1];
                let blend = |shift: u32| -> u32 {
                    let a = (p00 >> shift) & 0xFF;
                    let b = (p10 >> shift) & 0xFF;
                    let c = (p01 >> shift) & 0xFF;
                    let d = (p11 >> shift) & 0xFF;
                    (a * iwx * iwy + b * wx * iwy + c * iwx * wy + d * wx * wy + 32_768) >> 16
                };
                self.out.pixels[dst + col as usize] =
                    (blend(16) << 16) | (blend(8) << 8) | blend(0);
            }
        }
    }
}

pub(super) fn render(
    snapshot: &UiSnapshot,
    width: usize,
    height: usize,
) -> Result<RenderedUi, UiError> {
    let workspace = &snapshot.workspace;
    let geometry = liucast_blood::studio_lite_geometry(
        width.min(MAX_WIDTH) as u32,
        height.min(MAX_HEIGHT) as u32,
        workspace.scale_percent,
        [
            workspace.left_panel_width,
            workspace.right_panel_width,
            workspace.monitor_height,
        ],
    )
    .map_err(|error| UiError::Native(format!("geometria Studio Lite: {error}")))?;
    // Present 1:1 at the physical window. Blood still owns the geometry
    // contract; the workstation never upscales or filters the framebuffer.
    let mut physical = geometry;
    physical.logical = physical.physical;
    physical.scale = 100;
    let physical = apply_native_layout(physical);
    let mut rendered = render_logical(snapshot, physical)?;
    rendered.hitmap.presentation_percent = 100;
    Ok(rendered)
}

fn render_logical(
    snapshot: &UiSnapshot,
    geometry: liucast_blood::StudioLiteGeometry,
) -> Result<RenderedUi, UiError> {
    let [width, height] = geometry.logical;
    let [left, right, monitors] = geometry.panels;
    let [x, y, cw, ch] = geometry.canvas;
    let scale = geometry.scale;
    let (w, h) = (width as i32, height as i32);
    let workspace = &snapshot.workspace;
    let canvas = Area(x, y, cw, ch);
    let mut p = Paint {
        size: (width, height),
        clip: Area(0, 0, w, h),
        out: RenderedUi {
            pixels: vec![BG; width * height],
            hitmap: HitMap {
                window: (w, h),
                graph_panel: canvas.rect(),
                graph_zoom_percent: workspace.graph_zoom_percent,
                graph_pan_x: workspace.graph_pan_x,
                graph_pan_y: workspace.graph_pan_y,
                selected_nodes: snapshot.selected_nodes.clone(),
                inspector_node: snapshot
                    .node_inspector
                    .as_ref()
                    .map(|inspector| inspector.node),
                nodal: true,
                ..HitMap::default()
            },
        },
    };
    p.fill(Area(0, 0, w, 38), PANEL);
    p.text(Area(12, 11, 144, 16), ACCENT, "LIUCAST", 2);
    p.text(Area(110, 15, 110, 10), MUTED, "STUDIO LITE", 1);
    for (x, label, control) in [
        (
            226,
            if workspace.compact {
                "COMPACTO"
            } else {
                "COMODO"
            },
            StudioControl::ToggleDensity,
        ),
        (302, &format!("UI {scale}%"), StudioControl::CycleScale),
    ] {
        p.button(
            Area(x, 7, 70, 24),
            label,
            Some(UiHit::StudioControl(control)),
        );
    }
    for (x, label, hit) in [
        (w - 372, "GUARDAR", Some(UiHit::SaveLayout)),
        (
            w - 302,
            "DESHACER",
            workspace.can_undo.then_some(UiHit::UndoGraph),
        ),
        (
            w - 232,
            "REHACER",
            workspace.can_redo.then_some(UiHit::RedoGraph),
        ),
        (w - 162, "CUT F6", Some(UiHit::StudioCut)),
        (
            w - 92,
            if snapshot.recording {
                "DETENER F5"
            } else {
                "GRABAR F5"
            },
            Some(UiHit::Record),
        ),
    ] {
        p.button(Area(x, 7, 66, 24), label, hit);
    }

    let middle = canvas.2;
    let stage = monitor_stage();
    let single = matches!(
        stage,
        MonitorStage::SinglePreview | MonitorStage::SingleProgram
    );
    let pane_w = if single { middle } else { (middle - 4) / 2 };
    let (preview, program) = (
        snapshot.preview.slot(snapshot.active_canvas),
        workspace.program_preview.slot(snapshot.active_canvas),
    );
    let panes = [
        (
            canvas.0,
            if workspace.preview_dirty {
                "PREVIEW / CAMBIOS"
            } else {
                "PREVIEW"
            },
            preview_image(snapshot, preview),
            ACCENT,
            workspace.preview_health,
            false,
        ),
        (
            if single {
                canvas.0
            } else {
                canvas.0 + pane_w + 4
            },
            "PROGRAM",
            slot_image(program),
            TEXT,
            workspace.program_health,
            true,
        ),
    ];
    for (x, label, frame, color, health, is_program) in panes {
        if stage == MonitorStage::SinglePreview && is_program {
            continue;
        }
        if stage == MonitorStage::SingleProgram && !is_program {
            continue;
        }
        p.fill(Area(x, 42, pane_w, monitors), PANEL);
        p.text(Area(x + 4, 47, pane_w - 8, 10), color, label, 1);
        let scope_h = if is_program { 15 } else { 0 };
        let body = Area(x + 2, 78, pane_w - 4, (42 + monitors - 2) - 78 - scope_h);
        p.fill(body, BG);
        if let Some((width, height, pixels)) = frame {
            let fit =
                liucast_blood::studio_monitor_fit([body.2 as u32, body.3 as u32], [width, height])
                    .map_err(|error| UiError::Native(format!("encuadre Studio Lite: {error}")))?;
            let [x_offset, y_offset, tw, th] = fit.image;
            let image = Area(body.0 + x_offset, body.1 + y_offset, tw, th);
            p.bitmap(image, width, height, pixels);
            if workspace.guides {
                for [dx, dy] in fit.insets {
                    outline(
                        &mut p,
                        Area(image.0 + dx, image.1 + dy, tw - 2 * dx, th - 2 * dy),
                        MUTED,
                    );
                }
            }
            if !is_program && workspace.monitor != StudioMonitor::Final {
                outline(&mut p, image, ACCENT);
            }
        } else {
            let idle = match workspace.monitor {
                StudioMonitor::Cable(edge) if !is_program => {
                    if snapshot.graph.edges.contains(&edge) {
                        "CABLE SIN MUESTRA"
                    } else {
                        "CABLE DESCONECTADO"
                    }
                }
                _ => "SIN SENAL",
            };
            p.text(
                Area(body.0 + 8, body.1 + 8, body.2 - 12, 10),
                MUTED,
                idle,
                1,
            );
        }
        if !is_program {
            for (i, (mode, label)) in [
                (StudioMonitor::Final, "FINAL"),
                (StudioMonitor::Widget, "WIDGET"),
                (StudioMonitor::Node, "NODO"),
            ]
            .into_iter()
            .enumerate()
            {
                let button = Area(x + 4 + i as i32 * 47, 60, 44, 16);
                p.button(
                    button,
                    label,
                    Some(UiHit::StudioControl(StudioControl::Monitor(mode))),
                );
                if mode == workspace.monitor {
                    p.fill(Area(button.0, button.bottom() - 1, button.2, 1), ACCENT);
                }
            }
        } else {
            p.button(
                Area(x + 4, 60, 80, 16),
                if workspace.guides {
                    "GUIAS SI"
                } else {
                    "GUIAS NO"
                },
                Some(UiHit::StudioControl(StudioControl::ToggleGuides)),
            );
            for (i, (id, label)) in [(1, "16:9"), (2, "9:16")].into_iter().enumerate() {
                p.button(
                    Area(x + 88 + i as i32 * 43, 60, 40, 16),
                    label,
                    Some(UiHit::Canvas(id)),
                );
            }
            draw_luma_scope(&mut p, Area(body.0, body.bottom() + 1, body.2, 15), frame);
        }
        let mut badge_y = body.1 + 22;
        for (active, label) in [
            (health.stalled, "FRAME RETENIDO"),
            (health.saturated, "PREVIEW SATURADO"),
            (health.filters_bypassed, "FILTRO OMITIDO"),
            (health.widgets_degraded, "WIDGET DEGRADADO"),
        ] {
            if active && badge_y + 11 <= body.bottom() {
                p.fill(Area(body.0 + 5, badge_y, 115, 11), PANEL);
                p.text(
                    Area(body.0 + 8, badge_y + 2, body.2 - 12, 7),
                    ACCENT,
                    label,
                    1,
                );
                badge_y += 13;
            }
        }
    }

    let y = canvas.1 - 34;
    p.fill(Area(canvas.0, y, middle, 30), PANEL);
    p.text(Area(canvas.0 + 9, y + 11, 110, 10), TEXT, "GRAFO", 1);
    p.button(
        Area(canvas.0 + 65, y + 5, 74, 20),
        if snapshot.snap_enabled {
            "SNAP SI"
        } else {
            "SNAP NO"
        },
        Some(UiHit::GraphSnap),
    );
    p.button(
        Area(canvas.0 + 143, y + 5, 80, 20),
        "AGRUPAR",
        (snapshot.selected_nodes.len() >= 2).then_some(UiHit::GraphGroup),
    );
    p.button(
        Area(canvas.0 + 227, y + 5, 92, 20),
        stage.label(),
        Some(UiHit::CycleMonitorStage),
    );
    p.button(
        Area(canvas.right() - 152, y + 5, 68, 20),
        &format!("{}%", workspace.graph_zoom_percent),
        Some(UiHit::Viewport {
            zoom: 100,
            x: 0,
            y: 0,
        }),
    );
    p.text(
        Area(canvas.right() - 79, y + 11, 76, 10),
        MUTED,
        "RUEDA / PAN",
        1,
    );

    if canvas.3 > 0 {
        draw_canvas(&mut p, snapshot, canvas);
    }
    let side = Area(0, 42, left, h - 66);
    p.fill(side, PANEL);
    p.text(Area(10, 51, left - 16, 14), TEXT, "BIBLIOTECA", 1);
    let search = if snapshot.palette_open {
        format!("{} _", snapshot.palette_query)
    } else {
        "BUSCAR [TAB]".into()
    };
    p.button(
        Area(8, 67, left - 16, 24),
        &search,
        Some(UiHit::GraphSearch),
    );
    let entries = if snapshot.palette_open {
        let button_width = (left - 24) / 2;
        for (i, category) in PaletteCategory::ALL.into_iter().enumerate() {
            let x = 8 + (i as i32 % 2) * (button_width + 8);
            let y = 96 + (i as i32 / 2) * 20;
            let area = Area(x, y, button_width, 18);
            p.button(
                area,
                category.label_es(),
                Some(UiHit::GraphPaletteCategory(category)),
            );
            if snapshot.palette_category == category {
                p.fill(Area(x, y + 17, button_width, 1), ACCENT);
            }
        }
        snapshot.palette_results.as_slice()
    } else {
        &BASE
    };
    let start = if snapshot.palette_open { 140 } else { 100 };
    if entries.is_empty() {
        p.text(Area(8, start, left - 16, 10), MUTED, "SIN RESULTADOS", 1);
    }
    let row = if workspace.compact { 19 } else { 24 };
    let dock_y = side.bottom() - 154;
    let visible_count = ((dock_y - start).max(0) / row) as usize;
    let scroll_offset = if snapshot.palette_open {
        snapshot
            .palette_selected
            .saturating_sub(visible_count.saturating_sub(1))
    } else {
        0
    };
    for (vi, kind) in entries
        .iter()
        .enumerate()
        .skip(scroll_offset)
        .take(visible_count)
    {
        let y = start + (vi - scroll_offset) as i32 * row;
        let area = Area(8, y, left - 16, row - 3);
        if snapshot.palette_open && vi == snapshot.palette_selected {
            p.fill(area, ACCENT);
            p.text(
                Area(area.0 + 6, y + 4, area.2 - 12, 12),
                BG,
                kind.label_es(),
                1,
            );
            // Selected rows keep their click target so a pointer add still works.
            p.hit(area, UiHit::GraphPaletteAdd(*kind));
        } else {
            p.button(area, kind.label_es(), Some(UiHit::GraphPaletteAdd(*kind)));
        }
    }
    draw_dock(&mut p, snapshot, left, dock_y);

    draw_inspector(&mut p, snapshot, Area(w - right, 42, right, h - 133));
    draw_outputs(&mut p, snapshot, Area(w - right, h - 91, right, 67));
    for (axis, area) in [
        Area(left, 42, 4, h - 66),
        Area(w - right - 4, 42, 4, h - 66),
        Area(canvas.0, 42 + monitors, middle, 3),
    ]
    .into_iter()
    .enumerate()
    {
        p.hit(
            area,
            UiHit::PanelResize {
                left: left as u16,
                right: right as u16,
                monitors: monitors as u16,
                axis: axis as u8,
            },
        );
    }
    p.fill(Area(0, h - 24, w, 24), PANEL);
    let telemetry = telemetry_line(snapshot);
    p.text(
        Area(8, h - 16, w / 2 - 16, 10),
        if snapshot.graph_valid { MUTED } else { ACCENT },
        if snapshot.recording || snapshot.streaming {
            &telemetry
        } else {
            &snapshot.graph_status
        },
        1,
    );
    p.text(
        Area(w / 2, h - 16, w / 2 - 8, 10),
        TEXT,
        &snapshot.status,
        1,
    );
    if let Some(config) = snapshot.config {
        draw_output_config(&mut p, snapshot, config);
    }
    Ok(p.out)
}

fn outline(p: &mut Paint, Area(x, y, w, h): Area, color: u32) {
    for edge in [
        Area(x, y, w, 1),
        Area(x, y + h - 1, w, 1),
        Area(x, y, 1, h),
        Area(x + w - 1, y, 1, h),
    ] {
        p.fill(edge, color);
    }
}

type Image<'a> = (u32, u32, &'a [u32]);

fn sampled_luma(pixels: &[u32], samples: &mut [u32]) {
    let (step, remainder) = (pixels.len() / samples.len(), pixels.len() % samples.len());
    let count = samples.len();
    for (i, sample) in samples.iter_mut().enumerate() {
        let rgb = pixels[i * step + i * remainder / count];
        let r = (rgb >> 16) & 255;
        let g = (rgb >> 8) & 255;
        let b = rgb & 255;
        *sample = (54 * r + 183 * g + 19 * b + 128) >> 8;
    }
}

fn draw_luma_scope(p: &mut Paint, area: Area, frame: Option<Image<'_>>) {
    p.fill(area, BG);
    let mut samples = [0; liucast_blood::STUDIO_SCOPE_SAMPLES];
    let data = frame
        .map(|(_, _, pixels)| pixels)
        .filter(|pixels| !pixels.is_empty());
    let bins = data.map(|pixels| {
        let len = pixels.len().min(samples.len());
        sampled_luma(pixels, &mut samples[..len]);
        liucast_blood::studio_luma_scope(&samples[..len])
    });
    let label = match &bins {
        Some(Ok(_)) => "LUMA",
        Some(Err(error)) => {
            static WARN: std::sync::Once = std::sync::Once::new();
            WARN.call_once(|| {
                liucast_log::warn!("ui", "scope de luminancia no disponible: {error}")
            });
            "LUMA: NO DISP."
        }
        None => "LUMA: SIN SENAL",
    };
    p.text(Area(area.0 + 4, area.1 + 4, area.2 - 8, 7), MUTED, label, 1);
    if let Some(Ok(bins)) = bins {
        let bar = (area.2 - 42) / bins.len() as i32;
        let peak = bins.iter().copied().max().unwrap_or(1).max(1);
        for (i, bin) in bins.into_iter().enumerate() {
            let h = (bin * 12).div_ceil(peak) as i32;
            p.fill(
                Area(
                    area.0 + 38 + i as i32 * bar,
                    area.bottom() - 1 - h,
                    bar - 1,
                    h,
                ),
                ACCENT,
            );
        }
    }
}

fn slot_image(slot: &PreviewSlot) -> Option<Image<'_>> {
    slot.is_real()
        .then_some((slot.width, slot.height, &slot.pixels))
}

fn preview_image<'a>(snapshot: &'a UiSnapshot, slot: &'a PreviewSlot) -> Option<Image<'a>> {
    let mode = snapshot.workspace.monitor;
    let node = match mode {
        StudioMonitor::Final => return slot_image(slot),
        StudioMonitor::Cable(edge) => {
            // Current taps publish the producer's first output, before wire conversion.
            if edge.from_port != 0 || !snapshot.graph.edges.contains(&edge) {
                return None;
            }
            snapshot.graph.node(edge.from_node)?
        }
        StudioMonitor::Node | StudioMonitor::Widget => {
            snapshot.graph.node(snapshot.selected_node?)?
        }
    };
    let widget = matches!(node.kind, NodeKind::Widget(_));
    if node.bypass
        || node.muted
        || (mode == StudioMonitor::Widget && !widget)
        || (mode == StudioMonitor::Node && widget)
        || (matches!(node.kind, NodeKind::Filter(_))
            && snapshot.workspace.preview_health.filters_bypassed)
    {
        return None;
    }
    snapshot.node_thumbnails.iter().find_map(|(id, thumbnail)| {
        (*id == node.id).then_some((
            thumbnail.width,
            thumbnail.height,
            thumbnail.pixels.as_slice(),
        ))
    })
}

fn draw_dock(p: &mut Paint, s: &UiSnapshot, width: i32, y: i32) {
    p.fill(Area(8, y, width - 16, 1), GRID);
    p.text(Area(8, y + 7, width - 16, 9), TEXT, "ESCENAS / MEZCLA", 1);
    if let Some(index) = s.scenes.iter().position(|scene| scene.id == s.active_scene) {
        let scene = &s.scenes[index];
        let name = s
            .scene_rename
            .as_ref()
            .filter(|(id, _)| *id == scene.id)
            .map_or(scene.name.as_str(), |(_, text)| text.as_str());
        p.button(Area(8, y + 21, width - 40, 18), name, None);
        p.fill(Area(8, y + 38, width - 40, 1), ACCENT);
        p.button(
            Area(width - 28, y + 21, 20, 18),
            ">",
            (s.scenes.len() > 1).then(|| UiHit::Scene(s.scenes[(index + 1) % s.scenes.len()].id)),
        );
        p.button(Area(8, y + 118, 18, 17), "+", Some(UiHit::SceneAdd));
        p.button(
            Area(29, y + 118, 22, 17),
            "D",
            Some(UiHit::SceneDup(s.active_scene)),
        );
        p.button(
            Area(54, y + 118, 22, 17),
            "N",
            Some(UiHit::SceneRename(s.active_scene)),
        );
    }
    for (i, (name, channel, level, muted, solo, hit)) in [
        (
            "MIC",
            AudioChannel::Mic,
            s.mic_level,
            s.mic_muted,
            s.mic_solo,
            UiHit::MuteMic,
        ),
        (
            "SYS",
            AudioChannel::System,
            s.system_level,
            s.system_muted,
            s.system_solo,
            UiHit::MuteSystem,
        ),
        (
            "OUT",
            AudioChannel::Master,
            s.master_level,
            s.master_muted,
            s.master_solo,
            UiHit::MuteMaster,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let y = y + 45 + i as i32 * 18;
        p.button(Area(8, y, 31, 15), name, Some(hit));
        let meter = width - 107;
        p.fill(Area(43, y + 5, meter, 4), GRID);
        if !muted {
            p.fill(
                Area(43, y + 5, (meter as f32 * level.clamp(0.0, 1.0)) as i32, 4),
                ACCENT,
            );
        }
        p.button(
            Area(width - 61, y, 15, 15),
            if solo { "S*" } else { "S" },
            Some(UiHit::Solo(channel)),
        );
        p.button(
            Area(width - 43, y, 15, 15),
            "-",
            Some(UiHit::GainDown(channel)),
        );
        p.button(
            Area(width - 25, y, 15, 15),
            "+",
            Some(UiHit::GainUp(channel)),
        );
    }
    p.button(
        Area(8, y + 102, 70, 17),
        "WIDGETS",
        Some(UiHit::GraphPaletteCategory(PaletteCategory::Widget)),
    );
    p.button(
        Area(81, y + 102, width - 89, 17),
        if s.streaming { "DETENER" } else { "CLI RTMPS" },
        s.streaming.then_some(UiHit::Emit),
    );
    p.text(
        Area(81, y + 125, width - 89, 9),
        MUTED,
        &format!("EVENTOS {}", s.recent_events.len()),
        1,
    );
    if let Some(event) = s.recent_events.last() {
        p.text(Area(8, y + 141, width - 16, 9), MUTED, &event.text, 1);
    }
}

fn draw_outputs(p: &mut Paint, s: &UiSnapshot, panel: Area) {
    p.fill(panel, PANEL);
    let x = panel.0 + 8;
    p.text(Area(x, panel.1 + 5, panel.2 - 16, 9), TEXT, "SALIDAS", 1);
    for (i, (kind, label)) in [
        (UiModuleKind::Twitch, "TWITCH"),
        (UiModuleKind::YouTube, "YOUTUBE"),
    ]
    .into_iter()
    .enumerate()
    {
        let y = panel.1 + 18 + i as i32 * 20;
        p.button(Area(x, y, 53, 17), "CFG", Some(UiHit::ModuleConfig(kind)));
        let area = Area(x + 57, y, panel.2 - 73, 17);
        p.button(area, label, Some(UiHit::ModuleToggle(kind)));
        if s.enabled_modules.contains(&kind) {
            p.fill(Area(area.0, area.bottom() - 1, area.2, 1), ACCENT);
        }
    }
}

fn draw_output_config(p: &mut Paint, s: &UiSnapshot, config: ConfigState) {
    let area = Area(
        p.size.0 as i32 / 2 - 150,
        p.size.1 as i32 / 2 - 60,
        300,
        120,
    );
    let Area(x, y, w, _) = area;
    p.fill(area, PANEL);
    outline(p, area, ACCENT);
    p.text(
        Area(x + 12, y + 12, w - 24, 9),
        TEXT,
        "CONFIGURAR SALIDA",
        1,
    );
    if let ConfigTarget::Module(kind) = config.target {
        if let Some((_, draft)) = s.output_drafts.iter().find(|(module, _)| *module == kind) {
            p.text(Area(x + 12, y + 30, w - 24, 9), MUTED, &draft.ingest, 1);
            p.button(
                Area(x + 12, y + 49, 50, 20),
                draft.format.label_es(),
                Some(UiHit::ConfigOutputFormat),
            );
            p.button(
                Area(x + 70, y + 49, 22, 20),
                "-",
                Some(UiHit::ConfigOutputBitrate(-500)),
            );
            p.text(
                Area(x + 98, y + 55, 85, 9),
                TEXT,
                &format!("{} KBPS", draft.bitrate_kbps),
                1,
            );
            p.button(
                Area(x + 187, y + 49, 22, 20),
                "+",
                Some(UiHit::ConfigOutputBitrate(500)),
            );
        }
    }
    p.button(
        Area(x + 12, y + 85, 70, 21),
        "CERRAR",
        Some(UiHit::ConfigClose),
    );
}

fn port_color(kind: PortKind) -> u32 {
    match kind {
        PortKind::Video => 0x007c_b5ff,
        PortKind::Audio => 0x0075_dbaf,
        PortKind::Widget => 0x00c7_9fef,
        PortKind::Control => ACCENT,
    }
}

fn draw_canvas(p: &mut Paint, snapshot: &UiSnapshot, canvas: Area) {
    let old_clip = std::mem::replace(&mut p.clip, canvas);
    let map = &p.out.hitmap;
    let scale = f64::from(map.graph_zoom_percent.clamp(25, 200)) / 100.0;
    let (pan_x, pan_y) = (map.graph_pan_x, map.graph_pan_y);
    let point = |x, y| {
        (
            canvas.0 + (f64::from(x - pan_x) * scale).round() as i32,
            canvas.1 + (f64::from(y - pan_y) * scale).round() as i32,
        )
    };
    let area = |x, y, w, h| {
        let (sx, sy) = point(x, y);
        let (ex, ey) = point(x + w, y + h);
        Area(sx, sy, (ex - sx).max(1), (ey - sy).max(1))
    };
    let period = (32.0 * scale).round() as usize;
    let (ox, oy) = point(0, 0);
    for y in (canvas.1 + (oy - canvas.1).rem_euclid(period as i32)..canvas.bottom()).step_by(period)
    {
        for x in
            (canvas.0 + (ox - canvas.0).rem_euclid(period as i32)..canvas.right()).step_by(period)
        {
            p.fill(Area(x, y, 1, 1), GRID);
        }
    }

    let groups: BTreeMap<_, _> = snapshot
        .graph
        .subgraphs
        .iter()
        .map(|group| (group.id, group))
        .collect();
    let mut bounds = BTreeMap::new();
    for node in &snapshot.graph.nodes {
        if let Some(id) = node.subgraph {
            let b = bounds.entry(id).or_insert((
                node.x,
                node.y,
                node.x + NODE_WIDTH,
                node.y + NODE_HEIGHT,
            ));
            *b = (
                b.0.min(node.x),
                b.1.min(node.y),
                b.2.max(node.x + NODE_WIDTH),
                b.3.max(node.y + NODE_HEIGHT),
            );
        }
    }
    for (id, (x, y, ex, ey)) in bounds {
        let Some(group) = groups.get(&id) else {
            continue;
        };
        if !group.collapsed {
            let a = area(x - 5, y - 17, ex - x + 10, ey - y + 22);
            p.fill(a, 0x001d_232c);
        }
        p.button(
            area(x, if group.collapsed { y } else { y - 16 }, NODE_WIDTH, 15),
            &group.title,
            Some(UiHit::GraphSubgraph(id)),
        );
    }

    let nodes: BTreeMap<_, _> = snapshot
        .graph
        .nodes
        .iter()
        .filter(|node| {
            !node
                .subgraph
                .and_then(|id| groups.get(&id))
                .is_some_and(|group| group.collapsed)
        })
        .map(|node| (node.id, node))
        .collect();
    let port = |node: &GraphNode, index: usize, output: bool| {
        let count = if output {
            node.outputs().len()
        } else {
            node.inputs().len()
        };
        point(
            node.x + if output { NODE_WIDTH } else { 0 },
            node.y + (index as i32 + 1) * NODE_HEIGHT / (count as i32 + 1),
        )
    };
    for edge in &snapshot.graph.edges {
        let (Some(from), Some(to)) = (nodes.get(&edge.from_node), nodes.get(&edge.to_node)) else {
            continue;
        };
        let Some(spec) = from.outputs().get(edge.from_port as usize) else {
            continue;
        };
        if to.inputs().get(edge.to_port as usize).is_none() {
            continue;
        }
        let ((x, y), (ex, ey)) = (
            port(from, edge.from_port as usize, true),
            port(to, edge.to_port as usize, false),
        );
        let mid = (x + ex) / 2;
        let color = if snapshot.workspace.monitor == StudioMonitor::Cable(*edge) {
            ACCENT
        } else {
            port_color(spec.kind)
        };
        p.fill(Area(x.min(mid), y, (mid - x).abs() + 1, 2), color);
        p.fill(Area(mid, y.min(ey), 2, (ey - y).abs() + 1), color);
        p.fill(Area(mid.min(ex), ey, (ex - mid).abs() + 1, 2), color);
    }
    let thumbnails: BTreeMap<_, _> = snapshot
        .node_thumbnails
        .iter()
        .map(|(id, image)| (*id, image))
        .collect();
    for (&id, node) in &nodes {
        let a = area(node.x, node.y, NODE_WIDTH, NODE_HEIGHT);
        if a.intersect(canvas).is_none() {
            continue;
        }
        p.fill(
            a,
            if snapshot.selected_nodes.contains(&id) || snapshot.selected_node == Some(id) {
                ACCENT
            } else {
                GRID
            },
        );
        p.fill(Area(a.0 + 1, a.1 + 1, a.2 - 2, a.3 - 2), CARD);
        p.text(Area(a.0 + 6, a.1 + 4, a.2 - 12, 8), TEXT, &node.title, 1);
        if let Some(image) = thumbnails.get(&id) {
            p.bitmap(
                Area(a.0 + 6, a.1 + 14, (a.2 - 12).min(34), (a.3 - 16).min(17)),
                image.width,
                image.height,
                &image.pixels,
            );
        } else if a.3 >= 27 {
            p.text(
                Area(a.0 + 6, a.1 + 17, a.2 - 12, 8),
                MUTED,
                snapshot
                    .graph_availability
                    .get(&id)
                    .copied()
                    .unwrap_or(liucast_graph::NodeAvailability::Unavailable)
                    .label_es(),
                1,
            );
        }
        p.hit(a, UiHit::GraphNode(id));
        for (output, ports) in [(false, node.inputs()), (true, node.outputs())] {
            for (index, spec) in ports.iter().enumerate() {
                let (x, y) = port(node, index, output);
                let port = index as u8;
                let active = snapshot.link_source == Some((id, port, output));
                p.fill(
                    Area(x - 2, y - 2, 5, 5),
                    if active { TEXT } else { port_color(spec.kind) },
                );
                p.hit(
                    Area(x - 3, y - 3, 7, 7),
                    if output {
                        UiHit::GraphPortOut { node: id, port }
                    } else {
                        UiHit::GraphPortIn { node: id, port }
                    },
                );
            }
        }
    }
    if let Some((x0, y0, x1, y1)) = snapshot.marquee {
        let (x, y) = point(x0.min(x1), y0.min(y1));
        let (ex, ey) = point(x0.max(x1), y0.max(y1));
        for a in [
            Area(x, y, ex - x, 1),
            Area(x, ey, ex - x, 1),
            Area(x, y, 1, ey - y),
            Area(ex, y, 1, ey - y),
        ] {
            p.fill(a, ACCENT);
        }
    }
    p.clip = old_clip;
}

fn draw_inspector(p: &mut Paint, snapshot: &UiSnapshot, panel: Area) {
    p.fill(panel, PANEL);
    let (x, y, w) = (panel.0 + 8, panel.1 + 9, panel.2 - 16);
    p.text(Area(x, y, w, 9), TEXT, "INSPECTOR", 1);
    let Some(inspector) = &snapshot.node_inspector else {
        p.text(Area(x, y + 22, w, 9), MUTED, "SELECCIONA UN NODO", 1);
        return;
    };
    p.text(Area(x, y + 17, w, 9), ACCENT, &inspector.title, 1);
    p.text(
        Area(x, y + 30, w, 9),
        MUTED,
        inspector
            .state_label
            .as_deref()
            .unwrap_or(inspector.availability.label_es()),
        1,
    );
    let row_height =
        ((panel.bottom() - y - 52) / (inspector.rows.len().max(1) as i32)).clamp(14, 23);
    for (index, &control) in inspector.rows.iter().enumerate() {
        let y = y + 47 + index as i32 * row_height;
        if y + row_height > panel.bottom() {
            break;
        }
        draw_inspector_row(p, snapshot, inspector, control, Area(x, y, w, row_height));
    }
}

fn draw_inspector_row(
    p: &mut Paint,
    snapshot: &UiSnapshot,
    inspector: &NodeInspector,
    control: InspectorControl,
    Area(x, y, w, row_height): Area,
) {
    let split = w / 2;
    p.text(Area(x, y + 3, split - 2, 9), MUTED, control.label_es(), 1);
    let value = if control == InspectorControl::Bypass {
        let enabled = snapshot
            .graph
            .node(inspector.node)
            .is_some_and(|node| node.bypass);
        if enabled { "SI" } else { "NO" }.into()
    } else {
        inspector_row_value(&inspector.params, control)
    };
    let action = |action| Some(UiHit::InspectorRow(control, action));
    let rx = x + split;
    let rw = w - split;
    let bh = row_height - 2;
    let row_action = match control.kind() {
        InspectorControlKind::Step => {
            p.button(Area(rx, y, 13, bh), "-", action(InspectorRowAction::Dec));
            p.text(Area(rx + 15, y + 3, rw - 29, 9), TEXT, &value, 1);
            p.button(
                Area(rx + rw - 13, y, 13, bh),
                "+",
                action(InspectorRowAction::Inc),
            );
            return;
        }
        InspectorControlKind::Toggle => InspectorRowAction::Toggle,
        InspectorControlKind::Cycle => InspectorRowAction::Cycle,
        InspectorControlKind::Text => InspectorRowAction::Focus,
        InspectorControlKind::Trigger => InspectorRowAction::Trigger,
    };
    p.button(
        Area(rx, y, rw, bh),
        if value.is_empty() { "EDITAR" } else { &value },
        action(row_action),
    );
    if snapshot.inspector_focus_control == Some(control) {
        p.fill(Area(rx, y + bh - 1, rw, 1), ACCENT);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use liucast_ui_core::{UiCore, UiCoreEvent};

    use super::*;
    use crate::native::interaction::Interaction;
    use crate::native::interaction::Key;

    #[test]
    fn scope_uses_program_not_preview_and_clears_with_program() {
        publish_monitor_layout(MonitorStage::Dual, None);
        let mut core = UiCore::offline();
        core.set_preview_frame(1, 1, 1, 1, vec![0]).unwrap();
        let geometry = liucast_blood::studio_lite_geometry(960, 540, 100, [180, 220, 160]).unwrap();
        let [x, _, cw, _] = geometry.canvas;
        let pane = (cw - 4) / 2;
        let body_w = pane - 4;
        let bar = (body_w - 42) / 16;
        let first = x + pane + 4 + 2 + 38;
        let monitors = geometry.panels[2];
        let body_h = (42 + monitors - 2) - 78 - 15;
        let row = 78 + body_h + 1 + 15 - 2;
        let at = |x: i32| (row * 960 + x) as usize;
        let draw = |core: &UiCore| render_logical(&UiSnapshot::from_core(core), geometry).unwrap();
        assert_ne!(draw(&core).pixels[at(first + 15 * bar)], ACCENT);
        core.set_program_preview_frame(1, 1, 1, 1, vec![0x00ff_ffff])
            .unwrap();
        let signal = draw(&core);
        assert_eq!(signal.pixels[at(first + 15 * bar)], ACCENT);
        assert_ne!(signal.pixels[at(first)], ACCENT);
        core.clear_program_preview(1);
        assert_ne!(draw(&core).pixels[at(first + 15 * bar)], ACCENT);
    }

    #[test]
    fn inspect_uses_only_the_selected_kind_and_drops_unloaded_widget_images() {
        let mut core = UiCore::default();
        core.set_preview_frame(1, 1, 1, 1, vec![0xff0000]).unwrap();
        core.set_node_thumbnail(
            5,
            liucast_graph::NodeThumbnail::new(1, 1, 1, vec![0x00ff00]).unwrap(),
        );
        core.apply(UiCoreEvent::SelectNode(5)).unwrap();
        for (mode, expected) in [
            (StudioMonitor::Final, Some(0xff0000)),
            (StudioMonitor::Node, None),
            (StudioMonitor::Widget, Some(0x00ff00)),
        ] {
            core.apply(UiCoreEvent::StudioControl(StudioControl::Monitor(mode)))
                .unwrap();
            let snapshot = UiSnapshot::from_core(&core);
            assert_eq!(
                preview_image(&snapshot, &snapshot.preview.landscape)
                    .map(|(_, _, pixels)| pixels[0]),
                expected
            );
        }
        assert!(core.retain_widget_thumbnails(&BTreeMap::new()));
        let snapshot = UiSnapshot::from_core(&core);
        assert!(preview_image(&snapshot, &snapshot.preview.landscape).is_none());
        assert!(snapshot.preview.landscape.is_real());
    }

    #[test]
    fn pinned_cable_uses_its_producer_without_changing_program_or_following_rewires() {
        let mut core = UiCore::default();
        core.set_preview_frame(1, 1, 1, 1, vec![0xff0000]).unwrap();
        core.set_program_preview_frame(1, 1, 1, 1, vec![0x0000ff])
            .unwrap();
        core.set_node_thumbnail(
            3,
            liucast_graph::NodeThumbnail::new(1, 1, 1, vec![0x00ff00]).unwrap(),
        );
        core.apply(UiCoreEvent::StudioControl(StudioControl::PinInput {
            node: 4,
            port: 0,
        }))
        .unwrap();
        core.apply(UiCoreEvent::SelectNode(5)).unwrap();
        let snapshot = UiSnapshot::from_core(&core);
        assert_eq!(
            preview_image(&snapshot, &snapshot.preview.landscape)
                .unwrap()
                .2,
            &[0x00ff00]
        );
        assert_eq!(
            slot_image(&snapshot.workspace.program_preview.landscape)
                .unwrap()
                .2,
            &[0x0000ff]
        );
        // An incompatible replacement must leave the existing cable and pin intact.
        core.begin_link(2, 0, true);
        core.complete_link(4, 0, false);
        let snapshot = UiSnapshot::from_core(&core);
        assert!(snapshot.status.contains("rechazado"));
        assert!(preview_image(&snapshot, &snapshot.preview.landscape).is_some());

        core.begin_link(1, 0, true);
        core.complete_link(4, 0, false);
        let snapshot = UiSnapshot::from_core(&core);
        assert!(snapshot.graph.edge_exists(1, 0, 4, 0));
        assert!(!snapshot.graph.edge_exists(3, 0, 4, 0));
        assert!(snapshot.graph_valid);
        assert!(preview_image(&snapshot, &snapshot.preview.landscape).is_none());
        core.apply(UiCoreEvent::UndoGraph).unwrap();
        assert!(UiSnapshot::from_core(&core).graph.edge_exists(3, 0, 4, 0));
        core.apply(UiCoreEvent::StudioControl(StudioControl::Monitor(
            StudioMonitor::Final,
        )))
        .unwrap();
        let snapshot = UiSnapshot::from_core(&core);
        assert_eq!(
            preview_image(&snapshot, &snapshot.preview.landscape)
                .unwrap()
                .2,
            &[0xff0000]
        );
    }

    #[test]
    fn scaled_studio_uses_the_same_transform_for_pixels_and_pointer_targets() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::StudioControl(StudioControl::CycleScale))
            .unwrap();
        core.apply(UiCoreEvent::StudioControl(StudioControl::ToggleDensity))
            .unwrap();
        let rendered = render(&UiSnapshot::from_core(&core), 1440, 900).unwrap();
        assert_eq!(rendered.pixels.len(), 1440 * 900);
        let map = rendered.hitmap;
        assert_eq!(map.presentation_percent, 100);
        let control = StudioControl::Monitor(StudioMonitor::Widget);
        let center = map
            .regions
            .iter()
            .find(|r| r.hit == UiHit::StudioControl(control))
            .unwrap()
            .rect
            .center();
        let mut events = VecDeque::new();
        Interaction::new().pointer_down(&map, center.x as i32, center.y as i32, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::StudioControl(control)));
    }

    #[test]
    fn default_shell_exposes_typed_ports_and_clips_their_hit_targets() {
        let mut core = UiCore::default();
        let snapshot = UiSnapshot::from_core(&core);
        let rendered = try_render_ui_sized(&snapshot, WIDE_WIDTH, WIDE_HEIGHT).unwrap();
        let map = rendered.hitmap;
        assert!(map.nodal);
        assert_eq!(rendered.pixels.len(), WIDE_WIDTH * WIDE_HEIGHT);
        for kind in BASE {
            assert!(map
                .regions
                .iter()
                .any(|r| r.hit == UiHit::GraphPaletteAdd(kind)));
        }
        assert!(map
            .regions
            .iter()
            .any(|r| r.hit == UiHit::GraphPortOut { node: 1, port: 0 }));
        assert!(map
            .regions
            .iter()
            .any(|r| r.hit == UiHit::GraphPortIn { node: 4, port: 0 }));

        core.apply(UiCoreEvent::SetGraphViewport {
            zoom_percent: 175,
            pan_x: 85,
            pan_y: 30,
        })
        .unwrap();
        let map = render(&UiSnapshot::from_core(&core), MIN_WIDTH, MIN_HEIGHT)
            .unwrap()
            .hitmap;
        assert!(map
            .regions
            .iter()
            .filter(|r| matches!(
                r.hit,
                UiHit::GraphNode(_) | UiHit::GraphPortOut { .. } | UiHit::GraphPortIn { .. }
            ))
            .all(|r| r.rect.x >= map.graph_panel.x
                && r.rect.y >= map.graph_panel.y
                && r.rect.right() <= map.graph_panel.right()
                && r.rect.bottom() <= map.graph_panel.bottom()));
        let node = map
            .regions
            .iter()
            .find(|r| r.hit == UiHit::GraphNode(3))
            .unwrap();
        let [x, y] = map
            .to_graph(node.rect.center().x as i32, node.rect.center().y as i32)
            .unwrap();
        assert!((140..140 + NODE_WIDTH).contains(&x));
        assert!((24..24 + NODE_HEIGHT).contains(&y));
    }

    #[test]
    fn nodal_drag_coalesces_motion_and_uses_release_coordinates_or_cancels() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SelectNode(1)).unwrap();
        core.apply(UiCoreEvent::SetGraphViewport {
            zoom_percent: 150,
            pan_x: 0,
            pan_y: 0,
        })
        .unwrap();
        let map = render(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT)
            .unwrap()
            .hitmap;
        let center = map
            .regions
            .iter()
            .find(|r| r.hit == UiHit::GraphNode(1))
            .unwrap()
            .rect
            .center();
        let (x, y) = (center.x as i32, center.y as i32);
        let mut input = Interaction::new();
        let mut events = VecDeque::new();
        input.pointer_down(&map, x, y, &mut events);
        input.pointer_move(&map, x + 15, y, &mut events);
        input.pointer_move(&map, x + 30, y - 15, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::BeginNodeDrag(1)));
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::UpdateNodeDrag { dx: 20, dy: -10 })
        );
        assert!(events.is_empty());
        input.pointer_release(&map, x + 60, y - 30, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::UpdateNodeDrag { dx: 40, dy: -20 })
        );
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::EndNodeDrag { commit: true })
        );
        assert!(!input.cancel_node_drag(&mut events));

        input.pointer_down(&map, x, y, &mut events);
        assert_eq!(events.pop_front(), Some(UiEvent::BeginNodeDrag(1)));
        input.key(Key::Escape, &mut events);
        input.pointer_release(&map, x + 60, y, &mut events);
        assert_eq!(
            events.pop_front(),
            Some(UiEvent::EndNodeDrag { commit: false })
        );
        assert!(events.is_empty());
    }

    #[test]
    fn wheel_coalesces_steps_and_preserves_the_graph_point_under_the_cursor() {
        let mut core = UiCore::default();
        let map = render(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT)
            .unwrap()
            .hitmap;
        let x = map.graph_panel.x as i32 + 180;
        let y = map.graph_panel.y as i32 + 90;
        let mut input = Interaction::new();
        let mut events = VecDeque::new();
        input.wheel(&map, 4, 4, 1, &mut events);
        assert!(events.is_empty());
        input.wheel(&map, x, y, 1, &mut events);
        input.wheel(&map, x, y, 1, &mut events);
        let Some(UiEvent::SetGraphViewport {
            zoom_percent,
            pan_x,
            pan_y,
        }) = events.pop_front()
        else {
            panic!("viewport event missing");
        };
        assert_eq!(zoom_percent, 120);
        assert!(events.is_empty());
        core.apply(UiCoreEvent::SetGraphViewport {
            zoom_percent,
            pan_x,
            pan_y,
        })
        .unwrap();
        let next = render(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT)
            .unwrap()
            .hitmap;
        let [gx, gy] = map.to_graph(x, y).unwrap();
        let [nx, ny] = next.to_graph(x, y).unwrap();
        assert!((gx - nx).abs() <= 1 && (gy - ny).abs() <= 1);
    }

    #[test]
    fn preview_and_program_use_almost_half_the_useful_height() {
        publish_monitor_layout(MonitorStage::Dual, None);
        let core = UiCore::default();
        let rendered = render(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT).unwrap();
        let useful = WIDE_HEIGHT as i32 - 42 - 24;
        let monitors = rendered.hitmap.graph_panel.y as i32 - 79;
        assert!(
            monitors * 100 >= useful * 45 && monitors * 100 <= useful * 50,
            "monitor row {monitors} should be 45-50% of useful height {useful}"
        );
        assert!(
            rendered.hitmap.graph_panel.height >= 140.0,
            "graph canvas stays readable"
        );
        assert!(rendered
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::CycleMonitorStage));
    }

    #[test]
    fn f7_cycles_dual_single_and_collapsed_graph_without_engine_events() {
        publish_monitor_layout(MonitorStage::Dual, None);
        let mut input = Interaction::new();
        let mut events = VecDeque::new();
        input.key(Key::F7, &mut events);
        assert!(events.is_empty());
        assert_eq!(input.monitor_stage(), MonitorStage::SinglePreview);
        publish_monitor_layout(input.monitor_stage(), input.monitor_override());
        let core = UiCore::default();
        let single = render(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT).unwrap();
        let preview_buttons = single
            .hitmap
            .regions
            .iter()
            .filter(|region| {
                region.hit == UiHit::StudioControl(StudioControl::Monitor(StudioMonitor::Final))
            })
            .count();
        assert_eq!(preview_buttons, 1);
        input.key(Key::F7, &mut events);
        input.key(Key::F7, &mut events);
        assert_eq!(input.monitor_stage(), MonitorStage::GraphHidden);
        publish_monitor_layout(input.monitor_stage(), input.monitor_override());
        let hidden = render(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT).unwrap();
        assert_eq!(hidden.hitmap.graph_panel.height, 0.0);
        publish_monitor_layout(MonitorStage::Dual, None);
    }
}
