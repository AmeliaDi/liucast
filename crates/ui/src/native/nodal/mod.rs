//! Studio Lite workstation. This renderer consumes snapshots, never media workers.
//!
//! Layout lives in `layout`, raster primitives in `paint`, node cards and
//! cables in `graph`, and the contextual inspector in `inspector`. Theme
//! tokens are resolved by `native::theme` before any pixel is written.

use liucast_ui_core::{StudioControl, StudioMonitor};

use super::chrome::{self, LibraryTab, Page};
use super::theme;
use super::*;

mod graph;
mod inspector;
mod layout;
mod paint;

use graph::{draw_canvas, draw_graph_chrome, draw_search};
use inspector::{draw_inspector, draw_output_config};
use layout::{viewer_max_height, Area, FLOW_GAP, PAGES, TOP};
use paint::{fit_label, outline, Paint};

pub(super) fn render(
    snapshot: &UiSnapshot,
    width: usize,
    height: usize,
) -> Result<RenderedUi, UiError> {
    let workspace = &snapshot.workspace;
    let _theme = liucast_blood::studio_theme()
        .map_err(|error| UiError::Native(format!("tema Studio: {error}")))?;
    let geometry = liucast_blood::studio_lite_geometry(
        width.min(MAX_WIDTH) as u32,
        height.min(MAX_HEIGHT) as u32,
        // Casual HiDPI: the backend already allocated a physical framebuffer and
        // set `scale::percent()`. Blood logical shrink would require upscaling,
        // which the rebuild spec forbids. Host scale 175/200 is also outside the
        // Blood 100–150 geometry ABI, so Lite rasters 1:1 at the physical size.
        100,
        [
            workspace.left_panel_width,
            workspace.right_panel_width,
            workspace.monitor_height,
        ],
    )
    .map_err(|error| UiError::Native(format!("geometria Studio Lite: {error}")))?;
    let mut rendered = render_logical(snapshot, geometry)?;
    rendered.hitmap.presentation_percent = 100;
    let _ = super::scale::percent();
    Ok(rendered)
}

fn render_logical(
    snapshot: &UiSnapshot,
    geometry: liucast_blood::StudioLiteGeometry,
) -> Result<RenderedUi, UiError> {
    let [width, height] = geometry.logical;
    let mut chrome = chrome::snapshot();
    if snapshot.palette_open {
        chrome.library_collapsed = false;
        chrome.search_open = true;
        chrome.library_tab = match snapshot.palette_category {
            PaletteCategory::Widget => LibraryTab::Widgets,
            PaletteCategory::Entrada => {
                if chrome.library_tab == LibraryTab::Audio {
                    LibraryTab::Audio
                } else {
                    LibraryTab::Fuentes
                }
            }
            PaletteCategory::Filtro => {
                if chrome.library_tab == LibraryTab::Audio {
                    LibraryTab::Audio
                } else {
                    LibraryTab::Efectos
                }
            }
            PaletteCategory::Salida => chrome.library_tab,
        };
    }
    let left = if chrome.library_collapsed {
        0
    } else {
        i32::from(snapshot.workspace.left_panel_width).clamp(220, 280)
    };
    let right = i32::from(snapshot.workspace.right_panel_width).clamp(200, 340);
    let (w, h) = (width as i32, height as i32);
    let body_top = TOP;
    let body_bottom = h - PAGES;
    let center = Area(
        left,
        body_top,
        (w - left - right).max(80),
        body_bottom - body_top,
    );
    let viewer_max = viewer_max_height(center.3);
    let viewer_h = if chrome.viewers_expanded {
        viewer_max
    } else {
        chrome
            .viewer_height
            .max(i32::from(snapshot.workspace.monitor_height))
            .clamp(160, viewer_max)
    };
    let show_graph = chrome.page == Page::Nodos;
    let viewers = Area(
        center.0,
        center.1,
        center.2,
        if show_graph { viewer_h } else { 0 },
    );
    let graph = if show_graph {
        Area(
            center.0,
            viewers.bottom() + FLOW_GAP,
            center.2,
            (center.bottom() - viewers.bottom() - FLOW_GAP).max(layout::flow_min_height(center.3)),
        )
    } else {
        Area(center.0, center.1, center.2, center.3)
    };
    let graph_body = if show_graph {
        Area(
            graph.0 + 2,
            graph.1 + 24,
            (graph.2 - 6).max(8),
            (graph.3 - 26).max(8),
        )
    } else {
        graph
    };
    let next_node_id = snapshot
        .graph
        .nodes
        .iter()
        .map(|node| node.id)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let mut inspector_steps = Vec::new();
    if let Some(inspector) = &snapshot.node_inspector {
        for &control in &inspector.rows {
            if control.kind() == InspectorControlKind::Step {
                inspector_steps.push((control, chrome::step_value(&inspector.params, control)));
            }
        }
    }
    let mut p = Paint {
        size: (width, height),
        clip: Area(0, 0, w, h),
        hover: chrome.hover,
        theme: theme::active(),
        out: RenderedUi {
            pixels: vec![theme::active().background; width * height],
            hitmap: HitMap {
                window: (w, h),
                graph_panel: graph_body.rect(),
                graph_zoom_percent: snapshot.workspace.graph_zoom_percent,
                graph_pan_x: snapshot.workspace.graph_pan_x,
                graph_pan_y: snapshot.workspace.graph_pan_y,
                selected_nodes: snapshot.selected_nodes.clone(),
                inspector_node: snapshot
                    .node_inspector
                    .as_ref()
                    .map(|inspector| inspector.node),
                nodal: true,
                next_node_id,
                inspector_steps,
                inspector_codec: snapshot
                    .node_inspector
                    .as_ref()
                    .map(|inspector| inspector.params.codec),
                search_at: chrome.search_at,
                ..HitMap::default()
            },
        },
    };

    draw_top(&mut p, snapshot, w);
    if left > 0 {
        draw_library(
            &mut p,
            snapshot,
            Area(0, body_top, left, body_bottom - body_top),
            chrome.library_tab,
            snapshot.palette_open,
        );
    }
    match chrome.page {
        Page::Nodos => {
            draw_viewers(&mut p, snapshot, viewers, chrome.single_viewer)?;
            draw_graph_chrome(&mut p, snapshot, graph);
            draw_canvas(&mut p, snapshot, graph_body);
        }
        Page::Escenas => draw_scenes_page(&mut p, snapshot, graph),
        Page::Audio => draw_audio_page(&mut p, snapshot, graph),
        Page::Salidas => draw_outputs_page(&mut p, snapshot, graph),
    }
    draw_inspector(
        &mut p,
        snapshot,
        Area(w - right, body_top, right, body_bottom - body_top),
        &chrome,
    );
    draw_pages(&mut p, chrome.page, w, h);
    for (axis, area) in [
        Area(left.saturating_sub(2), body_top, 4, body_bottom - body_top),
        Area(w - right, body_top, 4, body_bottom - body_top),
        Area(center.0, viewers.bottom(), center.2, 4),
    ]
    .into_iter()
    .enumerate()
    {
        if area.2 > 0 && area.3 > 0 {
            p.hit(
                area,
                UiHit::PanelResize {
                    left: left.max(1) as u16,
                    right: right as u16,
                    monitors: viewer_h as u16,
                    axis: axis as u8,
                },
            );
        }
    }
    if chrome.search_open || snapshot.palette_open {
        draw_search(&mut p, snapshot, Area(0, 0, w, h), chrome.search_at);
    }
    draw_theme_menu(&mut p, w);
    inspector::draw_codec_menu(&mut p, snapshot);
    if let Some(config) = snapshot.config {
        draw_output_config(&mut p, snapshot, config);
    }
    Ok(p.out)
}

fn button_width(label: &str) -> i32 {
    (font::text_width(label, font::PX_CTRL, false) + 16).max(44)
}

fn draw_top(p: &mut Paint, snapshot: &UiSnapshot, w: i32) {
    p.fill(Area(0, 0, w, TOP), p.theme.panel);
    p.fill(Area(0, TOP - 1, w, 1), p.theme.border);
    p.text(
        Area(12, 8, 90, 16),
        p.theme.text,
        "LiuCast",
        font::PX_HEAD,
        false,
    );
    let live = snapshot.streaming;
    let status = if live {
        "Programa / en vivo"
    } else if snapshot.recording {
        "Grabando"
    } else {
        "Studio Lite"
    };
    let record = if snapshot.recording {
        "Detener"
    } else {
        "Grabar"
    };
    let emit = if snapshot.streaming {
        "DETENER"
    } else {
        "EMITIR"
    };
    let cut_w = button_width("Cortar");
    let emit_w = button_width(emit);
    let record_w = button_width(record);
    let redo_w = button_width("Rehacer");
    let undo_w = button_width("Deshacer");
    let save_w = button_width("Guardar");
    let gap = 4;
    let mut right = w - 8;
    let place = |right: &mut i32, width: i32| {
        *right -= width;
        let x = *right;
        *right -= gap;
        x
    };
    let cut_x = place(&mut right, cut_w);
    let emit_x = place(&mut right, emit_w);
    let record_x = place(&mut right, record_w);
    let show_redo = true;
    let show_undo = true;
    let show_save = true;
    let redo_x = place(&mut right, redo_w);
    let undo_x = place(&mut right, undo_w);
    let save_x = place(&mut right, save_w);
    if show_save {
        p.button(
            Area(save_x, 4, save_w, 24),
            "Guardar",
            Some(UiHit::SaveLayout),
            false,
        );
    }
    if show_undo {
        p.button(
            Area(undo_x, 4, undo_w, 24),
            "Deshacer",
            snapshot.workspace.can_undo.then_some(UiHit::UndoGraph),
            false,
        );
    }
    if show_redo {
        p.button(
            Area(redo_x, 4, redo_w, 24),
            "Rehacer",
            snapshot.workspace.can_redo.then_some(UiHit::RedoGraph),
            false,
        );
    }
    p.button(
        Area(record_x, 4, record_w, 24),
        record,
        Some(UiHit::Record),
        false,
    );
    p.button(Area(emit_x, 4, emit_w, 24), emit, Some(UiHit::Emit), true);
    p.button(
        Area(cut_x, 4, cut_w, 24),
        "Cortar",
        Some(UiHit::StudioCut),
        false,
    );
    let status_w = font::text_width(status, font::PX_LABEL, false);
    let status_x = 108;
    let theme_x = if status_x + status_w + 12 < right - 96 {
        p.text(
            Area(status_x, 9, status_w + 4, 14),
            if live { p.theme.program } else { p.theme.muted },
            status,
            font::PX_LABEL,
            false,
        );
        status_x + status_w + 12
    } else {
        status_x
    };
    let theme_w = (right - theme_x).clamp(0, 148);
    if theme_w >= 72 {
        p.button(
            Area(theme_x, 4, theme_w, 24),
            &fit_label(&p.theme.name, theme_w - 16, font::PX_CTRL),
            Some(UiHit::ThemeMenu),
            false,
        );
    }
}

fn draw_theme_menu(p: &mut Paint, w: i32) {
    if let Some(warning) = theme::warning() {
        p.text(
            Area(12, TOP + 4, w - 24, 14),
            p.theme.warning,
            &fit_label(&warning, w - 24, font::PX_META),
            font::PX_META,
            false,
        );
    }
    if !theme::menu_open() {
        return;
    }
    let catalog = theme::catalog();
    let row_h = 26;
    let menu_h = 12 + catalog.len() as i32 * row_h + 34;
    let menu = Area(328, TOP + 2, 220, menu_h);
    p.round(menu, p.theme.radius_panel, p.theme.card);
    outline(p, menu, p.theme.border);
    let mut y = menu.1 + 6;
    for (index, (id, name)) in catalog.iter().enumerate() {
        let row = Area(menu.0 + 6, y, menu.2 - 12, row_h - 2);
        let active = *id == p.theme.id;
        p.round(
            row,
            p.theme.radius_control,
            if active { p.theme.hover } else { p.theme.panel },
        );
        outline(
            p,
            row,
            if active {
                p.theme.preview
            } else {
                p.theme.border
            },
        );
        p.text(
            Area(row.0 + 8, row.1 + 6, row.2 - 16, 14),
            p.theme.text,
            name,
            font::PX_LABEL,
            false,
        );
        if index < 255 {
            p.hit(row, UiHit::ThemeSelect(index as u8));
        }
        y += row_h;
    }
    p.button(
        Area(menu.0 + 6, y + 2, menu.2 - 12, 24),
        "Guardar tema",
        Some(UiHit::ThemeSave),
        false,
    );
}

fn draw_library(
    p: &mut Paint,
    snapshot: &UiSnapshot,
    panel: Area,
    tab: LibraryTab,
    searching: bool,
) {
    p.fill(panel, p.theme.panel);
    p.fill(Area(panel.right() - 1, panel.1, 1, panel.3), p.theme.border);
    p.text(
        Area(panel.0 + 12, panel.1 + 8, panel.2 - 24, 16),
        p.theme.text,
        "Biblioteca",
        font::PX_HEAD,
        false,
    );
    let search = if snapshot.palette_open {
        format!("{} _", snapshot.palette_query)
    } else {
        "Buscar  [Tab]".into()
    };
    p.button(
        Area(panel.0 + 8, panel.1 + 28, panel.2 - 16, 24),
        &search,
        Some(UiHit::GraphSearch),
        false,
    );
    for (i, item) in LibraryTab::ALL.into_iter().enumerate() {
        let col = i as i32 % 3;
        let row = i as i32 / 3;
        let tab_w = (panel.2 - 16) / 3;
        let area = Area(
            panel.0 + 8 + col * tab_w,
            panel.1 + 56 + row * 24,
            tab_w - 2,
            22,
        );
        p.button(
            area,
            item.label(),
            Some(UiHit::LibraryTab(item as u8)),
            false,
        );
        if item == tab {
            p.fill(Area(area.0, area.bottom() - 2, area.2, 2), p.theme.preview);
        }
        if let Some(category) = item.category() {
            p.hit(area, UiHit::GraphPaletteCategory(category));
        }
    }
    let mut y = panel.1 + 108;
    if tab == LibraryTab::Escenas && !searching {
        for scene in &snapshot.scenes {
            let area = Area(panel.0 + 8, y, panel.2 - 16, 22);
            p.button(
                Area(area.0, area.1, area.2 - 72, area.3),
                &scene.name,
                Some(UiHit::Scene(scene.id)),
                false,
            );
            p.button(
                Area(area.right() - 70, area.1, 22, 22),
                "D",
                Some(UiHit::SceneDup(scene.id)),
                false,
            );
            p.button(
                Area(area.right() - 46, area.1, 22, 22),
                "N",
                Some(UiHit::SceneRename(scene.id)),
                false,
            );
            if scene.id == snapshot.active_scene {
                p.fill(Area(area.0, area.1, 2, area.3), p.theme.preview);
            }
            y += 24;
            if y + 24 > panel.bottom() - 36 {
                break;
            }
        }
        p.text(
            Area(panel.0 + 8, panel.bottom() - 52, panel.2 - 16, 14),
            p.theme.muted,
            "Reordenar: el motor no expone ReorderScene.",
            font::PX_META,
            false,
        );
        p.button(
            Area(panel.0 + 8, panel.bottom() - 30, 28, 22),
            "+",
            Some(UiHit::SceneAdd),
            false,
        );
        p.button(
            Area(panel.0 + 40, panel.bottom() - 30, 28, 22),
            "D",
            Some(UiHit::SceneDup(snapshot.active_scene)),
            false,
        );
        p.button(
            Area(panel.0 + 72, panel.bottom() - 30, 28, 22),
            "N",
            Some(UiHit::SceneRename(snapshot.active_scene)),
            false,
        );
        return;
    }
    let owned;
    let kinds: &[NodeKind] = if searching {
        &snapshot.palette_results
    } else {
        owned = chrome::library_kinds(tab, &snapshot.palette_results, false);
        &owned
    };
    if kinds.is_empty() {
        p.text(
            Area(panel.0 + 12, y, panel.2 - 24, 14),
            p.theme.muted,
            "Sin resultados",
            font::PX_LABEL,
            false,
        );
        return;
    }
    for &kind in kinds {
        if y + 22 > panel.bottom() - 8 {
            break;
        }
        p.button(
            Area(panel.0 + 8, y, panel.2 - 16, 22),
            kind.label_es(),
            Some(UiHit::GraphPaletteAdd(kind)),
            false,
        );
        y += 24;
    }
}
fn draw_viewers(
    p: &mut Paint,
    snapshot: &UiSnapshot,
    viewers: Area,
    single: bool,
) -> Result<(), UiError> {
    if viewers.3 <= 8 {
        return Ok(());
    }
    p.fill(viewers, p.theme.panel);
    let pane_w = if single {
        viewers.2 - 16
    } else {
        (viewers.2 - 24) / 2
    };
    let preview = snapshot.preview.slot(snapshot.active_canvas);
    let program = snapshot
        .workspace
        .program_preview
        .slot(snapshot.active_canvas);
    draw_monitor(
        p,
        snapshot,
        Area(viewers.0 + 8, viewers.1 + 6, pane_w, viewers.3 - 12),
        "Preview",
        p.theme.preview,
        preview_image(snapshot, preview),
        false,
    )?;
    if !single {
        draw_monitor(
            p,
            snapshot,
            Area(
                viewers.0 + 16 + pane_w,
                viewers.1 + 6,
                pane_w,
                viewers.3 - 12,
            ),
            "Programa",
            p.theme.program,
            slot_image(program),
            true,
        )?;
    }
    p.button(
        Area(viewers.right() - 176, viewers.1 + 6, 80, 20),
        if chrome::snapshot().viewers_expanded {
            "Contraer"
        } else {
            "Expandir"
        },
        Some(UiHit::ExpandViewers),
        false,
    );
    p.button(
        Area(viewers.right() - 92, viewers.1 + 6, 84, 20),
        if single { "Dual" } else { "Un visor" },
        Some(UiHit::SingleViewer),
        false,
    );
    p.text(
        Area(viewers.0 + 8, viewers.bottom() - 16, viewers.2 - 16, 12),
        p.theme.muted,
        "100% y pantalla completa: usa el estudio casual; fullscreen no esta en el backend.",
        font::PX_META,
        false,
    );
    Ok(())
}

fn draw_monitor(
    p: &mut Paint,
    snapshot: &UiSnapshot,
    pane: Area,
    label: &str,
    accent: u32,
    frame: Option<Image<'_>>,
    program: bool,
) -> Result<(), UiError> {
    p.text(
        Area(pane.0, pane.1, pane.2 - 90, 16),
        accent,
        label,
        font::PX_LABEL,
        false,
    );
    if !program {
        for (i, (mode, text)) in [
            (StudioMonitor::Final, "Final"),
            (StudioMonitor::Widget, "Widget"),
            (StudioMonitor::Node, "Nodo"),
        ]
        .into_iter()
        .enumerate()
        {
            let button = Area(pane.0 + 70 + i as i32 * 58, pane.1, 54, 18);
            p.button(
                button,
                text,
                Some(UiHit::StudioControl(StudioControl::Monitor(mode))),
                false,
            );
            if mode == snapshot.workspace.monitor {
                p.fill(
                    Area(button.0, button.bottom() - 2, button.2, 2),
                    p.theme.preview,
                );
            }
        }
    } else {
        p.button(
            Area(pane.0 + 72, pane.1, 70, 18),
            if snapshot.workspace.guides {
                "Guias"
            } else {
                "Sin guias"
            },
            Some(UiHit::StudioControl(StudioControl::ToggleGuides)),
            false,
        );
        for (i, (id, text)) in [(1, "16:9"), (2, "9:16")].into_iter().enumerate() {
            p.button(
                Area(pane.0 + 146 + i as i32 * 40, pane.1, 36, 18),
                text,
                Some(UiHit::Canvas(id)),
                false,
            );
        }
    }
    let body = Area(
        pane.0,
        pane.1 + 22,
        pane.2,
        pane.3 - 22 - if program { 18 } else { 0 },
    );
    outline(p, body, p.theme.border);
    p.fill(
        Area(body.0 + 1, body.1 + 1, body.2 - 2, body.3 - 2),
        p.theme.background,
    );
    if let Some((width, height, pixels)) = frame {
        let fit = liucast_blood::studio_monitor_fit(
            [(body.2 - 2).max(1) as u32, (body.3 - 2).max(1) as u32],
            [width, height],
        )
        .map_err(|error| UiError::Native(format!("encuadre Studio Lite: {error}")))?;
        let [x_offset, y_offset, tw, th] = fit.image;
        let image = Area(body.0 + 1 + x_offset, body.1 + 1 + y_offset, tw, th);
        p.blit(image, width, height, pixels);
        if snapshot.workspace.guides {
            for [dx, dy] in fit.insets {
                outline(
                    p,
                    Area(image.0 + dx, image.1 + dy, tw - 2 * dx, th - 2 * dy),
                    p.theme.muted,
                );
            }
        }
        if !program && snapshot.workspace.monitor != StudioMonitor::Final {
            outline(p, image, p.theme.preview);
        }
    } else {
        p.text(
            Area(body.0 + 8, body.1 + 8, body.2 - 12, 14),
            p.theme.muted,
            "SIN SENAL",
            font::PX_META,
            false,
        );
    }
    if program {
        draw_luma_scope(p, Area(pane.0, body.bottom() + 2, pane.2, 16), frame);
    }
    Ok(())
}

fn draw_pages(p: &mut Paint, page: Page, w: i32, h: i32) {
    p.fill(Area(0, h - PAGES, w, PAGES), p.theme.panel);
    p.fill(Area(0, h - PAGES, w, 1), p.theme.border);
    let width = (w / 4).max(80);
    for (i, item) in Page::ALL.into_iter().enumerate() {
        let area = Area(i as i32 * width, h - PAGES + 4, width - 4, 24);
        p.button(
            area,
            item.label(),
            Some(UiHit::StudioPage(item as u8)),
            false,
        );
        if item == page {
            p.fill(
                Area(area.0 + 12, area.bottom() - 2, area.2 - 24, 2),
                p.theme.preview,
            );
        }
    }
}

fn draw_scenes_page(p: &mut Paint, snapshot: &UiSnapshot, area: Area) {
    p.fill(area, p.theme.background);
    p.text(
        Area(area.0 + 16, area.1 + 12, area.2 - 32, 18),
        p.theme.text,
        "Escenas",
        font::PX_HEAD,
        false,
    );
    let mut y = area.1 + 40;
    for scene in &snapshot.scenes {
        let card = Area(area.0 + 16, y, (area.2 - 40).min(360), 36);
        p.round(card, p.theme.radius_panel, p.theme.card);
        outline(
            p,
            card,
            if scene.id == snapshot.active_scene {
                p.theme.preview
            } else {
                p.theme.border
            },
        );
        p.text(
            Area(card.0 + 12, card.1 + 10, card.2 - 24, 16),
            p.theme.text,
            &scene.name,
            font::PX_CTRL,
            false,
        );
        p.hit(card, UiHit::Scene(scene.id));
        y += 44;
    }
}

fn draw_audio_page(p: &mut Paint, snapshot: &UiSnapshot, area: Area) {
    p.fill(area, p.theme.background);
    p.text(
        Area(area.0 + 16, area.1 + 12, area.2 - 32, 18),
        p.theme.text,
        "Mezcla",
        font::PX_HEAD,
        false,
    );
    for (i, (name, channel, level, muted, solo, hit)) in [
        (
            "MIC",
            AudioChannel::Mic,
            snapshot.mic_level,
            snapshot.mic_muted,
            snapshot.mic_solo,
            UiHit::MuteMic,
        ),
        (
            "SYS",
            AudioChannel::System,
            snapshot.system_level,
            snapshot.system_muted,
            snapshot.system_solo,
            UiHit::MuteSystem,
        ),
        (
            "OUT",
            AudioChannel::Master,
            snapshot.master_level,
            snapshot.master_muted,
            snapshot.master_solo,
            UiHit::MuteMaster,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let y = area.1 + 48 + i as i32 * 48;
        p.round(
            Area(area.0 + 16, y, area.2 - 32, 40),
            p.theme.radius_panel,
            p.theme.card,
        );
        p.button(Area(area.0 + 24, y + 8, 48, 24), name, Some(hit), false);
        let meter = area.2 - 200;
        p.fill(Area(area.0 + 84, y + 18, meter, 6), p.theme.border);
        if !muted {
            p.fill(
                Area(
                    area.0 + 84,
                    y + 18,
                    (meter as f32 * level.clamp(0.0, 1.0)) as i32,
                    6,
                ),
                p.theme.audio_ok,
            );
        }
        p.button(
            Area(area.right() - 108, y + 8, 24, 24),
            if solo { "S*" } else { "S" },
            Some(UiHit::Solo(channel)),
            false,
        );
        p.button(
            Area(area.right() - 80, y + 8, 24, 24),
            "-",
            Some(UiHit::GainDown(channel)),
            false,
        );
        p.button(
            Area(area.right() - 52, y + 8, 24, 24),
            "+",
            Some(UiHit::GainUp(channel)),
            false,
        );
    }
}

fn draw_outputs_page(p: &mut Paint, snapshot: &UiSnapshot, area: Area) {
    p.fill(area, p.theme.background);
    p.text(
        Area(area.0 + 16, area.1 + 12, area.2 - 32, 18),
        p.theme.text,
        "Salidas",
        font::PX_HEAD,
        false,
    );
    for (i, (kind, label)) in [
        (UiModuleKind::Twitch, "Twitch"),
        (UiModuleKind::YouTube, "YouTube"),
    ]
    .into_iter()
    .enumerate()
    {
        let y = area.1 + 48 + i as i32 * 44;
        p.button(
            Area(area.0 + 16, y, 56, 28),
            "Cfg",
            Some(UiHit::ModuleConfig(kind)),
            false,
        );
        let toggle = Area(area.0 + 80, y, 180, 28);
        p.button(toggle, label, Some(UiHit::ModuleToggle(kind)), false);
        if snapshot.enabled_modules.contains(&kind) {
            p.fill(
                Area(toggle.0, toggle.bottom() - 2, toggle.2, 2),
                p.theme.program,
            );
        }
    }
    p.button(
        Area(area.0 + 16, area.1 + 150, 120, 28),
        "Grabar",
        Some(UiHit::Record),
        false,
    );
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
    p.fill(area, p.theme.background);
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
    p.text(
        Area(area.0 + 4, area.1 + 1, 90, 14),
        p.theme.muted,
        label,
        font::PX_META,
        false,
    );
    if let Some(Ok(bins)) = bins {
        let bar = ((area.2 - 96) / bins.len() as i32).max(1);
        let peak = bins.iter().copied().max().unwrap_or(1).max(1);
        for (i, bin) in bins.into_iter().enumerate() {
            let h = (bin * 12).div_ceil(peak) as i32;
            p.fill(
                Area(
                    area.0 + 92 + i as i32 * bar,
                    area.bottom() - 1 - h,
                    (bar - 1).max(1),
                    h,
                ),
                p.theme.audio_ok,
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

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, VecDeque};

    use liucast_ui_core::{UiCore, UiCoreEvent};

    use super::*;
    use crate::native::interaction::Interaction;
    use crate::native::interaction::Key;

    fn draw(core: &UiCore) -> RenderedUi {
        chrome::reset();
        theme::reset();
        render(&UiSnapshot::from_core(core), 960, 540).unwrap()
    }

    #[test]
    fn theme_hot_swap_changes_the_workstation_palette() {
        let core = UiCore::default();
        let obsidian = draw(&core);
        assert!(theme::select_id("warm-graphite"));
        let graphite = render(&UiSnapshot::from_core(&core), 960, 540).unwrap();
        assert_ne!(obsidian.pixels, graphite.pixels);
        assert_eq!(theme::active().id, "warm-graphite");
        assert!(theme::select_id("obsidian-studio"));
        theme::toggle_menu();
        let menu = render(&UiSnapshot::from_core(&core), 960, 540).unwrap();
        assert!(menu
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::ThemeMenu));
        assert!(menu
            .hitmap
            .regions
            .iter()
            .any(|region| matches!(region.hit, UiHit::ThemeSelect(_))));
        theme::close_menu();
        theme::reset();
    }

    #[test]
    fn scope_uses_program_not_preview_and_clears_with_program() {
        chrome::reset();
        let mut core = UiCore::offline();
        core.set_preview_frame(1, 1, 1, 1, vec![0]).unwrap();
        let idle = draw(&core);
        core.set_program_preview_frame(1, 1, 1, 1, vec![0x00ff_ffff])
            .unwrap();
        let signal = draw(&core);
        assert_ne!(idle.pixels, signal.pixels);
        let audio_ok = theme::active().audio_ok;
        assert!(signal.pixels.contains(&audio_ok));
        core.clear_program_preview(1);
        let cleared = draw(&core);
        assert!(!cleared.pixels.contains(&audio_ok) || idle.pixels == cleared.pixels);
        assert_ne!(signal.pixels, cleared.pixels);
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
        chrome::reset();
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::StudioControl(StudioControl::CycleScale))
            .unwrap();
        core.apply(UiCoreEvent::StudioControl(StudioControl::ToggleDensity))
            .unwrap();
        let rendered = render(&UiSnapshot::from_core(&core), 1440, 900).unwrap();
        assert_eq!(rendered.pixels.len(), 1440 * 900);
        let map = rendered.hitmap;
        // Physical 1:1 present, matching casual HiDPI. Host scale lives in
        // `scale::percent()` for fonts, not in a logical framebuffer upscale.
        assert_eq!(map.presentation_percent, 100);
        assert_eq!(map.window, (1440, 900));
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
        chrome::reset();
        let mut core = UiCore::default();
        let snapshot = UiSnapshot::from_core(&core);
        let rendered = try_render_ui_sized(&snapshot, WIDE_WIDTH, WIDE_HEIGHT).unwrap();
        let map = rendered.hitmap;
        assert!(map.nodal);
        assert_eq!(rendered.pixels.len(), WIDE_WIDTH * WIDE_HEIGHT);
        for tab in LibraryTab::ALL {
            assert!(map
                .regions
                .iter()
                .any(|r| r.hit == UiHit::LibraryTab(tab as u8)));
        }
        for page in Page::ALL {
            assert!(map
                .regions
                .iter()
                .any(|r| r.hit == UiHit::StudioPage(page as u8)));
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
        chrome::reset();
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
        chrome::reset();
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
    fn inspector_shows_effect_and_audio_controls_for_the_selected_node() {
        chrome::reset();
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::SelectNode(3)).unwrap();
        let effect = render(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT).unwrap();
        assert!(effect.hitmap.regions.iter().any(|region| matches!(
            region.hit,
            UiHit::InspectorRow(InspectorControl::Colorspace, _)
                | UiHit::InspectorRow(InspectorControl::Bypass, _)
        )));
        core.apply(UiCoreEvent::SelectNode(2)).unwrap();
        let audio = render(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT).unwrap();
        assert!(audio.hitmap.regions.iter().any(|region| {
            region.hit == UiHit::InspectorRow(InspectorControl::Gain, InspectorRowAction::Inc)
        }));
        assert!(audio.hitmap.regions.iter().any(|region| {
            region.hit == UiHit::InspectorRow(InspectorControl::Mute, InspectorRowAction::Toggle)
        }));
    }

    #[test]
    fn codec_menu_lists_formats_and_expand_grows_the_viewers() {
        chrome::reset();
        theme::reset();
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::PaletteAdd(NodeKind::Filter(
            FilterKind::EncoderH264,
        )))
        .unwrap();
        let node = core.preview_graph().nodes.last().unwrap().id;
        core.apply(UiCoreEvent::SelectNode(node)).unwrap();
        let closed = render(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT).unwrap();
        assert!(closed
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::CodecMenu));
        chrome::toggle_codec_menu();
        let open = render(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT).unwrap();
        assert!(open
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::CodecSelect(2)));
        let collapsed = open
            .hitmap
            .regions
            .iter()
            .find(|region| matches!(region.hit, UiHit::PanelResize { axis: 2, .. }))
            .unwrap()
            .rect
            .y;
        chrome::toggle_viewers_expanded();
        let expanded = render(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT).unwrap();
        let grown = expanded
            .hitmap
            .regions
            .iter()
            .find(|region| matches!(region.hit, UiHit::PanelResize { axis: 2, .. }))
            .unwrap()
            .rect
            .y;
        assert!(grown > collapsed + 40.0);
        let flow_h = f64::from(WIDE_HEIGHT as i32 - PAGES) - grown - 4.0;
        assert!(flow_h >= 220.0);
        let cut = expanded
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::StudioCut)
            .unwrap();
        assert!(cut.rect.x + cut.rect.width <= f64::from(WIDE_WIDTH as i32));
        assert!(cut.rect.width >= 52.0);
        chrome::reset();
    }

    #[test]
    fn expanded_flow_keeps_minimum_height_and_top_bar_fits_cut() {
        chrome::reset();
        theme::reset();
        let core = UiCore::default();
        chrome::toggle_viewers_expanded();
        let rendered = render(&UiSnapshot::from_core(&core), WIDE_WIDTH, WIDE_HEIGHT).unwrap();
        let divider = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| matches!(region.hit, UiHit::PanelResize { axis: 2, .. }))
            .unwrap()
            .rect
            .y;
        let flow_h = f64::from(WIDE_HEIGHT as i32 - PAGES) - divider - 4.0;
        assert!(flow_h >= 220.0);
        let cut = rendered
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::StudioCut)
            .unwrap();
        assert!(cut.rect.x >= 0.0);
        assert!(cut.rect.right() <= f64::from(WIDE_WIDTH as i32));
        let compact = render(&UiSnapshot::from_core(&core), MIN_WIDTH, MIN_HEIGHT).unwrap();
        let cut = compact
            .hitmap
            .regions
            .iter()
            .find(|region| region.hit == UiHit::StudioCut)
            .unwrap();
        assert!(cut.rect.right() <= f64::from(MIN_WIDTH as i32));
        chrome::reset();
    }

    #[test]
    fn dump_studio_ppm_when_requested() {
        let Ok(path) = std::env::var("LIUCAST_DUMP_UI") else {
            return;
        };
        chrome::reset();
        let core = UiCore::default();
        let write = |core: &UiCore, dest: &str| {
            let rendered = render(&UiSnapshot::from_core(core), WIDE_WIDTH, WIDE_HEIGHT).unwrap();
            let mut ppm = format!("P6\n{WIDE_WIDTH} {WIDE_HEIGHT}\n255\n").into_bytes();
            for pixel in rendered.pixels {
                ppm.push(((pixel >> 16) & 255) as u8);
                ppm.push(((pixel >> 8) & 255) as u8);
                ppm.push((pixel & 255) as u8);
            }
            std::fs::write(dest, ppm).unwrap();
        };
        write(&core, &path);
        let mut effect = UiCore::default();
        effect.apply(UiCoreEvent::SelectNode(3)).unwrap();
        write(&effect, &format!("{path}.effect.ppm"));
        let mut audio = UiCore::default();
        audio.apply(UiCoreEvent::SelectNode(2)).unwrap();
        write(&audio, &format!("{path}.audio.ppm"));
    }
}
