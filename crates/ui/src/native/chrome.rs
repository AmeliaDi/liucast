//! Presentation-only Studio Lite chrome. Pages, library collapse, viewer
//! layout and graph search live here because `UiSnapshot` has no page field.

#[cfg(test)]
use std::cell::RefCell;
#[cfg(not(test))]
use std::sync::Mutex;

use liucast_graph::{FilterKind, NodeKind};
use liucast_ui_core::{InspectorControl, PaletteCategory};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Page {
    Escenas,
    Nodos,
    Audio,
    Salidas,
}

impl Page {
    pub(crate) const ALL: [Self; 4] = [Self::Escenas, Self::Nodos, Self::Audio, Self::Salidas];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Escenas => "ESCENAS",
            Self::Nodos => "NODOS",
            Self::Audio => "AUDIO",
            Self::Salidas => "SALIDAS",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LibraryTab {
    Fuentes,
    Efectos,
    Audio,
    Widgets,
    Escenas,
}

impl LibraryTab {
    pub(crate) const ALL: [Self; 5] = [
        Self::Fuentes,
        Self::Efectos,
        Self::Audio,
        Self::Widgets,
        Self::Escenas,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Fuentes => "Fuentes",
            Self::Efectos => "Efectos",
            Self::Audio => "Audio",
            Self::Widgets => "Widgets",
            Self::Escenas => "Escenas",
        }
    }

    pub(crate) const fn category(self) -> Option<PaletteCategory> {
        match self {
            Self::Fuentes => Some(PaletteCategory::Entrada),
            Self::Efectos => Some(PaletteCategory::Filtro),
            Self::Audio => Some(PaletteCategory::Filtro),
            Self::Widgets => Some(PaletteCategory::Widget),
            Self::Escenas => None,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct StudioChrome {
    pub page: Page,
    pub library_tab: LibraryTab,
    pub library_collapsed: bool,
    pub single_viewer: bool,
    pub viewers_expanded: bool,
    pub viewer_height: i32,
    pub search_open: bool,
    pub search_at: (i32, i32),
    pub hover: Option<(i32, i32)>,
    pub cursor: (i32, i32),
    pub numeric_focus: Option<InspectorControl>,
    pub numeric_node: Option<u64>,
    pub numeric_buffer: String,
    pub numeric_current: i32,
    pub codec_menu_open: bool,
    pub codec_menu_at: (i32, i32),
    #[allow(dead_code)]
    pub pressed: bool,
    #[allow(dead_code)]
    pub focus_id: Option<String>,
    #[allow(dead_code)]
    pub loading: Vec<(String, String)>,
    #[allow(dead_code)]
    pub disabled_reasons: Vec<(String, String)>,
    #[allow(dead_code)]
    pub toast: Option<(String, bool)>,
    #[allow(dead_code)]
    pub theme_editor_open: bool,
    #[allow(dead_code)]
    pub theme_editor_token: Option<String>,
    #[allow(dead_code)]
    pub theme_editor_hex: String,
}

impl Default for StudioChrome {
    fn default() -> Self {
        Self {
            page: Page::Nodos,
            library_tab: LibraryTab::Fuentes,
            library_collapsed: false,
            single_viewer: false,
            viewers_expanded: false,
            viewer_height: 240,
            search_open: false,
            search_at: (240, 280),
            hover: None,
            cursor: (0, 0),
            numeric_focus: None,
            numeric_node: None,
            numeric_buffer: String::new(),
            numeric_current: 0,
            codec_menu_open: false,
            codec_menu_at: (0, 0),
            pressed: false,
            focus_id: None,
            loading: Vec::new(),
            disabled_reasons: Vec::new(),
            toast: None,
            theme_editor_open: false,
            theme_editor_token: None,
            theme_editor_hex: String::new(),
        }
    }
}

#[cfg(not(test))]
static CHROME: Mutex<StudioChrome> = Mutex::new(StudioChrome {
    page: Page::Nodos,
    library_tab: LibraryTab::Fuentes,
    library_collapsed: false,
    single_viewer: false,
    viewers_expanded: false,
    viewer_height: 240,
    search_open: false,
    search_at: (240, 280),
    hover: None,
    cursor: (0, 0),
    numeric_focus: None,
    numeric_node: None,
    numeric_buffer: String::new(),
    numeric_current: 0,
    codec_menu_open: false,
    codec_menu_at: (0, 0),
    pressed: false,
    focus_id: None,
    loading: Vec::new(),
    disabled_reasons: Vec::new(),
    toast: None,
    theme_editor_open: false,
    theme_editor_token: None,
    theme_editor_hex: String::new(),
});

#[cfg(test)]
thread_local! {
    static CHROME: RefCell<StudioChrome> = const {
        RefCell::new(StudioChrome {
            page: Page::Nodos,
            library_tab: LibraryTab::Fuentes,
            library_collapsed: false,
            single_viewer: false,
            viewers_expanded: false,
            viewer_height: 240,
            search_open: false,
            search_at: (240, 280),
            hover: None,
            cursor: (0, 0),
            numeric_focus: None,
            numeric_node: None,
            numeric_buffer: String::new(),
            numeric_current: 0,
            codec_menu_open: false,
            codec_menu_at: (0, 0),
            pressed: false,
            focus_id: None,
            loading: Vec::new(),
            disabled_reasons: Vec::new(),
            toast: None,
            theme_editor_open: false,
            theme_editor_token: None,
            theme_editor_hex: String::new(),
        })
    };
}

#[cfg(not(test))]
fn with_chrome<T>(f: impl FnOnce(&mut StudioChrome) -> T) -> T {
    let mut chrome = CHROME.lock().unwrap_or_else(|poison| poison.into_inner());
    f(&mut chrome)
}

#[cfg(test)]
fn with_chrome<T>(f: impl FnOnce(&mut StudioChrome) -> T) -> T {
    CHROME.with(|chrome| f(&mut chrome.borrow_mut()))
}

pub(crate) fn snapshot() -> StudioChrome {
    with_chrome(|chrome| chrome.clone())
}

#[cfg(test)]
pub(crate) fn reset() {
    with_chrome(|chrome| *chrome = StudioChrome::default());
    super::theme::close_menu();
    close_codec_menu();
}

pub(crate) fn toggle_library() {
    with_chrome(|chrome| chrome.library_collapsed = !chrome.library_collapsed);
}

pub(crate) fn set_page(page: Page) {
    with_chrome(|chrome| chrome.page = page);
}

pub(crate) fn set_library_tab(tab: LibraryTab) {
    with_chrome(|chrome| {
        chrome.library_tab = tab;
        chrome.library_collapsed = false;
    });
}

pub(crate) fn toggle_single_viewer() {
    with_chrome(|chrome| chrome.single_viewer = !chrome.single_viewer);
}

pub(crate) fn toggle_viewers_expanded() {
    with_chrome(|chrome| chrome.viewers_expanded = !chrome.viewers_expanded);
}

pub(crate) fn set_viewer_height(height: i32) {
    with_chrome(|chrome| {
        chrome.viewers_expanded = false;
        chrome.viewer_height = height.clamp(160, 900);
    });
}

pub(crate) fn set_codec_menu_at(x: i32, y: i32) {
    with_chrome(|chrome| chrome.codec_menu_at = (x, y));
}

pub(crate) fn toggle_codec_menu() {
    with_chrome(|chrome| chrome.codec_menu_open = !chrome.codec_menu_open);
}

pub(crate) fn close_codec_menu() {
    with_chrome(|chrome| chrome.codec_menu_open = false);
}

pub(crate) fn open_search(x: i32, y: i32) {
    with_chrome(|chrome| {
        chrome.search_open = true;
        chrome.search_at = (x, y);
        chrome.library_collapsed = false;
    });
}

pub(crate) fn close_search() {
    with_chrome(|chrome| chrome.search_open = false);
}

pub(crate) fn set_cursor(x: i32, y: i32) {
    with_chrome(|chrome| {
        chrome.cursor = (x, y);
        chrome.hover = Some((x, y));
    });
}

pub(crate) fn begin_numeric(node: u64, control: InspectorControl, current: i32) {
    with_chrome(|chrome| {
        chrome.numeric_focus = Some(control);
        chrome.numeric_node = Some(node);
        chrome.numeric_current = current;
        chrome.numeric_buffer = current.to_string();
    });
}

pub(crate) fn numeric_char(ch: char) -> bool {
    with_chrome(|chrome| {
        if chrome.numeric_focus.is_none() {
            return false;
        }
        if ch == '-' && chrome.numeric_buffer.is_empty() {
            chrome.numeric_buffer.push(ch);
            return true;
        }
        if ch.is_ascii_digit() && chrome.numeric_buffer.len() < 8 {
            chrome.numeric_buffer.push(ch);
            return true;
        }
        false
    })
}

pub(crate) fn numeric_backspace() -> bool {
    with_chrome(|chrome| {
        if chrome.numeric_focus.is_none() {
            return false;
        }
        chrome.numeric_buffer.pop();
        true
    })
}

pub(crate) fn take_numeric_commit() -> Option<(u64, InspectorControl, i32, i32)> {
    with_chrome(|chrome| {
        let control = chrome.numeric_focus.take()?;
        let node = chrome.numeric_node.take()?;
        let current = chrome.numeric_current;
        let parsed = chrome.numeric_buffer.parse::<i32>().unwrap_or(current);
        chrome.numeric_buffer.clear();
        Some((node, control, current, parsed))
    })
}

pub(crate) fn cancel_numeric() {
    with_chrome(|chrome| {
        chrome.numeric_focus = None;
        chrome.numeric_node = None;
        chrome.numeric_buffer.clear();
    });
}

pub(crate) fn numeric_focused() -> bool {
    with_chrome(|chrome| chrome.numeric_focus.is_some())
}

pub(crate) fn is_audio_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Capture(liucast_graph::CaptureNodeKind::AlsaAudio)
            | NodeKind::Filter(
                FilterKind::AudioMix
                    | FilterKind::Gain
                    | FilterKind::NoiseGate
                    | FilterKind::Limiter
                    | FilterKind::EncoderAac
            )
    )
}

pub(crate) fn is_effect_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Filter(
            FilterKind::ColorDitherNoise
                | FilterKind::Lut
                | FilterKind::ChromaKey
                | FilterKind::LumaKey
                | FilterKind::Transform
        )
    )
}

pub(crate) fn library_kinds(
    tab: LibraryTab,
    results: &[NodeKind],
    searching: bool,
) -> Vec<NodeKind> {
    if searching {
        return results
            .iter()
            .copied()
            .filter(|kind| match tab {
                LibraryTab::Fuentes => {
                    matches!(kind, NodeKind::Capture(_)) && !is_audio_kind(*kind)
                }
                LibraryTab::Efectos => is_effect_kind(*kind),
                LibraryTab::Audio => is_audio_kind(*kind),
                LibraryTab::Widgets => matches!(kind, NodeKind::Widget(_)),
                LibraryTab::Escenas => false,
            })
            .collect();
    }
    match tab {
        LibraryTab::Fuentes => PaletteCategory::Entrada
            .kinds()
            .into_iter()
            .filter(|kind| !is_audio_kind(*kind))
            .collect(),
        LibraryTab::Efectos => PaletteCategory::Filtro
            .kinds()
            .into_iter()
            .filter(|kind| is_effect_kind(*kind))
            .collect(),
        LibraryTab::Audio => {
            let mut kinds = vec![NodeKind::Capture(liucast_graph::CaptureNodeKind::AlsaAudio)];
            kinds.extend(
                PaletteCategory::Filtro
                    .kinds()
                    .into_iter()
                    .filter(|kind| is_audio_kind(*kind)),
            );
            kinds
        }
        LibraryTab::Widgets => PaletteCategory::Widget.kinds(),
        LibraryTab::Escenas => Vec::new(),
    }
}

#[allow(dead_code)]
pub(crate) fn set_pressed(pressed: bool) {
    with_chrome(|chrome| chrome.pressed = pressed);
}

#[allow(dead_code)]
pub(crate) fn set_focus(id: Option<&str>) {
    with_chrome(|chrome| chrome.focus_id = id.map(str::to_string));
}

#[allow(dead_code)]
pub(crate) fn set_loading(id: &str, label: Option<&str>) {
    with_chrome(|chrome| {
        chrome.loading.retain(|(key, _)| key != id);
        if let Some(label) = label {
            chrome.loading.push((id.to_string(), label.to_string()));
        }
    });
}

#[allow(dead_code)]
pub(crate) fn loading_label(id: &str) -> Option<String> {
    with_chrome(|chrome| {
        chrome
            .loading
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, label)| label.clone())
    })
}

#[allow(dead_code)]
pub(crate) fn set_disabled_reason(id: &str, reason: Option<&str>) {
    with_chrome(|chrome| {
        chrome.disabled_reasons.retain(|(key, _)| key != id);
        if let Some(reason) = reason {
            chrome
                .disabled_reasons
                .push((id.to_string(), reason.to_string()));
        }
    });
}

#[allow(dead_code)]
pub(crate) fn disabled_reason(id: &str) -> Option<String> {
    with_chrome(|chrome| {
        chrome
            .disabled_reasons
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, reason)| reason.clone())
    })
}

#[allow(dead_code)]
pub(crate) fn show_toast(text: &str, error: bool) {
    with_chrome(|chrome| chrome.toast = Some((text.to_string(), error)));
}

#[allow(dead_code)]
pub(crate) fn dismiss_toast() {
    with_chrome(|chrome| chrome.toast = None);
}

#[allow(dead_code)]
pub(crate) fn open_theme_editor() {
    with_chrome(|chrome| {
        chrome.theme_editor_open = true;
        chrome.theme_editor_token = None;
        chrome.theme_editor_hex.clear();
    });
    super::theme::editor_begin();
}

#[allow(dead_code)]
pub(crate) fn close_theme_editor() {
    with_chrome(|chrome| {
        chrome.theme_editor_open = false;
        chrome.theme_editor_token = None;
        chrome.theme_editor_hex.clear();
    });
    super::theme::editor_cancel();
}

#[allow(dead_code)]
pub(crate) fn select_theme_token(name: &str) {
    let hex = super::theme::editor_get(name)
        .map(super::theme::tokens::hex)
        .unwrap_or_default();
    with_chrome(|chrome| {
        chrome.theme_editor_open = true;
        chrome.theme_editor_token = Some(name.to_string());
        chrome.theme_editor_hex = hex;
    });
}

#[allow(dead_code)]
pub(crate) fn theme_editor_char(ch: char) -> bool {
    with_chrome(|chrome| {
        if !chrome.theme_editor_open {
            return false;
        }
        if chrome.theme_editor_hex.len() >= 7 {
            return false;
        }
        if ch == '#' && chrome.theme_editor_hex.is_empty() {
            chrome.theme_editor_hex.push(ch);
            return true;
        }
        if ch.is_ascii_hexdigit() {
            chrome.theme_editor_hex.push(ch);
            return true;
        }
        false
    })
}

#[allow(dead_code)]
pub(crate) fn theme_editor_backspace() -> bool {
    with_chrome(|chrome| {
        if !chrome.theme_editor_open {
            return false;
        }
        chrome.theme_editor_hex.pop();
        true
    })
}

#[allow(dead_code)]
pub(crate) fn commit_theme_token() -> Result<(), String> {
    let (name, hex) = with_chrome(|chrome| {
        (
            chrome.theme_editor_token.clone(),
            chrome.theme_editor_hex.clone(),
        )
    });
    let Some(name) = name else {
        return Err("elige un token".into());
    };
    super::theme::editor_set_hex(&name, &hex)
}

#[allow(dead_code)]
pub(crate) fn apply_theme_editor() {
    super::theme::apply_draft();
}

#[allow(dead_code)]
pub(crate) fn control_flags(id: &str) -> (bool, bool, bool, Option<String>, Option<String>) {
    with_chrome(|chrome| {
        let focused = chrome.focus_id.as_deref() == Some(id);
        let loading = chrome.loading.iter().any(|(key, _)| key == id);
        let loading_label = chrome
            .loading
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, label)| label.clone());
        let reason = chrome
            .disabled_reasons
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, reason)| reason.clone());
        (chrome.pressed, focused, loading, loading_label, reason)
    })
}

pub(crate) fn step_value(params: &liucast_ui_core::NodeParams, control: InspectorControl) -> i32 {
    use InspectorControl as C;
    match control {
        C::Crop => i32::from(params.crop_percent),
        C::Scale => i32::from(params.scale_tenths),
        C::Gain => i32::from(params.gain_db),
        C::Width => params.width as i32,
        C::Height => params.height as i32,
        C::Fps => params.fps as i32,
        C::CropLeft => i32::from(params.crop_left),
        C::CropRight => i32::from(params.crop_right),
        C::CropTop => i32::from(params.crop_top),
        C::CropBottom => i32::from(params.crop_bottom),
        C::GateThreshold => i32::from(params.gate_threshold_db),
        C::DuckAmount => i32::from(params.duck_db),
        C::NoiseIntensity => i32::from(params.noise_intensity),
        C::LutIntensity => i32::from(params.lut_intensity),
        C::KeySimilarity => i32::from(params.key_similarity),
        C::KeySmoothness => i32::from(params.key_smoothness),
        C::KeySpill => i32::from(params.key_spill),
        C::KeyLumaPreserve => i32::from(params.key_luma_preserve),
        C::KeyClipBlack => i32::from(params.key_clip_black),
        C::KeyClipWhite => i32::from(params.key_clip_white),
        C::LumaThreshold => i32::from(params.luma_threshold),
        C::PosX => i32::from(params.pos_x),
        C::PosY => i32::from(params.pos_y),
        C::SizeW => i32::from(params.size_w),
        C::SizeH => i32::from(params.size_h),
        C::Opacity => i32::from(params.opacity),
        C::Bitrate => i32::from(params.bitrate_kbps),
        C::OutputFps => i32::from(params.out_fps),
        C::Idr => i32::from(params.idr_interval),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_reason_loading_and_theme_editor_hooks_round_trip() {
        reset();
        set_disabled_reason(
            "fade",
            Some("FADE NO DISPONIBLE: falta compositor de transicion real"),
        );
        assert_eq!(
            disabled_reason("fade").as_deref(),
            Some("FADE NO DISPONIBLE: falta compositor de transicion real")
        );
        set_loading("save", Some("Guardando…"));
        assert_eq!(loading_label("save").as_deref(), Some("Guardando…"));
        set_focus(Some("save"));
        let (pressed, focused, loading, label, reason) = control_flags("save");
        assert!(!pressed && focused && loading);
        assert_eq!(label.as_deref(), Some("Guardando…"));
        assert!(reason.is_none());
        show_toast("Guardado", false);
        assert_eq!(
            snapshot().toast.as_ref().map(|(text, _)| text.as_str()),
            Some("Guardado")
        );
        dismiss_toast();
        assert!(snapshot().toast.is_none());
        set_pressed(true);
        open_theme_editor();
        assert!(snapshot().theme_editor_open);
        assert!(!crate::native::theme::editor_tokens().is_empty());
        select_theme_token("accent");
        assert_eq!(snapshot().theme_editor_token.as_deref(), Some("accent"));
        while theme_editor_backspace() && !snapshot().theme_editor_hex.is_empty() {}
        assert!(theme_editor_char('#'));
        for ch in ['1', '1', '2', '2', '3', '3'] {
            assert!(theme_editor_char(ch));
        }
        commit_theme_token().unwrap();
        apply_theme_editor();
        close_theme_editor();
        reset();
        crate::native::theme::reset();
    }
}
