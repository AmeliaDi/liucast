//! Studio Lite theme tokens and registry.
//!
//! Colors, radii and spacing live here so the renderer never hardcodes a
//! palette. Built-in themes are organic and matte. User themes load from
//! `~/.config/liucast/themes/*.lct` as canonical JSON parsed by the workspace
//! encoder. Missing or invalid fields fall back to Obsidian Studio.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[cfg(test)]
use std::cell::RefCell;
#[cfg(not(test))]
use std::sync::Mutex;

use liucast_encoding::{parse_json, to_json, JsonValue};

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
}

impl ThemeTokens {
    pub(crate) fn obsidian() -> Self {
        Self {
            id: "obsidian-studio".into(),
            name: "Obsidian Studio".into(),
            background: 0x0014_1619,
            panel: 0x001c_1f24,
            card: 0x0026_2a31,
            hover: 0x002e_333c,
            border: 0x0032_3741,
            text: 0x00e6_e8ec,
            muted: 0x009a_a0aa,
            preview: 0x003b_82f6,
            program: 0x00ef_4444,
            audio_ok: 0x0022_c55e,
            warning: 0x00c4_8a3a,
            cat_input: 0x005b_7c99,
            cat_effect: 0x006d_6578,
            cat_color: 0x00a8_8a52,
            cat_audio: 0x006b_8f71,
            cat_output: 0x00a3_4d52,
            port_video: 0x007a_a2c7,
            port_audio: 0x007d_ba86,
            port_widget: 0x008d_8496,
            port_control: 0x009a_a0aa,
            radius_panel: 8,
            radius_node: 7,
            radius_control: 5,
            space: 8,
            stroke: 1,
        }
    }

    fn warm_graphite() -> Self {
        let mut theme = Self::obsidian();
        theme.id = "warm-graphite".into();
        theme.name = "Warm Graphite".into();
        theme.background = 0x0018_1614;
        theme.panel = 0x0022_1e1b;
        theme.card = 0x002c_2824;
        theme.hover = 0x0036_312c;
        theme.border = 0x003d_3832;
        theme.text = 0x00e8_e2d8;
        theme.muted = 0x00a3_9a8e;
        theme.preview = 0x00b0_8450;
        theme.program = 0x00b5_5a48;
        theme.audio_ok = 0x007a_9a62;
        theme.warning = 0x00c0_8a48;
        theme.cat_input = 0x008a_7460;
        theme.cat_effect = 0x0078_6a5c;
        theme.cat_color = 0x00b0_8a52;
        theme.cat_audio = 0x007d_8a62;
        theme.cat_output = 0x00a0_5c4c;
        theme.port_video = 0x00b0_9470;
        theme.port_audio = 0x008a_a06e;
        theme.port_widget = 0x0090_8070;
        theme.port_control = 0x00a3_9a8e;
        theme
    }

    fn mineral_sage() -> Self {
        let mut theme = Self::obsidian();
        theme.id = "mineral-sage".into();
        theme.name = "Mineral Sage".into();
        theme.background = 0x0013_1715;
        theme.panel = 0x001b_211e;
        theme.card = 0x0024_2b27;
        theme.hover = 0x002c_3530;
        theme.border = 0x0033_3d38;
        theme.text = 0x00e2_e8e3;
        theme.muted = 0x0094_a099;
        theme.preview = 0x005d_8f86;
        theme.program = 0x00b0_5a52;
        theme.audio_ok = 0x006a_9a72;
        theme.warning = 0x00b8_8a4a;
        theme.cat_input = 0x005f_7d74;
        theme.cat_effect = 0x0064_726c;
        theme.cat_color = 0x0098_8a58;
        theme.cat_audio = 0x006a_8f72;
        theme.cat_output = 0x0094_5852;
        theme.port_video = 0x0074_a094;
        theme.port_audio = 0x0078_b080;
        theme.port_widget = 0x007e_8a84;
        theme.port_control = 0x0094_a099;
        theme
    }

    fn alabaster_light() -> Self {
        Self {
            id: "alabaster-light".into(),
            name: "Alabaster Light".into(),
            background: 0x00e4_e1da,
            panel: 0x00d8_d4cc,
            card: 0x00ee_ebe4,
            hover: 0x00cf_cbc2,
            border: 0x00b7_b2a8,
            text: 0x001c_1f24,
            muted: 0x005c_616a,
            preview: 0x002f_6fad,
            program: 0x00b4_2318,
            audio_ok: 0x002f_7d4a,
            warning: 0x00a1_5c12,
            cat_input: 0x004d_6d86,
            cat_effect: 0x0064_5e6c,
            cat_color: 0x008c_7340,
            cat_audio: 0x004f_7a58,
            cat_output: 0x008c_4548,
            port_video: 0x003d_6f96,
            port_audio: 0x003f_7d52,
            port_widget: 0x0064_5e6c,
            port_control: 0x005c_616a,
            radius_panel: 8,
            radius_node: 7,
            radius_control: 5,
            space: 8,
            stroke: 1,
        }
    }

    pub(crate) fn builtins() -> [Self; 4] {
        [
            Self::obsidian(),
            Self::warm_graphite(),
            Self::mineral_sage(),
            Self::alabaster_light(),
        ]
    }

    fn to_json(&self) -> JsonValue {
        JsonValue::Object(vec![
            ("id".into(), JsonValue::String(self.id.clone())),
            ("name".into(), JsonValue::String(self.name.clone())),
            ("background".into(), JsonValue::String(hex(self.background))),
            ("panel".into(), JsonValue::String(hex(self.panel))),
            ("card".into(), JsonValue::String(hex(self.card))),
            ("hover".into(), JsonValue::String(hex(self.hover))),
            ("border".into(), JsonValue::String(hex(self.border))),
            ("text".into(), JsonValue::String(hex(self.text))),
            ("muted".into(), JsonValue::String(hex(self.muted))),
            ("preview".into(), JsonValue::String(hex(self.preview))),
            ("program".into(), JsonValue::String(hex(self.program))),
            ("audio_ok".into(), JsonValue::String(hex(self.audio_ok))),
            ("warning".into(), JsonValue::String(hex(self.warning))),
            ("cat_input".into(), JsonValue::String(hex(self.cat_input))),
            ("cat_effect".into(), JsonValue::String(hex(self.cat_effect))),
            ("cat_color".into(), JsonValue::String(hex(self.cat_color))),
            ("cat_audio".into(), JsonValue::String(hex(self.cat_audio))),
            ("cat_output".into(), JsonValue::String(hex(self.cat_output))),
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
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            themes: ThemeTokens::builtins().into(),
            active: 0,
            warning: None,
            menu_open: false,
            scanned: None,
            loaded: false,
        }
    }
}

#[cfg(not(test))]
static REGISTRY: Mutex<Registry> = Mutex::new(Registry {
    themes: Vec::new(),
    active: 0,
    warning: None,
    menu_open: false,
    scanned: None,
    loaded: false,
});

#[cfg(test)]
thread_local! {
    static REGISTRY: RefCell<Registry> = const {
        RefCell::new(Registry {
            themes: Vec::new(),
            active: 0,
            warning: None,
            menu_open: false,
            scanned: None,
            loaded: false,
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
        registry.active = 0;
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
            .unwrap_or_else(ThemeTokens::obsidian)
    })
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
            persist_selection(registry);
        }
    });
}

#[cfg(test)]
pub(crate) fn select_id(id: &str) -> bool {
    with_registry(|registry| {
        ensure(registry);
        if let Some(index) = registry.themes.iter().position(|theme| theme.id == id) {
            registry.active = index;
            persist_selection(registry);
            true
        } else {
            false
        }
    })
}

pub(crate) fn save_active() -> Result<PathBuf, String> {
    let theme = active();
    let dir = themes_dir().ok_or_else(|| "no hay directorio de temas".to_string())?;
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let path = dir.join(format!("{}.lct", theme.id));
    let json = to_json(&theme.to_json()).map_err(|error| error.to_string())?;
    fs::write(&path, json).map_err(|error| error.to_string())?;
    with_registry(|registry| registry.scanned = None);
    Ok(path)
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
    let value = parse_json(&text).map_err(|error| error.to_string())?;
    let JsonValue::Object(_) = value else {
        return Err("el tema debe ser un objeto JSON".into());
    };
    let mut theme = ThemeTokens::obsidian();
    let mut notes = Vec::new();
    theme.id = string_field(&value, "id").unwrap_or_else(|| {
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("user-theme")
            .to_string()
    });
    theme.name = string_field(&value, "name").unwrap_or_else(|| theme.id.clone());
    theme.background = color_field(&value, "background", theme.background, &mut notes);
    theme.panel = color_field(&value, "panel", theme.panel, &mut notes);
    theme.card = color_field(&value, "card", theme.card, &mut notes);
    theme.hover = color_field(&value, "hover", theme.hover, &mut notes);
    theme.border = color_field(&value, "border", theme.border, &mut notes);
    theme.text = color_field(&value, "text", theme.text, &mut notes);
    theme.muted = color_field(&value, "muted", theme.muted, &mut notes);
    theme.preview = color_field(&value, "preview", theme.preview, &mut notes);
    theme.program = color_field(&value, "program", theme.program, &mut notes);
    theme.audio_ok = color_field(&value, "audio_ok", theme.audio_ok, &mut notes);
    theme.warning = color_field(&value, "warning", theme.warning, &mut notes);
    theme.cat_input = color_field(&value, "cat_input", theme.cat_input, &mut notes);
    theme.cat_effect = color_field(&value, "cat_effect", theme.cat_effect, &mut notes);
    theme.cat_color = color_field(&value, "cat_color", theme.cat_color, &mut notes);
    theme.cat_audio = color_field(&value, "cat_audio", theme.cat_audio, &mut notes);
    theme.cat_output = color_field(&value, "cat_output", theme.cat_output, &mut notes);
    theme.port_video = color_field(&value, "port_video", theme.port_video, &mut notes);
    theme.port_audio = color_field(&value, "port_audio", theme.port_audio, &mut notes);
    theme.port_widget = color_field(&value, "port_widget", theme.port_widget, &mut notes);
    theme.port_control = color_field(&value, "port_control", theme.port_control, &mut notes);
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
    let note = if notes.is_empty() {
        None
    } else {
        Some(format!("tema {}: {}", theme.name, notes.join(", ")))
    };
    Ok((theme, note))
}

fn color_field(value: &JsonValue, key: &str, fallback: u32, notes: &mut Vec<String>) -> u32 {
    match value.get(key) {
        None => {
            notes.push(format!("{key} ausente"));
            fallback
        }
        Some(JsonValue::String(text)) => parse_color(text).unwrap_or_else(|| {
            notes.push(format!("{key} invalido"));
            fallback
        }),
        Some(JsonValue::Number(number)) if *number >= 0.0 && *number <= f64::from(u32::MAX) => {
            *number as u32
        }
        Some(_) => {
            notes.push(format!("{key} invalido"));
            fallback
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

fn parse_color(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#').unwrap_or(text);
    if hex.len() != 6 {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

fn hex(color: u32) -> String {
    format!("#{:06x}", color & 0x00ff_ffff)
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
        assert_eq!(theme.text, ThemeTokens::obsidian().text);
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
        theme.background = 0x0011_1418;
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
}
