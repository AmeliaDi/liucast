//! Casual studio screens that sit on top of the Blood layout.
//!
//! Blood still owns the studio shell. This module draws the flows the shell
//! cannot express with the live ABI: full inspector, search, settings,
//! mixer extras, scene CRUD, first-use steps, and the error log.

use std::cell::RefCell;

use liucast_graph::NodeKind;
use liucast_ui_core::{AudioChannel, InspectorControl, InspectorControlKind, PaletteCategory};

use super::super::chrome;
use super::super::theme;
use super::super::{
    draw_text_ex, inspector_row_value, rectangle, HotRegion, InspectorRowAction, RenderedUi, UiHit,
    UiSnapshot,
};

const SETTINGS: [&str; 12] = [
    "Grabacion",
    "Destinos",
    "Claves",
    "Codificadores",
    "Audio",
    "Video",
    "Red",
    "Hardware",
    "Atajos",
    "Perfiles",
    "Tema",
    "Errores",
];

#[derive(Clone, Debug)]
struct ScreenState {
    settings_open: bool,
    settings_page: usize,
    error_log_open: bool,
    context_menu: Option<(i32, i32)>,
    preview_actual: bool,
    program_actual: bool,
    inspector_scroll: usize,
    source_scroll: usize,
    fuente_scroll: usize,
    theme_token_scroll: usize,
    first_use_step: u8,
    errors: Vec<String>,
    last_status: String,
    selected_node: Option<u64>,
    selected_scene: u64,
    modal_open: bool,
}

impl Default for ScreenState {
    fn default() -> Self {
        Self {
            settings_open: false,
            settings_page: 0,
            error_log_open: false,
            context_menu: None,
            preview_actual: false,
            program_actual: false,
            inspector_scroll: 0,
            source_scroll: 0,
            fuente_scroll: 0,
            theme_token_scroll: 0,
            first_use_step: 1,
            errors: Vec::new(),
            last_status: String::new(),
            selected_node: None,
            selected_scene: 1,
            modal_open: false,
        }
    }
}

thread_local! {
    static STATE: RefCell<ScreenState> = RefCell::new(ScreenState::default());
}

fn with_state<T>(f: impl FnOnce(&mut ScreenState) -> T) -> T {
    STATE.with(|cell| f(&mut cell.borrow_mut()))
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn reset() {
    with_state(|state| *state = ScreenState::default());
}

pub(crate) fn settings_open() -> bool {
    with_state(|state| state.settings_open)
}

pub(crate) fn error_log_open() -> bool {
    with_state(|state| state.error_log_open)
}

pub(crate) fn context_open() -> bool {
    with_state(|state| state.context_menu.is_some())
}

pub(crate) fn preview_actual() -> bool {
    with_state(|state| state.preview_actual)
}

pub(crate) fn program_actual() -> bool {
    with_state(|state| state.program_actual)
}

pub(crate) fn toggle_settings() {
    let closing = with_state(|state| {
        state.settings_open = !state.settings_open;
        state.context_menu = None;
        state.error_log_open = false;
        !state.settings_open
    });
    if closing {
        chrome::close_theme_editor();
    }
}

pub(crate) fn close_overlays() {
    with_state(|state| {
        state.settings_open = false;
        state.error_log_open = false;
        state.context_menu = None;
    });
    chrome::close_theme_editor();
}

pub(crate) fn toggle_error_log() {
    with_state(|state| {
        state.error_log_open = !state.error_log_open;
        state.settings_open = false;
        state.context_menu = None;
    });
}

pub(crate) fn open_context(x: i32, y: i32) {
    with_state(|state| {
        state.context_menu = Some((x, y));
        state.settings_open = false;
    });
}

pub(crate) fn toggle_preview_actual() {
    with_state(|state| state.preview_actual = !state.preview_actual);
}

pub(crate) fn toggle_program_actual() {
    with_state(|state| state.program_actual = !state.program_actual);
}

pub(crate) fn set_settings_page(page: usize) {
    with_state(|state| {
        state.settings_page = page.min(SETTINGS.len() - 1);
        state.settings_open = true;
    });
}

pub(crate) fn scroll_inspector(delta: i32) {
    with_state(|state| {
        if delta < 0 {
            state.inspector_scroll = state.inspector_scroll.saturating_sub((-delta) as usize);
        } else {
            state.inspector_scroll = state.inspector_scroll.saturating_add(delta as usize);
        }
    });
}

pub(crate) fn scroll_sources(delta: i32) {
    with_state(|state| {
        if delta < 0 {
            state.source_scroll = state.source_scroll.saturating_sub((-delta) as usize);
        } else {
            state.source_scroll = state.source_scroll.saturating_add(delta as usize);
        }
    });
}

pub(crate) fn scroll_fuentes(delta: i32) {
    with_state(|state| {
        if delta < 0 {
            state.fuente_scroll = state.fuente_scroll.saturating_sub((-delta) as usize);
        } else {
            state.fuente_scroll = state.fuente_scroll.saturating_add(delta as usize);
        }
    });
}

fn scroll_theme_tokens(delta: i32) {
    with_state(|state| {
        if delta < 0 {
            state.theme_token_scroll = state.theme_token_scroll.saturating_sub((-delta) as usize);
        } else {
            state.theme_token_scroll = state.theme_token_scroll.saturating_add(delta as usize);
        }
    });
}

pub(crate) fn advance_first_use() {
    with_state(|state| {
        state.first_use_step = (state.first_use_step + 1).min(5);
    });
}

pub(crate) fn note_status(status: &str) {
    with_state(|state| {
        if status.is_empty() || status == state.last_status {
            return;
        }
        state.last_status = status.to_string();
        let interesting = status.contains("NO DISPONIBLE")
            || status.contains("deshabilitado")
            || status.contains("BLOOD:")
            || status.contains("error")
            || status.contains("Error")
            || status.contains("falta")
            || status.contains("no se pudo")
            || status.contains("No se pudo");
        if interesting {
            state.errors.push(status.to_string());
            if state.errors.len() > 32 {
                state.errors.remove(0);
            }
        }
    });
}

pub(crate) fn handle_design_action(action: u32) -> bool {
    match action {
        24 => {
            close_overlays();
            false
        }
        47 => {
            toggle_preview_actual();
            true
        }
        48 => {
            toggle_program_actual();
            true
        }
        49 => {
            note_status(
                "Pantalla completa no disponible: el backend de ventana aun no expone fullscreen.",
            );
            true
        }
        53 => {
            toggle_settings();
            true
        }
        54 => {
            toggle_error_log();
            true
        }
        287 => {
            scroll_fuentes(-1);
            true
        }
        288 => {
            scroll_fuentes(1);
            true
        }
        289 => {
            scroll_theme_tokens(-1);
            true
        }
        290 => {
            scroll_theme_tokens(1);
            true
        }
        270..=281 => {
            set_settings_page((action - 270) as usize);
            true
        }
        282 => {
            advance_first_use();
            true
        }
        283 => {
            scroll_inspector(-1);
            true
        }
        284 => {
            scroll_inspector(1);
            true
        }
        285 => {
            scroll_sources(-1);
            true
        }
        286 => {
            scroll_sources(1);
            true
        }
        400 => {
            close_overlays();
            true
        }
        401 => true,
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn fill(
    ui: &mut RenderedUi,
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
) {
    rectangle(&mut ui.pixels, width, height, x, y, w, h, color);
}

#[allow(clippy::too_many_arguments)]
fn label(
    ui: &mut RenderedUi,
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    color: u32,
    text: &str,
) {
    draw_text_ex(
        &mut ui.pixels,
        width,
        height,
        x,
        y,
        13,
        false,
        color,
        text,
        x + w,
        y + 16,
    );
}

fn hit(ui: &mut RenderedUi, x: i32, y: i32, w: i32, h: i32, action: UiHit) {
    ui.hitmap.regions.push(HotRegion {
        rect: liucast_core::Rect::new(f64::from(x), f64::from(y), f64::from(w), f64::from(h)),
        hit: action,
    });
}

#[allow(clippy::too_many_arguments)]
fn button(
    ui: &mut RenderedUi,
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    fill_color: u32,
    ink: u32,
    text: &str,
    action: Option<UiHit>,
) {
    fill(ui, width, height, x, y, w, h, fill_color);
    label(
        ui,
        width,
        height,
        x + 8,
        y + (h - 13) / 2,
        w - 12,
        ink,
        text,
    );
    if let Some(action) = action {
        hit(ui, x, y, w, h, action);
    }
}

fn widget_kind_label(kind: liucast_widget::WidgetKind) -> &'static str {
    match kind {
        liucast_widget::WidgetKind::Chat => "chat",
        liucast_widget::WidgetKind::Alert => "alerta",
        liucast_widget::WidgetKind::Donation => "donacion",
        liucast_widget::WidgetKind::Metrics => "metricas",
        liucast_widget::WidgetKind::Text => "texto",
        liucast_widget::WidgetKind::Image => "imagen",
        liucast_widget::WidgetKind::Camera => "camara",
    }
}

fn ascii(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { '?' } else { ch })
        .collect()
}

fn tokens(dark: bool) -> (u32, u32, u32, u32, u32, u32, u32) {
    if dark {
        (
            0x001a_1b1e,
            0x0024_262b,
            0x002c_2f36,
            0x00f3_ede4,
            0x00b7_afa4,
            0x006b_8cff,
            0x00ff_6a5a,
        )
    } else {
        (
            0x00f4_efe6,
            0x00ff_f9f1,
            0x00ff_ffff,
            0x001c_1915,
            0x005e_574e,
            0x001f_4fd6,
            0x00d6_3b2f,
        )
    }
}

#[cfg(test)]
pub(crate) fn overlay_demo(_ui: &mut RenderedUi, _state: [u32; 8], _width: usize, _height: usize) {}

pub(crate) fn overlay_live(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    state: [u32; 8],
    width: usize,
    height: usize,
) {
    note_status(&snapshot.status);
    with_state(|state_ui| {
        state_ui.selected_node = snapshot.selected_node;
        state_ui.selected_scene = snapshot.active_scene;
        state_ui.modal_open = state[4] != 0;
    });
    ui.hitmap.inspector_node = snapshot.selected_node;
    ui.hitmap.selected_nodes = snapshot.selected_nodes.clone();
    if let Some(inspector) = &snapshot.node_inspector {
        ui.hitmap.inspector_steps = inspector
            .rows
            .iter()
            .copied()
            .filter(|control| control.kind() == InspectorControlKind::Step)
            .map(|control| (control, chrome::step_value(&inspector.params, control)))
            .collect();
        ui.hitmap.inspector_codec = Some(inspector.params.codec);
    }
    let left = state[0] as i32;
    let right = state[1] as i32;
    let monitors = state[2] as i32;
    let top = 56 + monitors;
    let bottom = height as i32 - 108;
    ui.hitmap.graph_panel = liucast_core::Rect::new(
        f64::from(left + 12),
        f64::from(top + 84),
        f64::from((width as i32 - left - right - 24).max(8)),
        f64::from((bottom - top - 92).max(8)),
    );
    ui.hitmap.graph_zoom_percent = state[5] as u16;
    ui.hitmap.graph_pan_x = state[6] as i32;
    ui.hitmap.nodal = false;

    if state[4] != 0 {
        if state[4] == 4 {
            draw_first_use(ui, snapshot, width, height, state[7] & 1 != 0);
        }
        return;
    }

    let dark = state[7] & 1 != 0;
    draw_monitor_tools(ui, snapshot, state, width, height, dark);
    draw_source_chrome(ui, snapshot, state, width, height, dark);
    draw_scene_tools(ui, snapshot, state, width, height, dark);
    draw_fuentes_list(ui, snapshot, state, width, height, dark);
    draw_source_tools(ui, snapshot, state, width, height, dark);
    draw_inspector_rows(ui, snapshot, state, width, height, dark);
    draw_mixer_extras(ui, snapshot, width, height, dark);
    draw_status_tools(ui, snapshot, width, height, dark);
    draw_search(ui, snapshot, width, height, dark);
    draw_settings(ui, snapshot, width, height, dark);
    draw_error_log(ui, width, height, dark);
    draw_context(ui, snapshot, width, height, dark);
    draw_first_use_banner(ui, snapshot, width, height, dark);
}

fn draw_monitor_tools(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    _state: [u32; 8],
    width: usize,
    height: usize,
    dark: bool,
) {
    let (_bg, _raised, card, ink, muted, accent, program) = tokens(dark);
    let mw = ((width as i32) - 128 - 40) / 2;
    let preview_x = 12;
    let program_x = width as i32 - mw - 12;
    let y = 62;
    button(
        ui,
        width,
        height,
        preview_x + mw - 168,
        y,
        72,
        20,
        if preview_actual() { accent } else { card },
        if preview_actual() { 0x00ff_ffff } else { ink },
        if preview_actual() { "Ajuste" } else { "100%" },
        Some(UiHit::Design(47)),
    );
    button(
        ui,
        width,
        height,
        program_x + mw - 168,
        y,
        72,
        20,
        if program_actual() { program } else { card },
        if program_actual() { 0x00ff_ffff } else { ink },
        if program_actual() { "Ajuste" } else { "100%" },
        Some(UiHit::Design(48)),
    );
    button(
        ui,
        width,
        height,
        preview_x + mw - 92,
        y,
        80,
        20,
        card,
        muted,
        "Pantalla",
        Some(UiHit::Design(49)),
    );
    let crop_ok = snapshot.node_inspector.as_ref().is_some_and(|inspector| {
        inspector.rows.iter().any(|row| {
            matches!(
                row,
                InspectorControl::CropLeft
                    | InspectorControl::CropRight
                    | InspectorControl::CropTop
                    | InspectorControl::CropBottom
                    | InspectorControl::Crop
            )
        })
    });
    if crop_ok {
        button(
            ui,
            width,
            height,
            program_x + 84,
            y,
            96,
            22,
            card,
            ink,
            "Recorte+",
            snapshot.selected_node.map(|_node| {
                UiHit::InspectorRow(InspectorControl::CropLeft, InspectorRowAction::Inc)
            }),
        );
        let _ = node_for_crop(snapshot);
    } else {
        let _ = (program_x, muted);
    }
}

fn node_for_crop(snapshot: &UiSnapshot) -> Option<u64> {
    snapshot.selected_node
}

type MonitorWell = (i32, i32, i32, i32);

fn monitor_wells(width: usize, monitors: i32) -> (MonitorWell, MonitorWell) {
    let mw = ((width as i32) - 128 - 40) / 2;
    let preview = (20, 86, mw - 16, monitors - 46);
    let program = (width as i32 - mw - 12 + 8, 86, mw - 16, monitors - 46);
    (preview, program)
}

fn canvas_spec(snapshot: &UiSnapshot) -> Option<(u32, u32)> {
    snapshot
        .canvases
        .iter()
        .find(|canvas| canvas.id == snapshot.active_canvas)
        .map(|canvas| (canvas.width, canvas.height))
}

fn draw_source_chrome(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    state: [u32; 8],
    width: usize,
    height: usize,
    dark: bool,
) {
    let (_bg, _raised, card, ink, muted, accent, program) = tokens(dark);
    let ((px, py, pw, ph), (gx, gy, gw, gh)) = monitor_wells(width, state[2] as i32);
    let Some((cw, ch)) = canvas_spec(snapshot) else {
        ui.hitmap.preview_video = liucast_core::Rect::default();
        ui.hitmap.program_video = liucast_core::Rect::default();
        return;
    };
    let preview = super::super::fit_canvas(
        cw,
        ch,
        liucast_core::Rect::new(f64::from(px), f64::from(py), f64::from(pw), f64::from(ph)),
    );
    let program_video = super::super::fit_canvas(
        cw,
        ch,
        liucast_core::Rect::new(f64::from(gx), f64::from(gy), f64::from(gw), f64::from(gh)),
    );
    ui.hitmap.preview_video = preview;
    ui.hitmap.program_video = program_video;
    ui.hitmap.canvas_size = (cw, ch);
    if snapshot.layout.widgets.is_empty() {
        return;
    }
    for video in [preview, program_video] {
        if video.width < 8.0 || video.height < 8.0 {
            continue;
        }
        for widget in &snapshot.layout.widgets {
            let Some(placement) = widget.placement(snapshot.active_canvas) else {
                continue;
            };
            if !placement.visible {
                continue;
            }
            let x = video.x + placement.rect.x * video.width;
            let y = video.y + placement.rect.y * video.height;
            let w = (placement.rect.width * video.width).max(8.0);
            let h = (placement.rect.height * video.height).max(8.0);
            let selected = snapshot.selected_widget == Some(widget.id);
            let color = if selected { accent } else { program };
            outline_rect(
                ui, width, height, x as i32, y as i32, w as i32, h as i32, color,
            );
            label(
                ui,
                width,
                height,
                x as i32 + 4,
                y as i32 + 2,
                (w as i32 - 40).max(8),
                ink,
                widget_kind_label(widget.kind),
            );
            if placement.locked {
                label(
                    ui,
                    width,
                    height,
                    x as i32 + 4,
                    y as i32 + 16,
                    (w as i32 - 8).max(8),
                    muted,
                    "bloqueado",
                );
                continue;
            }
            hit(
                ui,
                x as i32,
                y as i32,
                w as i32,
                h as i32,
                UiHit::SourceMove(widget.id),
            );
            let hx = (x + w - 12.0) as i32;
            let hy = (y + h - 12.0) as i32;
            fill(ui, width, height, hx, hy, 12, 12, card);
            hit(ui, hx, hy, 12, 12, UiHit::SourceResize(widget.id));
            button(
                ui,
                width,
                height,
                (x + w - 28.0) as i32,
                y as i32,
                24,
                18,
                card,
                ink,
                "O",
                Some(UiHit::SourceHide(widget.id)),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn outline_rect(
    ui: &mut RenderedUi,
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
) {
    fill(ui, width, height, x, y, w, 2, color);
    fill(ui, width, height, x, y + h - 2, w, 2, color);
    fill(ui, width, height, x, y, 2, h, color);
    fill(ui, width, height, x + w - 2, y, 2, h, color);
}

fn draw_fuentes_list(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    state: [u32; 8],
    width: usize,
    height: usize,
    dark: bool,
) {
    let (_bg, raised, card, ink, muted, accent, _program) = tokens(dark);
    let top = 56 + state[2] as i32;
    let bottom = height as i32 - 108;
    let left = state[0] as i32;
    let list_top = top + 188;
    let list_bottom = bottom - 86;
    fill(
        ui,
        width,
        height,
        12,
        list_top,
        left - 28,
        (list_bottom - list_top).max(8),
        raised,
    );
    let nodes = &snapshot.graph.nodes;
    if nodes.is_empty() {
        label(
            ui,
            width,
            height,
            16,
            list_top + 8,
            left - 36,
            muted,
            "Sin fuentes. Usa Anadir o Buscar.",
        );
        return;
    }
    let row_h = 28;
    let visible = ((list_bottom - list_top - 24) / row_h).max(1) as usize;
    let start = with_state(|s| s.fuente_scroll).min(nodes.len().saturating_sub(1));
    if nodes.len() > visible {
        button(
            ui,
            width,
            height,
            left - 80,
            list_top,
            28,
            22,
            card,
            ink,
            "^",
            Some(UiHit::Design(287)),
        );
        button(
            ui,
            width,
            height,
            left - 48,
            list_top,
            28,
            22,
            card,
            ink,
            "v",
            Some(UiHit::Design(288)),
        );
    }
    for (index, node) in nodes.iter().skip(start).take(visible).enumerate() {
        let y = list_top + 22 + index as i32 * row_h;
        if y + row_h > list_bottom {
            break;
        }
        let selected = snapshot.selected_node == Some(node.id);
        button(
            ui,
            width,
            height,
            16,
            y,
            left - 36,
            24,
            if selected { accent } else { card },
            if selected { 0x00ff_ffff } else { ink },
            &ascii(&node.title),
            Some(UiHit::SelectListedNode(node.id)),
        );
    }
}

fn draw_scene_tools(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    state: [u32; 8],
    width: usize,
    height: usize,
    dark: bool,
) {
    let (_bg, _raised, card, ink, muted, accent, _program) = tokens(dark);
    let top = 56 + state[2] as i32;
    let left = state[0] as i32;
    if let Some((_, text)) = &snapshot.scene_rename {
        fill(ui, width, height, 16, top + 78, left - 32, 28, card);
        label(
            ui,
            width,
            height,
            20,
            top + 84,
            left - 40,
            ink,
            &format!("{}_", ascii(text)),
        );
    }
    let _ = (accent, muted, snapshot.active_scene);
}

fn draw_source_tools(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    state: [u32; 8],
    width: usize,
    height: usize,
    dark: bool,
) {
    let (_bg, raised, card, ink, muted, _accent, _program) = tokens(dark);
    let _top = 56 + state[2] as i32;
    let bottom = height as i32 - 108;
    let left = state[0] as i32;
    let widgets = &snapshot.layout.widgets;
    let start = with_state(|s| s.source_scroll).min(widgets.len().saturating_sub(1));
    let mut y = bottom - 80;
    fill(ui, width, height, 12, y - 18, left - 28, 16, raised);
    label(
        ui,
        width,
        height,
        16,
        y - 16,
        left - 36,
        muted,
        if widgets.is_empty() {
            "Capas: no hay widgets en el lienzo."
        } else {
            "Capas del lienzo"
        },
    );
    for widget in widgets.iter().skip(start).take(1) {
        if y + 28 >= bottom - 50 {
            break;
        }
        let placement = widget.placement(snapshot.active_canvas);
        let visible = placement.map(|item| item.visible).unwrap_or(widget.enabled);
        let locked = placement.map(|item| item.locked).unwrap_or(false);
        fill(ui, width, height, 16, y, left - 32, 32, card);
        label(
            ui,
            width,
            height,
            20,
            y + 8,
            left - 140,
            ink,
            &ascii(&format!(
                "{} {}",
                widget_kind_label(widget.kind),
                if visible { "" } else { "(oculta)" }
            )),
        );
        button(
            ui,
            width,
            height,
            left - 112,
            y + 2,
            28,
            28,
            card,
            ink,
            if visible { "O" } else { "V" },
            Some(UiHit::Design(500 + (widget.id.min(40) as u32))),
        );
        button(
            ui,
            width,
            height,
            left - 80,
            y + 2,
            28,
            28,
            card,
            ink,
            if locked { "L" } else { "U" },
            Some(UiHit::Design(550 + (widget.id.min(40) as u32))),
        );
        button(
            ui,
            width,
            height,
            left - 48,
            y + 2,
            24,
            28,
            card,
            ink,
            "^",
            Some(UiHit::Design(600 + (widget.id.min(40) as u32))),
        );
        y += 36;
    }
    if widgets.len() > 3 {
        button(
            ui,
            width,
            height,
            16,
            bottom - 84,
            36,
            28,
            card,
            ink,
            "<",
            Some(UiHit::Design(285)),
        );
        button(
            ui,
            width,
            height,
            56,
            bottom - 84,
            36,
            28,
            card,
            ink,
            ">",
            Some(UiHit::Design(286)),
        );
    }
}

pub(crate) fn layer_event(action: u32) -> Option<crate::UiEvent> {
    match action {
        500..=540 => Some(crate::UiEvent::LayerToggleVisible(u64::from(action - 500))),
        550..=590 => Some(crate::UiEvent::LayerToggleLock(u64::from(action - 550))),
        600..=640 => Some(crate::UiEvent::LayerUp(u64::from(action - 600))),
        650..=690 => Some(crate::UiEvent::LayerDown(u64::from(action - 650))),
        _ => None,
    }
}

fn draw_inspector_rows(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    state: [u32; 8],
    width: usize,
    height: usize,
    dark: bool,
) {
    let (_bg, raised, card, ink, muted, accent, _program) = tokens(dark);
    let top = 56 + state[2] as i32;
    let bottom = height as i32 - 108;
    let rx = width as i32 - state[1] as i32;
    let panel_w = state[1] as i32 - 20;
    fill(
        ui,
        width,
        height,
        rx + 8,
        top + 150,
        panel_w,
        (bottom - top - 162).max(8),
        raised,
    );
    let Some(inspector) = &snapshot.node_inspector else {
        label(
            ui,
            width,
            height,
            rx + 16,
            top + 160,
            panel_w - 16,
            muted,
            "Elige un nodo para ver recorte, mezcla, widget o salida.",
        );
        return;
    };
    label(
        ui,
        width,
        height,
        rx + 16,
        top + 154,
        panel_w - 16,
        ink,
        &ascii(&inspector.title),
    );
    let scroll = with_state(|s| s.inspector_scroll);
    let row_h = 28;
    let visible = ((bottom - top - 200) / row_h).max(1) as usize;
    button(
        ui,
        width,
        height,
        rx + panel_w - 72,
        top + 150,
        28,
        22,
        card,
        ink,
        "^",
        Some(UiHit::Design(283)),
    );
    button(
        ui,
        width,
        height,
        rx + panel_w - 40,
        top + 150,
        28,
        22,
        card,
        ink,
        "v",
        Some(UiHit::Design(284)),
    );
    for (index, &control) in inspector.rows.iter().skip(scroll).take(visible).enumerate() {
        let y = top + 176 + index as i32 * row_h;
        if y + row_h > bottom - 16 {
            break;
        }
        label(
            ui,
            width,
            height,
            rx + 16,
            y + 6,
            panel_w / 2 - 8,
            muted,
            control.label_es(),
        );
        let value = if control == InspectorControl::LutCompare {
            "A/B no impl.".into()
        } else if control == InspectorControl::Bypass {
            snapshot
                .graph
                .node(inspector.node)
                .map(|node| if node.bypass { "SI" } else { "NO" })
                .unwrap_or("NO")
                .into()
        } else {
            ascii(&inspector_row_value(&inspector.params, control))
        };
        let disabled = control == InspectorControl::LutCompare;
        match control.kind() {
            InspectorControlKind::Step => {
                button(
                    ui,
                    width,
                    height,
                    rx + panel_w / 2,
                    y,
                    28,
                    24,
                    card,
                    ink,
                    "-",
                    (!disabled).then_some(UiHit::InspectorRow(control, InspectorRowAction::Dec)),
                );
                label(
                    ui,
                    width,
                    height,
                    rx + panel_w / 2 + 32,
                    y + 6,
                    48,
                    ink,
                    &value,
                );
                button(
                    ui,
                    width,
                    height,
                    rx + panel_w - 36,
                    y,
                    28,
                    24,
                    card,
                    ink,
                    "+",
                    (!disabled).then_some(UiHit::InspectorRow(control, InspectorRowAction::Inc)),
                );
            }
            InspectorControlKind::Toggle => {
                button(
                    ui,
                    width,
                    height,
                    rx + panel_w / 2,
                    y,
                    panel_w / 2 - 12,
                    24,
                    if disabled { 0x00e7_dfd2 } else { card },
                    if disabled { muted } else { ink },
                    &value,
                    (!disabled).then_some(UiHit::InspectorRow(control, InspectorRowAction::Toggle)),
                );
            }
            InspectorControlKind::Cycle
            | InspectorControlKind::Text
            | InspectorControlKind::Trigger => {
                let action = match control.kind() {
                    InspectorControlKind::Cycle => InspectorRowAction::Cycle,
                    InspectorControlKind::Text => InspectorRowAction::Focus,
                    _ => InspectorRowAction::Trigger,
                };
                button(
                    ui,
                    width,
                    height,
                    rx + panel_w / 2,
                    y,
                    panel_w / 2 - 12,
                    24,
                    card,
                    ink,
                    if value.is_empty() { "Editar" } else { &value },
                    Some(UiHit::InspectorRow(control, action)),
                );
            }
        }
        let _ = accent;
    }
}

fn draw_mixer_extras(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    width: usize,
    height: usize,
    dark: bool,
) {
    let (_bg, _raised, card, ink, muted, accent, _program) = tokens(dark);
    let bottom = height as i32 - 108;
    button(
        ui,
        width,
        height,
        180,
        bottom + 32,
        72,
        28,
        card,
        ink,
        if snapshot.system_muted {
            "Silencio"
        } else {
            "Sistema"
        },
        Some(UiHit::MuteSystem),
    );
    button(
        ui,
        width,
        height,
        256,
        bottom + 32,
        28,
        28,
        card,
        ink,
        "-",
        Some(UiHit::GainDown(AudioChannel::System)),
    );
    button(
        ui,
        width,
        height,
        288,
        bottom + 32,
        28,
        28,
        card,
        ink,
        "+",
        Some(UiHit::GainUp(AudioChannel::System)),
    );
    let meter = (snapshot.system_level.clamp(0.0, 1.0) * 130.0) as i32;
    fill(ui, width, height, 170, bottom + 64, 130, 8, 0x00e7_dfd2);
    if !snapshot.system_muted {
        fill(ui, width, height, 170, bottom + 64, meter.max(0), 8, accent);
    }
    button(
        ui,
        width,
        height,
        20,
        bottom + 4,
        28,
        24,
        card,
        ink,
        if snapshot.mic_solo { "S*" } else { "S" },
        Some(UiHit::Solo(AudioChannel::Mic)),
    );
    button(
        ui,
        width,
        height,
        170,
        bottom + 4,
        28,
        24,
        card,
        ink,
        if snapshot.system_solo { "S*" } else { "S" },
        Some(UiHit::Solo(AudioChannel::System)),
    );
    button(
        ui,
        width,
        height,
        320,
        bottom + 4,
        28,
        24,
        card,
        ink,
        if snapshot.master_solo { "S*" } else { "S" },
        Some(UiHit::Solo(AudioChannel::Master)),
    );
    label(
        ui,
        width,
        height,
        500,
        bottom + 8,
        (width as i32 - 800).max(80),
        muted,
        "Filtros: elige un nodo de audio (puerta, limitador, ducking).",
    );
}

fn draw_status_tools(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    width: usize,
    height: usize,
    dark: bool,
) {
    let (_bg, _raised, card, ink, muted, _accent, program) = tokens(dark);
    button(
        ui,
        width,
        height,
        360,
        height as i32 - 26,
        88,
        22,
        card,
        ink,
        "Errores",
        Some(UiHit::Design(54)),
    );
    if snapshot.status.contains("FADE") || snapshot.status.contains("EMITIR") {
        label(
            ui,
            width,
            height,
            456,
            height as i32 - 24,
            width as i32 - 480,
            program,
            &ascii(&snapshot.status),
        );
    } else {
        let _ = muted;
    }
}

fn draw_search(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    width: usize,
    height: usize,
    dark: bool,
) {
    if !snapshot.palette_open {
        return;
    }
    let (_bg, raised, card, ink, muted, accent, _program) = tokens(dark);
    let w = 360;
    let h = 320;
    let x = (width as i32 - w) / 2;
    let y = (height as i32 - h) / 2;
    fill(
        ui,
        width,
        height,
        0,
        0,
        width as i32,
        height as i32,
        0x0066_5a4c,
    );
    hit(ui, 0, 0, width as i32, height as i32, UiHit::Design(401));
    fill(ui, width, height, x, y, w, h, raised);
    label(
        ui,
        width,
        height,
        x + 16,
        y + 12,
        w - 32,
        accent,
        "Buscar nodo",
    );
    let query = if snapshot.palette_query.is_empty() {
        "Escribe para filtrar".into()
    } else {
        ascii(&snapshot.palette_query)
    };
    label(ui, width, height, x + 16, y + 36, w - 32, ink, &query);
    for (i, category) in PaletteCategory::ALL.into_iter().enumerate() {
        button(
            ui,
            width,
            height,
            x + 16 + i as i32 * 84,
            y + 60,
            80,
            28,
            if snapshot.palette_category == category {
                accent
            } else {
                card
            },
            if snapshot.palette_category == category {
                0x00ff_ffff
            } else {
                ink
            },
            category.label_es(),
            Some(UiHit::GraphPaletteCategory(category)),
        );
    }
    let kinds: Vec<NodeKind> = if snapshot.palette_results.is_empty() {
        snapshot.palette_category.kinds()
    } else {
        snapshot.palette_results.clone()
    };
    if kinds.is_empty() {
        label(
            ui,
            width,
            height,
            x + 16,
            y + 100,
            w - 32,
            muted,
            "Sin resultados para esa busqueda.",
        );
    }
    for (i, kind) in kinds.iter().take(6).enumerate() {
        button(
            ui,
            width,
            height,
            x + 16,
            y + 100 + i as i32 * 32,
            w - 32,
            28,
            card,
            ink,
            kind.label_es(),
            Some(UiHit::GraphPaletteAdd(*kind)),
        );
    }
    button(
        ui,
        width,
        height,
        x + 16,
        y + h - 44,
        w - 32,
        32,
        accent,
        0x00ff_ffff,
        "Cerrar",
        Some(UiHit::GraphSearch),
    );
}

fn draw_settings(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    width: usize,
    height: usize,
    dark: bool,
) {
    if !settings_open() {
        return;
    }
    let (_bg, raised, card, ink, muted, accent, program) = tokens(dark);
    fill(
        ui,
        width,
        height,
        0,
        0,
        width as i32,
        height as i32,
        0x0066_5a4c,
    );
    hit(ui, 0, 0, width as i32, height as i32, UiHit::Design(401));
    let x = 40;
    let y = 40;
    let w = width as i32 - 80;
    let h = height as i32 - 80;
    fill(ui, width, height, x, y, w, h, raised);
    label(ui, width, height, x + 16, y + 12, 200, accent, "Ajustes");
    button(
        ui,
        width,
        height,
        x + w - 100,
        y + 8,
        84,
        28,
        card,
        ink,
        "Cerrar",
        Some(UiHit::Design(24)),
    );
    for (i, name) in SETTINGS.iter().enumerate() {
        let col = i % 6;
        let row = i / 6;
        button(
            ui,
            width,
            height,
            x + 16 + col as i32 * 120,
            y + 48 + row as i32 * 32,
            112,
            28,
            if with_state(|s| s.settings_page) == i {
                accent
            } else {
                card
            },
            if with_state(|s| s.settings_page) == i {
                0x00ff_ffff
            } else {
                ink
            },
            name,
            Some(UiHit::Design(270 + i as u32)),
        );
    }
    let body_y = y + 120;
    let page = with_state(|s| s.settings_page);
    match page {
        0 => {
            label(
                ui,
                width,
                height,
                x + 16,
                body_y,
                w - 32,
                ink,
                &format!(
                    "Grabacion: {} | bytes {} | fps {}",
                    if snapshot.recording {
                        "ACTIVA"
                    } else {
                        "parada"
                    },
                    snapshot.bytes_written,
                    snapshot.recording_metrics.fps
                ),
            );
            button(
                ui,
                width,
                height,
                x + 16,
                body_y + 28,
                120,
                32,
                program,
                0x00ff_ffff,
                if snapshot.recording {
                    "Detener"
                } else {
                    "Grabar"
                },
                Some(UiHit::Design(3)),
            );
            label(
                ui,
                width,
                height,
                x + 16,
                body_y + 72,
                w - 32,
                muted,
                "Dual 9:16: solo existe en CLI record-live --dual-output.",
            );
        }
        1 => {
            for (i, kind) in [
                liucast_ui_core::UiModuleKind::Twitch,
                liucast_ui_core::UiModuleKind::YouTube,
            ]
            .into_iter()
            .enumerate()
            {
                let enabled = snapshot.enabled_modules.contains(&kind);
                button(
                    ui,
                    width,
                    height,
                    x + 16,
                    body_y + i as i32 * 40,
                    200,
                    32,
                    card,
                    ink,
                    &format!("{} {}", kind.name(), if enabled { "ON" } else { "OFF" }),
                    Some(UiHit::ModuleToggle(kind)),
                );
                button(
                    ui,
                    width,
                    height,
                    x + 228,
                    body_y + i as i32 * 40,
                    80,
                    32,
                    card,
                    ink,
                    "Cfg",
                    Some(UiHit::ModuleConfig(kind)),
                );
            }
            label(
                ui,
                width,
                height,
                x + 16,
                body_y + 96,
                w - 32,
                muted,
                "EMITIR sigue bloqueado: falta validar el puente RTMPS local.",
            );
            label(
                ui,
                width,
                height,
                x + 16,
                body_y + 120,
                w - 32,
                muted,
                "TikTok, SRT y WHIP: el motor los tiene; esta pantalla no emite.",
            );
        }
        2 => {
            button(
                ui,
                width,
                height,
                x + 16,
                body_y,
                140,
                32,
                card,
                ink,
                "Entrar",
                Some(UiHit::Design(20)),
            );
            button(
                ui,
                width,
                height,
                x + 168,
                body_y,
                140,
                32,
                card,
                ink,
                "Claves",
                Some(UiHit::Design(21)),
            );
            label(
                ui,
                width,
                height,
                x + 16,
                body_y + 48,
                w - 32,
                muted,
                "Las claves se guardan en local y no se muestran enteras.",
            );
        }
        3 => {
            label(
                ui,
                width,
                height,
                x + 16,
                body_y,
                w - 32,
                ink,
                "Elige un nodo de salida o H.264 en el grafo. HEVC sigue en CONTRATO.",
            );
            if let Some(inspector) = &snapshot.node_inspector {
                label(
                    ui,
                    width,
                    height,
                    x + 16,
                    body_y + 28,
                    w - 32,
                    ink,
                    &ascii(&format!(
                        "Nodo {} | codec {} | {} kbps",
                        inspector.title, inspector.params.codec, inspector.params.bitrate_kbps
                    )),
                );
            }
        }
        4 => {
            label(
                ui,
                width,
                height,
                x + 16,
                body_y,
                w - 32,
                ink,
                &format!(
                    "MIC {:.0}% SYS {:.0}% MASTER {:.0}%",
                    snapshot.mic_level * 100.0,
                    snapshot.system_level * 100.0,
                    snapshot.master_level * 100.0
                ),
            );
            label(
                ui,
                width,
                height,
                x + 16,
                body_y + 28,
                w - 32,
                muted,
                "Puerta, limitador y ducking: selecciona el nodo de audio y usa el inspector.",
            );
        }
        5 => {
            button(
                ui,
                width,
                height,
                x + 16,
                body_y,
                80,
                32,
                card,
                ink,
                "16:9",
                Some(UiHit::Canvas(1)),
            );
            button(
                ui,
                width,
                height,
                x + 108,
                body_y,
                80,
                32,
                card,
                ink,
                "9:16",
                Some(UiHit::Canvas(2)),
            );
            label(
                ui,
                width,
                height,
                x + 16,
                body_y + 48,
                w - 32,
                muted,
                "Captura: Wayland portal, PipeWire, DRM/KMS o sintetica desde Buscar.",
            );
        }
        6 => {
            label(
                ui,
                width,
                height,
                x + 16,
                body_y,
                w - 32,
                ink,
                &format!(
                    "Twitch listo: {} | YouTube listo: {}",
                    snapshot.design_oauth.twitch_ready, snapshot.design_oauth.youtube_ready
                ),
            );
            for (i, (kind, draft)) in snapshot.output_drafts.iter().enumerate() {
                label(
                    ui,
                    width,
                    height,
                    x + 16,
                    body_y + 28 + i as i32 * 20,
                    w - 32,
                    muted,
                    &ascii(&format!(
                        "{} {} kbps {}",
                        kind.name(),
                        draft.bitrate_kbps,
                        draft.ingest
                    )),
                );
            }
        }
        7 => {
            label(
                ui,
                width,
                height,
                x + 16,
                body_y,
                w - 32,
                ink,
                &ascii(&snapshot.hardware_status),
            );
            label(
                ui,
                width,
                height,
                x + 16,
                body_y + 24,
                w - 32,
                muted,
                &format!(
                    "CPU {:?} | VRAM {:?} / {:?} | ENC {}",
                    snapshot.cpu_load_percent,
                    snapshot.vram_used_bytes,
                    snapshot.vram_total_bytes,
                    snapshot.encoder_backend.as_deref().unwrap_or("--")
                ),
            );
        }
        8 => {
            let lines = [
                "F1 Ayuda  F2 Entrar  F3 Claves  F4 LUT  F5 Grabar  F6 Cortar",
                "Tab/Ctrl+F Buscar  Ctrl+Z/Y Deshacer  Ctrl+S Guardar  B Bypass",
                "Supr borra  Esc cierra  +/- zoom  H/L paneo",
                "Reasignar atajos: el motor no guarda un mapa editable.",
            ];
            for (i, line) in lines.iter().enumerate() {
                label(
                    ui,
                    width,
                    height,
                    x + 16,
                    body_y + i as i32 * 22,
                    w - 32,
                    if i == 3 { muted } else { ink },
                    line,
                );
            }
        }
        9 => {
            button(
                ui,
                width,
                height,
                x + 16,
                body_y,
                160,
                32,
                accent,
                0x00ff_ffff,
                "Guardar perfil",
                Some(UiHit::SaveLayout),
            );
            label(
                ui,
                width,
                height,
                x + 16,
                body_y + 48,
                w - 32,
                muted,
                "Selector de perfiles: usa --workspace NOMBRE al abrir. No hay lista en el motor UI.",
            );
            button(
                ui,
                width,
                height,
                x + 16,
                body_y + 80,
                200,
                32,
                card,
                ink,
                "Preset de grafo",
                Some(UiHit::Design(95)),
            );
        }
        10 => {
            theme::editor_begin();
            if !chrome::snapshot().theme_editor_open {
                chrome::open_theme_editor();
            }
            let catalog = theme::catalog();
            for (i, (id, name)) in catalog.iter().enumerate().take(6) {
                button(
                    ui,
                    width,
                    height,
                    x + 16,
                    body_y + i as i32 * 32,
                    200,
                    28,
                    card,
                    ink,
                    name,
                    Some(UiHit::ThemeSelect(i as u8)),
                );
                let _ = id;
            }
            button(
                ui,
                width,
                height,
                x + 228,
                body_y,
                140,
                32,
                accent,
                0x00ff_ffff,
                "Guardar .lct",
                Some(UiHit::ThemeSave),
            );
            button(
                ui,
                width,
                height,
                x + 376,
                body_y,
                120,
                32,
                card,
                ink,
                "Aplicar",
                Some(UiHit::ThemeApply),
            );
            button(
                ui,
                width,
                height,
                x + 504,
                body_y,
                120,
                32,
                card,
                ink,
                "Cancelar",
                Some(UiHit::ThemeCancel),
            );
            let active = theme::active();
            label(
                ui,
                width,
                height,
                x + 228,
                body_y + 40,
                w - 260,
                ink,
                &format!("Activo: {}", active.name),
            );
            let names = theme::editor_tokens();
            let token_scroll =
                with_state(|s| s.theme_token_scroll).min(names.len().saturating_sub(1));
            let visible_tokens = 8usize;
            button(
                ui,
                width,
                height,
                x + 228,
                body_y + 64,
                28,
                22,
                card,
                ink,
                "^",
                Some(UiHit::Design(289)),
            );
            button(
                ui,
                width,
                height,
                x + 260,
                body_y + 64,
                28,
                22,
                card,
                ink,
                "v",
                Some(UiHit::Design(290)),
            );
            let selected = chrome::snapshot().theme_editor_token;
            for (row, name) in names
                .iter()
                .skip(token_scroll)
                .take(visible_tokens)
                .enumerate()
            {
                let index = token_scroll + row;
                let row_y = body_y + 92 + row as i32 * 28;
                let color = token_color(name);
                button(
                    ui,
                    width,
                    height,
                    x + 228,
                    row_y,
                    140,
                    24,
                    if selected.as_deref() == Some(*name) {
                        accent
                    } else {
                        card
                    },
                    if selected.as_deref() == Some(*name) {
                        0x00ff_ffff
                    } else {
                        ink
                    },
                    name,
                    Some(UiHit::ThemeToken(index as u8)),
                );
                fill(ui, width, height, x + 372, row_y + 2, 20, 20, color);
            }
            if let Some(name) = selected.as_deref() {
                let color = token_color(name);
                let channels = [
                    ("R", ((color >> 16) & 0xff) as i32, 0u8),
                    ("G", ((color >> 8) & 0xff) as i32, 1u8),
                    ("B", (color & 0xff) as i32, 2u8),
                ];
                let token_index = names.iter().position(|item| *item == name).unwrap_or(0) as u8;
                for (i, (label_ch, value, channel)) in channels.into_iter().enumerate() {
                    let sy = body_y + 92 + i as i32 * 36;
                    label(ui, width, height, x + 410, sy + 4, 16, ink, label_ch);
                    let track_x = x + 430;
                    let track_w = (w - 470).clamp(80, 280);
                    fill(ui, width, height, track_x, sy + 10, track_w, 8, 0x00e7_dfd2);
                    fill(
                        ui,
                        width,
                        height,
                        track_x,
                        sy + 10,
                        (value * track_w) / 255,
                        8,
                        accent,
                    );
                    hit(
                        ui,
                        track_x,
                        sy,
                        track_w,
                        28,
                        UiHit::ThemeSlider {
                            token: token_index,
                            channel,
                        },
                    );
                    label(
                        ui,
                        width,
                        height,
                        track_x + track_w + 8,
                        sy + 4,
                        36,
                        muted,
                        &value.to_string(),
                    );
                }
                let hex = chrome::snapshot().theme_editor_hex;
                label(
                    ui,
                    width,
                    height,
                    x + 410,
                    body_y + 208,
                    w - 450,
                    ink,
                    &format!("Hex {hex}  escribe #RRGGBB"),
                );
            } else {
                label(
                    ui,
                    width,
                    height,
                    x + 410,
                    body_y + 96,
                    w - 450,
                    muted,
                    "Elige un token para editar R, G y B.",
                );
            }
        }
        _ => {
            let errors = with_state(|s| s.errors.clone());
            if errors.is_empty() {
                label(
                    ui,
                    width,
                    height,
                    x + 16,
                    body_y,
                    w - 32,
                    muted,
                    "No hay errores recientes.",
                );
            }
            for (i, error) in errors.iter().rev().take(8).enumerate() {
                label(
                    ui,
                    width,
                    height,
                    x + 16,
                    body_y + i as i32 * 20,
                    w - 32,
                    program,
                    &ascii(error),
                );
            }
        }
    }
}

fn token_color(name: &str) -> u32 {
    theme::editor_draft()
        .and_then(|draft| draft.color_named(name))
        .or_else(|| theme::editor_get(name))
        .unwrap_or(0)
}

pub(crate) fn apply_theme_slider(token: u8, channel: u8, x: i32, track_x: i32, track_w: i32) {
    let names = theme::editor_tokens();
    let Some(name) = names.get(token as usize).copied() else {
        return;
    };
    theme::editor_begin();
    chrome::select_theme_token(name);
    let color = token_color(name);
    let span = track_w.max(1);
    let value = (((x - track_x).clamp(0, span) * 255) / span) as u32;
    let shift = match channel {
        0 => 16,
        1 => 8,
        _ => 0,
    };
    let next = (color & !(0xff << shift)) | (value << shift);
    if theme::editor_set(name, next).is_ok() {
        theme::apply_draft();
        chrome::select_theme_token(name);
    }
}

fn draw_error_log(ui: &mut RenderedUi, width: usize, height: usize, dark: bool) {
    if !error_log_open() || settings_open() {
        return;
    }
    let (_bg, raised, card, ink, _muted, accent, program) = tokens(dark);
    fill(
        ui,
        width,
        height,
        0,
        0,
        width as i32,
        height as i32,
        0x0066_5a4c,
    );
    hit(ui, 0, 0, width as i32, height as i32, UiHit::Design(401));
    let w = 480;
    let h = 240;
    let x = (width as i32 - w) / 2;
    let y = (height as i32 - h) / 2;
    fill(ui, width, height, x, y, w, h, raised);
    label(
        ui,
        width,
        height,
        x + 16,
        y + 12,
        200,
        accent,
        "Registro de errores",
    );
    let errors = with_state(|s| s.errors.clone());
    if errors.is_empty() {
        label(
            ui,
            width,
            height,
            x + 16,
            y + 48,
            w - 32,
            ink,
            "No hay errores recientes.",
        );
    }
    for (i, error) in errors.iter().rev().take(7).enumerate() {
        label(
            ui,
            width,
            height,
            x + 16,
            y + 44 + i as i32 * 20,
            w - 32,
            program,
            &ascii(error),
        );
    }
    button(
        ui,
        width,
        height,
        x + 16,
        y + h - 44,
        w - 32,
        32,
        card,
        ink,
        "Cerrar",
        Some(UiHit::Design(24)),
    );
}

fn draw_context(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    width: usize,
    height: usize,
    dark: bool,
) {
    let Some((cx, cy)) = with_state(|s| s.context_menu) else {
        return;
    };
    let (_bg, raised, card, ink, muted, _accent, program) = tokens(dark);
    let w = 200;
    let h = 220;
    let x = cx.clamp(8, width as i32 - w - 8);
    let y = cy.clamp(8, height as i32 - h - 8);
    fill(ui, width, height, x, y, w, h, raised);
    let items: [(&str, Option<UiHit>); 6] = [
        ("Buscar nodo", Some(UiHit::GraphSearch)),
        (
            "Agrupar",
            (snapshot.selected_nodes.len() >= 2).then_some(UiHit::GraphGroup),
        ),
        (
            "Saltar nodo",
            snapshot.selected_node.map(|_| UiHit::Design(68)),
        ),
        (
            "Silenciar nodo",
            snapshot.selected_node.map(|_| UiHit::Design(69)),
        ),
        (
            "Desconectar",
            snapshot.selected_node.map(|_| UiHit::Design(87)),
        ),
        ("Borrar", Some(UiHit::Design(82))),
    ];
    for (i, (name, action)) in items.into_iter().enumerate() {
        button(
            ui,
            width,
            height,
            x + 8,
            y + 8 + i as i32 * 32,
            w - 16,
            28,
            card,
            if action.is_some() { ink } else { muted },
            name,
            action,
        );
    }
    let _ = program;
}

fn draw_first_use(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    width: usize,
    height: usize,
    dark: bool,
) {
    let (_bg, raised, card, ink, muted, accent, _program) = tokens(dark);
    let step = with_state(|s| s.first_use_step);
    let px = width as i32 / 2 - 250;
    let py = height as i32 / 2 - 40;
    fill(ui, width, height, px, py + 150, 500, 80, raised);
    let copy = match step {
        1 => "Paso 1: anade una fuente con Anadir o Buscar.",
        2 => "Paso 2: mira PREVIEW. Si no hay senal, revisa captura.",
        3 => "Paso 3: cuando PREVIEW este bien, pulsa Cortar.",
        4 => "Paso 4: pulsa Grabar solo si PROGRAMA tiene captura.",
        _ => "Listo. Puedes abrir Ajustes cuando lo necesites.",
    };
    label(ui, width, height, px + 16, py + 158, 468, ink, copy);
    button(
        ui,
        width,
        height,
        px + 16,
        py + 186,
        140,
        32,
        accent,
        0x00ff_ffff,
        "Siguiente",
        Some(UiHit::Design(282)),
    );
    let _ = (snapshot, card, muted);
}

fn draw_first_use_banner(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    width: usize,
    height: usize,
    dark: bool,
) {
    let step = with_state(|s| s.first_use_step);
    if step >= 5 || snapshot.graph.nodes.len() > 4 {
        return;
    }
    let (_bg, raised, _card, ink, _muted, accent, _program) = tokens(dark);
    fill(
        ui,
        width,
        height,
        200,
        height as i32 - 132,
        width as i32 - 520,
        20,
        raised,
    );
    label(
        ui,
        width,
        height,
        208,
        height as i32 - 130,
        width as i32 - 540,
        ink,
        match step {
            1 => "Primer uso: anade una fuente.",
            2 => "Primer uso: revisa PREVIEW.",
            3 => "Primer uso: pulsa Cortar.",
            _ => "Primer uso: pulsa Grabar si hay captura.",
        },
    );
    let _ = accent;
}

pub(crate) fn blit_actual(
    ui: &mut RenderedUi,
    snapshot: &UiSnapshot,
    state: [u32; 8],
    width: usize,
    height: usize,
    program: bool,
) {
    let actual = if program {
        program_actual()
    } else {
        preview_actual()
    };
    if !actual {
        return;
    }
    let mw = ((width as i32) - 128 - 40) / 2;
    let x = if program {
        width as i32 - mw - 12 + 8
    } else {
        20
    };
    let y = 86;
    let w = mw - 16;
    let h = state[2] as i32 - 46;
    fill(ui, width, height, x, y, w, h, 0x0011_1111);
    let slot = if program {
        snapshot
            .workspace
            .program_preview
            .slot(snapshot.active_canvas)
    } else {
        snapshot.preview.slot(snapshot.active_canvas)
    };
    if !slot.is_real() || slot.width == 0 || slot.height == 0 {
        return;
    }
    let draw_w = (slot.width as i32).min(w);
    let draw_h = (slot.height as i32).min(h);
    let ox = x + (w - draw_w) / 2;
    let oy = y + (h - draw_h) / 2;
    for row in 0..draw_h {
        for col in 0..draw_w {
            if let Some(color) = slot.pixel_at(col as u32, row as u32) {
                let px = ox + col;
                let py = oy + row;
                if px >= 0 && py >= 0 && (px as usize) < width && (py as usize) < height {
                    ui.pixels[py as usize * width + px as usize] = color;
                }
            }
        }
    }
}

pub(crate) fn context_action(action: u32, snapshot_node: Option<u64>) -> Option<crate::UiEvent> {
    match action {
        69 => snapshot_node.map(crate::UiEvent::ToggleNodeMute),
        87 => snapshot_node.map(crate::UiEvent::DisconnectNode),
        95 => Some(crate::UiEvent::ApplyGraphPreset),
        _ => None,
    }
}

pub(crate) fn selected_node() -> Option<u64> {
    with_state(|state| state.selected_node)
}

pub(crate) fn theme_editor_active() -> bool {
    settings_open() && with_state(|state| state.settings_page) == 10
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::UiHit;
    use liucast_ui_core::UiCore;

    #[test]
    fn search_and_error_log_use_distinct_hits() {
        reset();
        assert!(!handle_design_action(39));
        assert!(!error_log_open());
        assert!(handle_design_action(54));
        assert!(error_log_open());
        close_overlays();
        assert!(!error_log_open());
    }

    #[test]
    fn live_overlay_exposes_search_fuentes_and_theme_slider_hits() {
        reset();
        theme::reset();
        chrome::reset();
        let snapshot = UiSnapshot::from_core(&UiCore::default());
        let mut ui = RenderedUi {
            pixels: vec![0; 1280 * 720],
            hitmap: crate::native::HitMap {
                window: (1280, 720),
                ..crate::native::HitMap::default()
            },
        };
        overlay_live(
            &mut ui,
            &snapshot,
            [220, 250, 210, 0, 0, 100, 0, 0],
            1280,
            720,
        );
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| matches!(region.hit, UiHit::SelectListedNode(_))));
        toggle_settings();
        set_settings_page(10);
        chrome::select_theme_token("accent");
        overlay_live(
            &mut ui,
            &snapshot,
            [220, 250, 210, 0, 0, 100, 0, 0],
            1280,
            720,
        );
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| matches!(region.hit, UiHit::ThemeSlider { .. })));
        close_overlays();
        chrome::close_theme_editor();
        theme::reset();
        reset();
    }

    #[test]
    fn live_overlay_draws_widget_move_resize_hide_hits() {
        reset();
        let mut snapshot = UiSnapshot::from_core(&UiCore::default());
        snapshot
            .layout
            .add(liucast_widget::Widget::new(
                7,
                liucast_widget::WidgetKind::Text,
                liucast_widget::EventSource::new(0, liucast_widget::EventTopic::Chat),
                vec![liucast_widget::WidgetPlacement::new(
                    snapshot.active_canvas,
                    liucast_widget::NormalizedRect::new(0.1, 0.1, 0.3, 0.2).unwrap(),
                )],
            ))
            .unwrap();
        let mut ui = RenderedUi {
            pixels: vec![0; 1280 * 720],
            hitmap: crate::native::HitMap {
                window: (1280, 720),
                ..crate::native::HitMap::default()
            },
        };
        overlay_live(
            &mut ui,
            &snapshot,
            [220, 250, 210, 0, 0, 100, 0, 0],
            1280,
            720,
        );
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::SourceMove(7)));
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::SourceResize(7)));
        assert!(ui
            .hitmap
            .regions
            .iter()
            .any(|region| region.hit == UiHit::SourceHide(7)));
        reset();
    }
}
