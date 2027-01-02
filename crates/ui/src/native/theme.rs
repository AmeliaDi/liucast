//! Casual studio theme tokens and registry.
//!
//! Colors, radii and spacing live here so the renderer never hardcodes a
//! palette. Built-in themes map onto the section 3 design tokens. User themes
//! load from `~/.config/liucast/themes/*.lct` as JSON or CSS-like `key: value`
//! parsed here. Missing or invalid fields fall back to Casual Dark.
//!
//! Tokens and components live in sibling native modules declared by the
//! coordinator.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[cfg(test)]
use std::cell::RefCell;
#[cfg(not(test))]
use std::sync::Mutex;

use liucast_encoding::{parse_json, to_json, JsonValue};

pub(crate) use super::tokens;

use tokens::{hex, parse_hex, DesignTokens, Metrics};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThemeTokens {
    pub id: String,
    pub name: String,
    pub background: u32,
    pub panel: u32,
    pub card: u32,
    pub hover: u32,
    pub border: u32,
    pub text: u32,
    pub muted: u32,
    pub preview: u32,
    pub program: u32,
    pub audio_ok: u32,
    pub warning: u32,
    pub cat_input: u32,
    pub cat_effect: u32,
    pub cat_color: u32,
    pub cat_audio: u32,
    pub cat_output: u32,
    pub port_video: u32,
    pub port_audio: u32,
    pub port_widget: u32,
    pub port_control: u32,
    pub radius_panel: i32,
    pub radius_node: i32,
    pub radius_control: i32,
    pub space: i32,
    pub stroke: i32,
    pub design: DesignTokens,
}

impl ThemeTokens {
    fn from_design(id: &str, name: &str, design: DesignTokens) -> Self {
        let metrics = Metrics::SPEC;
        Self {
            id: id.into(),
            name: name.into(),
            background: design.bg,
            panel: design.bg_raised,
            card: design.card,
            hover: design.hover_of(design.card),
            border: design.line,
            text: design.ink,
            muted: design.ink_muted,
            preview: design.preview,
            program: design.program,
            audio_ok: design.ok,
            warning: design.warn,
            cat_input: design.cat_source,
            cat_effect: design.cat_filter,
            cat_color: design.cat_source,
            cat_audio: design.cat_filter,
            cat_output: design.cat_output,
            port_video: design.preview,
            port_audio: design.ok,
            port_widget: design.cat_widget,
            port_control: design.accent,
            radius_panel: metrics.radius_panel,
            radius_node: metrics.radius_card,
            radius_control: metrics.radius_control,
            space: tokens::SPACE[2],
            stroke: metrics.border_panel,
            design,
        }
    }

    fn sync_compat(&mut self) {
        self.background = self.design.bg;
        self.panel = self.design.bg_raised;
        self.card = self.design.card;
        self.hover = self.design.hover_of(self.design.card);
        self.border = self.design.line;
        self.text = self.design.ink;
        self.muted = self.design.ink_muted;
        self.preview = self.design.preview;
        self.program = self.design.program;
        self.audio_ok = self.design.ok;
        self.warning = self.design.warn;
        self.cat_input = self.design.cat_source;
        self.cat_effect = self.design.cat_filter;
        self.cat_color = self.design.cat_source;
        self.cat_audio = self.design.cat_filter;
        self.cat_output = self.design.cat_output;
        self.port_video = self.design.preview;
        self.port_audio = self.design.ok;
        self.port_widget = self.design.cat_widget;
        self.port_control = self.design.accent;
    }

    pub(crate) fn casual_light() -> Self {
        Self::from_design("casual-light", "Casual Light", DesignTokens::light())
    }

    pub(crate) fn casual_dark() -> Self {
        Self::from_design("casual-dark", "Casual Dark", DesignTokens::dark())
    }

    pub(crate) fn obsidian() -> Self {
        Self::from_design("obsidian-studio", "Obsidian Studio", DesignTokens::dark())
    }

    fn warm_graphite() -> Self {
        let mut design = DesignTokens::dark();
        // Same token set, sunken window so the Lite variant stays distinct.
        design.bg = design.bg_sunken;
        Self::from_design("warm-graphite", "Warm Graphite", design)
    }

    fn mineral_sage() -> Self {
        let mut design = DesignTokens::dark();
        design.bg_raised = design.card;
        Self::from_design("mineral-sage", "Mineral Sage", design)
    }

    fn alabaster_light() -> Self {
        Self::from_design("alabaster-light", "Alabaster Light", DesignTokens::light())
    }

    pub(crate) fn builtins() -> [Self; 6] {
        [
            Self::casual_light(),
            Self::casual_dark(),
            Self::obsidian(),
            Self::warm_graphite(),
            Self::mineral_sage(),
            Self::alabaster_light(),
        ]
    }

    fn fallback() -> Self {
        Self::casual_dark()
    }

    fn to_json(&self) -> JsonValue {
        let d = &self.design;
        JsonValue::Object(vec![
            ("id".into(), JsonValue::String(self.id.clone())),
            ("name".into(), JsonValue::String(self.name.clone())),
            ("bg".into(), JsonValue::String(hex(d.bg))),
            ("bg_raised".into(), JsonValue::String(hex(d.bg_raised))),
            ("bg_sunken".into(), JsonValue::String(hex(d.bg_sunken))),
            ("card".into(), JsonValue::String(hex(d.card))),
            ("ink".into(), JsonValue::String(hex(d.ink))),
            ("ink_muted".into(), JsonValue::String(hex(d.ink_muted))),
            ("line".into(), JsonValue::String(hex(d.line))),
            ("line_soft".into(), JsonValue::String(hex(d.line_soft))),
            ("accent".into(), JsonValue::String(hex(d.accent))),
            ("accent_ink".into(), JsonValue::String(hex(d.accent_ink))),
            ("preview".into(), JsonValue::String(hex(d.preview))),
            ("program".into(), JsonValue::String(hex(d.program))),
            ("record".into(), JsonValue::String(hex(d.record))),
            ("ok".into(), JsonValue::String(hex(d.ok))),
            ("warn".into(), JsonValue::String(hex(d.warn))),
            ("danger".into(), JsonValue::String(hex(d.danger))),
            ("cat_source".into(), JsonValue::String(hex(d.cat_source))),
            ("cat_filter".into(), JsonValue::String(hex(d.cat_filter))),
            ("cat_widget".into(), JsonValue::String(hex(d.cat_widget))),
            ("cat_output".into(), JsonValue::String(hex(d.cat_output))),
            ("video_bg".into(), JsonValue::String(hex(d.video_bg))),
            (
                "disabled_fill".into(),
                JsonValue::String(hex(d.disabled_fill)),
            ),
            (
                "disabled_ink".into(),
                JsonValue::String(hex(d.disabled_ink)),
            ),
            ("overlay".into(), JsonValue::String(hex(d.overlay))),
            (
                "overlay_alpha".into(),
                JsonValue::Number(f64::from(d.overlay_alpha)),
            ),
            ("dark".into(), JsonValue::Bool(d.dark)),
            ("background".into(), JsonValue::String(hex(self.background))),
            ("panel".into(), JsonValue::String(hex(self.panel))),
            ("hover".into(), JsonValue::String(hex(self.hover))),
            ("border".into(), JsonValue::String(hex(self.border))),
            ("text".into(), JsonValue::String(hex(self.text))),
            ("muted".into(), JsonValue::String(hex(self.muted))),
            ("audio_ok".into(), JsonValue::String(hex(self.audio_ok))),
            ("warning".into(), JsonValue::String(hex(self.warning))),
            ("cat_input".into(), JsonValue::String(hex(self.cat_input))),
            ("cat_effect".into(), JsonValue::String(hex(self.cat_effect))),
            ("cat_color".into(), JsonValue::String(hex(self.cat_color))),
            ("cat_audio".into(), JsonValue::String(hex(self.cat_audio))),
            ("port_video".into(), JsonValue::String(hex(self.port_video))),
            ("port_audio".into(), JsonValue::String(hex(self.port_audio))),
            (
                "port_widget".into(),
                JsonValue::String(hex(self.port_widget)),
            ),
            (
                "port_control".into(),
                JsonValue::String(hex(self.port_control)),
            ),
            (
                "radius_panel".into(),
                JsonValue::Number(f64::from(self.radius_panel)),
            ),
            (
                "radius_node".into(),
                JsonValue::Number(f64::from(self.radius_node)),
            ),
            (
                "radius_control".into(),
                JsonValue::Number(f64::from(self.radius_control)),
            ),
            ("space".into(), JsonValue::Number(f64::from(self.space))),
            ("stroke".into(), JsonValue::Number(f64::from(self.stroke))),
        ])
    }
}

struct Registry {
    themes: Vec<ThemeTokens>,
    active: usize,
    warning: Option<String>,
    menu_open: bool,
    scanned: Option<SystemTime>,
    loaded: bool,
    draft: Option<DesignTokens>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            themes: ThemeTokens::builtins().into(),
            active: 1,
            warning: None,
            menu_open: false,
            scanned: None,
            loaded: false,
            draft: None,
        }
    }
}

#[cfg(not(test))]
static REGISTRY: Mutex<Registry> = Mutex::new(Registry {
    themes: Vec::new(),
    active: 1,
    warning: None,
    menu_open: false,
    scanned: None,
    loaded: false,
    draft: None,
});

#[cfg(test)]
thread_local! {
    static REGISTRY: RefCell<Registry> = const {
        RefCell::new(Registry {
            themes: Vec::new(),
            active: 1,
            warning: None,
            menu_open: false,
            scanned: None,
            loaded: false,
            draft: None,
        })
    };
}

fn with_registry<T>(f: impl FnOnce(&mut Registry) -> T) -> T {
    #[cfg(test)]
    {
        REGISTRY.with(|slot| f(&mut slot.borrow_mut()))
    }
    #[cfg(not(test))]
    {
        let mut registry = REGISTRY.lock().unwrap_or_else(|poison| poison.into_inner());
        f(&mut registry)
    }
}

fn ensure(registry: &mut Registry) {
    if !registry.loaded || registry.themes.is_empty() {
        registry.themes = ThemeTokens::builtins().into();
        registry.active = 1;
        registry.loaded = true;
        reload_locked(registry);
        restore_selection(registry);
    } else {
        let stamp = themes_dir().and_then(|dir| fs::metadata(dir).ok()?.modified().ok());
        if stamp != registry.scanned {
            let current = registry
                .themes
                .get(registry.active)
                .map(|theme| theme.id.clone());
            reload_locked(registry);
            if let Some(id) = current {
                if let Some(index) = registry.themes.iter().position(|theme| theme.id == id) {
                    registry.active = index;
                }
            }
        }
    }
}

pub(crate) fn active() -> ThemeTokens {
    with_registry(|registry| {
        ensure(registry);
        registry
            .themes
            .get(registry.active)
            .cloned()
            .unwrap_or_else(ThemeTokens::casual_dark)
    })
}

#[allow(dead_code)]
pub(crate) fn design() -> DesignTokens {
    if let Some(draft) = editor_draft() {
        return draft;
    }
    active().design
}

pub(crate) fn catalog() -> Vec<(String, String)> {
    with_registry(|registry| {
        ensure(registry);
        registry
            .themes
            .iter()
            .map(|theme| (theme.id.clone(), theme.name.clone()))
            .collect()
    })
}

pub(crate) fn warning() -> Option<String> {
    with_registry(|registry| {
        ensure(registry);
        registry.warning.clone()
    })
}

pub(crate) fn menu_open() -> bool {
    with_registry(|registry| registry.menu_open)
}

pub(crate) fn toggle_menu() {
    with_registry(|registry| {
        ensure(registry);
        registry.menu_open = !registry.menu_open;
    });
}

pub(crate) fn close_menu() {
    with_registry(|registry| registry.menu_open = false);
}

pub(crate) fn select_index(index: usize) {
    with_registry(|registry| {
        ensure(registry);
        if index < registry.themes.len() {
            registry.active = index;
            registry.menu_open = false;
            registry.draft = None;
            persist_selection(registry);
        }
    });
}

#[allow(dead_code)]
pub(crate) fn select_id(id: &str) -> bool {
    with_registry(|registry| {
        ensure(registry);
        if let Some(index) = registry.themes.iter().position(|theme| theme.id == id) {
            registry.active = index;
            registry.draft = None;
            persist_selection(registry);
            true
        } else {
            false
        }
    })
}

#[allow(dead_code)]
pub(crate) fn toggle_casual() {
    let dark = design().dark;
    let _ = select_id(if dark { "casual-light" } else { "casual-dark" });
}

pub(crate) fn save_active() -> Result<PathBuf, String> {
    apply_draft();
    let theme = active();
    let dir = themes_dir().ok_or_else(|| "no hay directorio de temas".to_string())?;
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let path = dir.join(format!("{}.lct", theme.id));
    let json = to_json(&theme.to_json()).map_err(|error| error.to_string())?;
    fs::write(&path, json).map_err(|error| error.to_string())?;
    with_registry(|registry| registry.scanned = None);
    Ok(path)
}

#[allow(dead_code)]
pub(crate) fn editor_tokens() -> &'static [&'static str] {
    DesignTokens::EDITABLE
}

#[allow(dead_code)]
pub(crate) fn editor_draft() -> Option<DesignTokens> {
    with_registry(|registry| registry.draft.clone())
}

#[allow(dead_code)]
pub(crate) fn editor_begin() {
    with_registry(|registry| {
        ensure(registry);
        if registry.draft.is_none() {
            registry.draft = registry
                .themes
                .get(registry.active)
                .map(|theme| theme.design.clone());
        }
    });
}

#[allow(dead_code)]
pub(crate) fn editor_get(name: &str) -> Option<u32> {
    design().color_named(name)
}

#[allow(dead_code)]
pub(crate) fn editor_set(name: &str, color: u32) -> Result<(), String> {
    with_registry(|registry| {
        ensure(registry);
        if registry.draft.is_none() {
            registry.draft = registry
                .themes
                .get(registry.active)
                .map(|theme| theme.design.clone());
        }
        let Some(draft) = registry.draft.as_mut() else {
            return Err("no hay tema activo".into());
        };
        if draft.set_named(name, color) {
            Ok(())
        } else {
            Err(format!("token desconocido: {name}"))
        }
    })
}

#[allow(dead_code)]
pub(crate) fn editor_set_hex(name: &str, value: &str) -> Result<(), String> {
    let color = parse_hex(value).ok_or_else(|| format!("color invalido: {value}"))?;
    editor_set(name, color)
}

#[allow(dead_code)]
pub(crate) fn apply_draft() {
    with_registry(|registry| {
        ensure(registry);
        let Some(draft) = registry.draft.take() else {
            return;
        };
        if let Some(theme) = registry.themes.get_mut(registry.active) {
            theme.design = draft;
            theme.sync_compat();
        }
    });
}

#[allow(dead_code)]
pub(crate) fn editor_cancel() {
    with_registry(|registry| registry.draft = None);
}

#[cfg(test)]
pub(crate) fn reset() {
    with_registry(|registry| *registry = Registry::default());
}

fn reload_locked(registry: &mut Registry) {
    let mut themes: Vec<ThemeTokens> = ThemeTokens::builtins().into();
    let mut warnings = Vec::new();
    if let Some(dir) = themes_dir() {
        registry.scanned = fs::metadata(&dir)
            .ok()
            .and_then(|meta| meta.modified().ok());
        if let Ok(entries) = fs::read_dir(&dir) {
            let mut files: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("lct"))
                .collect();
            files.sort();
            for path in files {
                match load_user_theme(&path) {
                    Ok((theme, note)) => {
                        if let Some(note) = note {
                            warnings.push(note);
                        }
                        if let Some(index) = themes.iter().position(|item| item.id == theme.id) {
                            themes[index] = theme;
                        } else {
                            themes.push(theme);
                        }
                    }
                    Err(error) => {
                        warnings.push(format!(
                            "tema invalido {}: {error}",
                            path.file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or("tema.lct")
                        ));
                    }
                }
            }
        }
    }
    registry.themes = themes;
    registry.warning = if warnings.is_empty() {
        None
    } else {
        Some(warnings.join(" · "))
    };
    if registry.active >= registry.themes.len() {
        registry.active = 0;
    }
}

fn load_user_theme(path: &Path) -> Result<(ThemeTokens, Option<String>), String> {
    let text = fs::read_to_string(path).map_err(|error| error.to_string())?;
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') {
        load_json_theme(path, &text)
    } else {
        load_css_theme(path, &text)
    }
}

fn load_json_theme(path: &Path, text: &str) -> Result<(ThemeTokens, Option<String>), String> {
    let value = parse_json(text).map_err(|error| error.to_string())?;
    let JsonValue::Object(_) = value else {
        return Err("el tema debe ser un objeto JSON".into());
    };
    let mut theme = ThemeTokens::fallback();
    let mut notes = Vec::new();
    theme.id = string_field(&value, "id").unwrap_or_else(|| {
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("user-theme")
            .to_string()
    });
    theme.name = string_field(&value, "name").unwrap_or_else(|| theme.id.clone());
    if let Some(JsonValue::Bool(dark)) = value.get("dark") {
        theme.design = if *dark {
            DesignTokens::dark()
        } else {
            DesignTokens::light()
        };
    }
    apply_json_colors(&value, &mut theme, &mut notes);
    if value.get("dark").is_none() {
        theme.design.dark = background_is_dark(theme.design.bg);
    }
    theme.radius_panel = int_field(
        &value,
        "radius_panel",
        theme.radius_panel,
        6,
        10,
        &mut notes,
    );
    theme.radius_node = int_field(&value, "radius_node", theme.radius_node, 6, 10, &mut notes);
    theme.radius_control = int_field(
        &value,
        "radius_control",
        theme.radius_control,
        4,
        6,
        &mut notes,
    );
    theme.space = int_field(&value, "space", theme.space, 4, 16, &mut notes);
    theme.stroke = int_field(&value, "stroke", theme.stroke, 1, 2, &mut notes);
    theme.sync_compat();
    let note = if notes.is_empty() {
        None
    } else {
        Some(format!("tema {}: {}", theme.name, notes.join(", ")))
    };
    Ok((theme, note))
}

fn apply_json_colors(value: &JsonValue, theme: &mut ThemeTokens, notes: &mut Vec<String>) {
    for name in DesignTokens::EDITABLE {
        if let Some(color) = optional_color(value, name, notes) {
            theme.design.set_named(name, color);
        }
    }
    // Lite aliases so older .lct files still paint.
    let aliases = [
        ("background", "bg"),
        ("panel", "bg_raised"),
        ("text", "ink"),
        ("muted", "ink_muted"),
        ("border", "line"),
        ("audio_ok", "ok"),
        ("warning", "warn"),
        ("cat_input", "cat_source"),
        ("cat_effect", "cat_filter"),
        ("cat_color", "cat_source"),
        ("cat_audio", "cat_filter"),
    ];
    for (alias, target) in aliases {
        if value.get(target).is_none() {
            if let Some(color) = optional_color(value, alias, notes) {
                theme.design.set_named(target, color);
            }
        }
    }
    if let Some(color) = optional_color(value, "hover", notes) {
        theme.hover = color;
    }
    if let Some(JsonValue::Number(alpha)) = value.get("overlay_alpha") {
        if *alpha >= 0.0 && *alpha <= 255.0 {
            theme.design.overlay_alpha = alpha.round() as u8;
        } else {
            notes.push("overlay_alpha fuera de rango".into());
        }
    }
}

fn load_css_theme(path: &Path, text: &str) -> Result<(ThemeTokens, Option<String>), String> {
    let mut theme = ThemeTokens::fallback();
    let mut notes = Vec::new();
    let mut saw_token = false;
    let mut saw_dark = false;
    for (line_no, raw) in text.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') && !trimmed.contains(':') {
            continue;
        }
        let line = trimmed.trim_end_matches(';').trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            notes.push(format!("linea {} sin ':'", line_no + 1));
            continue;
        };
        let key = key.trim();
        let value = value.trim().trim_matches('"');
        match key {
            "id" => theme.id = value.to_string(),
            "name" => theme.name = value.to_string(),
            "dark" => {
                saw_dark = true;
                theme.design = if value == "1" || value.eq_ignore_ascii_case("true") {
                    DesignTokens::dark()
                } else {
                    DesignTokens::light()
                };
            }
            _ => {
                if let Some(color) = parse_hex(value) {
                    if theme.design.set_named(key, color) {
                        saw_token = true;
                    } else {
                        notes.push(format!("{key} desconocido"));
                    }
                } else if theme.design.color_named(key).is_some() {
                    notes.push(format!("{key} invalido"));
                } else {
                    notes.push(format!("{key} desconocido"));
                }
            }
        }
    }
    if theme.id.is_empty() || theme.id == "casual-dark" && path.file_stem().is_some() {
        if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
            if theme.id == "casual-dark" {
                theme.id = stem.to_string();
            }
        }
    }
    if theme.name.is_empty() || theme.name == "Casual Dark" && theme.id != "casual-dark" {
        theme.name = theme.id.clone();
    }
    if !saw_token {
        return Err("el tema CSS no declara colores".into());
    }
    if !saw_dark {
        theme.design.dark = background_is_dark(theme.design.bg);
    }
    theme.sync_compat();
    let note = if notes.is_empty() {
        None
    } else {
        Some(format!("tema {}: {}", theme.name, notes.join(", ")))
    };
    Ok((theme, note))
}

fn background_is_dark(bg: u32) -> bool {
    let r = (bg >> 16) & 255;
    let g = (bg >> 8) & 255;
    let b = bg & 255;
    r * 3 + g * 4 + b < 128 * 8
}

fn optional_color(value: &JsonValue, key: &str, notes: &mut Vec<String>) -> Option<u32> {
    match value.get(key) {
        None => None,
        Some(JsonValue::String(text)) => parse_hex(text).or_else(|| {
            notes.push(format!("{key} invalido"));
            None
        }),
        Some(JsonValue::Number(number)) if *number >= 0.0 && *number <= f64::from(u32::MAX) => {
            Some(*number as u32)
        }
        Some(_) => {
            notes.push(format!("{key} invalido"));
            None
        }
    }
}

fn int_field(
    value: &JsonValue,
    key: &str,
    fallback: i32,
    min: i32,
    max: i32,
    notes: &mut Vec<String>,
) -> i32 {
    match value.get(key).and_then(JsonValue::as_f64) {
        Some(number) => {
            let parsed = number.round() as i32;
            if (min..=max).contains(&parsed) {
                parsed
            } else {
                notes.push(format!("{key} fuera de rango"));
                fallback
            }
        }
        None => fallback,
    }
}

fn string_field(value: &JsonValue, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(JsonValue::as_str)
        .map(str::to_string)
        .filter(|text| !text.is_empty())
}

#[cfg(test)]
thread_local! {
    static THEME_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

pub(crate) fn config_root() -> Option<PathBuf> {
    #[cfg(test)]
    {
        THEME_DIR.with(|slot| slot.borrow().clone())
    }
    #[cfg(not(test))]
    {
        if let Some(dir) = std::env::var_os("LIUCAST_THEME_DIR") {
            return Some(PathBuf::from(dir));
        }
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
        Some(base.join("liucast"))
    }
}

fn themes_dir() -> Option<PathBuf> {
    config_root().map(|root| {
        if theme_dir_override() {
            root
        } else {
            root.join("themes")
        }
    })
}

fn selection_path() -> Option<PathBuf> {
    config_root().map(|root| {
        if theme_dir_override() {
            root.join("active-theme.txt")
        } else {
            root.join("studio-theme.txt")
        }
    })
}

fn theme_dir_override() -> bool {
    #[cfg(test)]
    if THEME_DIR.with(|slot| slot.borrow().is_some()) {
        return true;
    }
    std::env::var_os("LIUCAST_THEME_DIR").is_some()
}

fn persist_selection(registry: &Registry) {
    let Some(path) = selection_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Some(theme) = registry.themes.get(registry.active) {
        let _ = fs::write(path, &theme.id);
    }
}

fn restore_selection(registry: &mut Registry) {
    let Some(path) = selection_path() else {
        return;
    };
    let Ok(id) = fs::read_to_string(path) else {
        return;
    };
    if let Some(index) = registry
        .themes
        .iter()
        .position(|theme| theme.id == id.trim())
    {
        registry.active = index;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("liucast-themes-{stamp}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn builtins_are_distinct_and_user_theme_falls_back_cleanly() {
        let dir = temp_dir();
        THEME_DIR.with(|slot| *slot.borrow_mut() = Some(dir.clone()));
        reset();
        let names: Vec<_> = catalog().into_iter().map(|(_, name)| name).collect();
        assert_eq!(
            names,
            [
                "Casual Light",
                "Casual Dark",
                "Obsidian Studio",
                "Warm Graphite",
                "Mineral Sage",
                "Alabaster Light"
            ]
        );
        fs::write(
            dir.join("mine.lct"),
            r##"{"id":"mine","name":"Mine","background":"#202428","text":"nope"}"##,
        )
        .unwrap();
        reset();
        assert!(select_id("mine"));
        let theme = active();
        assert_eq!(theme.background, 0x0020_2428);
        assert_eq!(theme.text, ThemeTokens::casual_dark().text);
        assert!(warning().unwrap().contains("text"));
        fs::write(dir.join("broken.lct"), "{").unwrap();
        reset();
        assert!(warning().unwrap().contains("broken.lct"));
        save_active().unwrap();
        let _ = fs::remove_dir_all(&dir);
        THEME_DIR.with(|slot| *slot.borrow_mut() = None);
        reset();
    }

    #[test]
    fn valid_user_theme_loads_every_token() {
        let dir = temp_dir();
        THEME_DIR.with(|slot| *slot.borrow_mut() = Some(dir.clone()));
        reset();
        let mut theme = ThemeTokens::obsidian();
        theme.id = "studio-night".into();
        theme.name = "Studio Night".into();
        theme.design.bg = 0x0011_1418;
        theme.sync_compat();
        let json = to_json(&theme.to_json()).unwrap();
        fs::write(dir.join("studio-night.lct"), json).unwrap();
        reset();
        assert!(select_id("studio-night"));
        assert_eq!(active().background, 0x0011_1418);
        assert!(warning().is_none());
        let _ = fs::remove_dir_all(&dir);
        THEME_DIR.with(|slot| *slot.borrow_mut() = None);
        reset();
    }

    #[test]
    fn css_like_theme_and_live_editor_round_trip() {
        let dir = temp_dir();
        THEME_DIR.with(|slot| *slot.borrow_mut() = Some(dir.clone()));
        reset();
        fs::write(
            dir.join("paper.lct"),
            "id: paper\nname: Paper\nbg: #F4EFE6\naccent: #1F4FD6\nink: #1C1915\n",
        )
        .unwrap();
        reset();
        assert!(select_id("paper"));
        assert_eq!(active().design.accent, 0x001f_4fd6);
        editor_begin();
        assert_eq!(editor_get("accent"), Some(0x001f_4fd6));
        editor_set_hex("accent", "#112233").unwrap();
        assert_eq!(design().accent, 0x0011_2233);
        apply_draft();
        assert_eq!(active().design.accent, 0x0011_2233);
        save_active().unwrap();
        editor_begin();
        editor_set_hex("accent", "#abcdef").unwrap();
        editor_cancel();
        assert_eq!(active().design.accent, 0x0011_2233);
        toggle_casual();
        assert_eq!(active().id, "casual-dark");
        let _ = fs::remove_dir_all(&dir);
        THEME_DIR.with(|slot| *slot.borrow_mut() = None);
        reset();
    }

    #[test]
    fn casual_dark_is_the_default_and_maps_compat_fields() {
        let dir = temp_dir();
        THEME_DIR.with(|slot| *slot.borrow_mut() = Some(dir.clone()));
        reset();
        let theme = active();
        assert_eq!(theme.id, "casual-dark");
        assert_eq!(theme.background, 0x001a_1b1e);
        assert_eq!(theme.text, 0x00f3_ede4);
        assert_eq!(theme.stroke, 2);
        assert_eq!(theme.radius_control, 6);
        assert!(select_id("warm-graphite"));
        assert_ne!(active().background, ThemeTokens::obsidian().background);
        let _ = fs::remove_dir_all(&dir);
        THEME_DIR.with(|slot| *slot.borrow_mut() = None);
        reset();
    }
}
