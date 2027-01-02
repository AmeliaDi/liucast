//! Casual studio design tokens.
//!
//! Flat sRGB fills, one accent family, no glow. Light is the default.
//! Blood `liucast_tokens` owns the same numbers; this module is the Rust
//! runtime until the coordinator wires a Blood ABI for the new palette.

#![allow(dead_code)]

/// Mix `percent` of `ink` into `fill`. Hover uses 8, active uses 16.
pub(crate) fn mix(fill: u32, ink: u32, percent: u32) -> u32 {
    let p = percent.min(100);
    let inv = 100 - p;
    let channel = |shift: u32| {
        let a = (fill >> shift) & 0xff;
        let b = (ink >> shift) & 0xff;
        ((a * inv + b * p) / 100) & 0xff
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

pub(crate) fn hover_fill(fill: u32, ink: u32) -> u32 {
    mix(fill, ink, 8)
}

pub(crate) fn active_fill(fill: u32, ink: u32) -> u32 {
    mix(fill, ink, 16)
}

pub(crate) fn hex(color: u32) -> String {
    format!("#{:06x}", color & 0x00ff_ffff)
}

pub(crate) fn parse_hex(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#').unwrap_or(text);
    if hex.len() != 6 {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ControlState {
    Normal,
    Hover,
    Active,
    Focus,
    Disabled,
    Loading,
    Error,
}

impl ControlState {
    pub(crate) const ALL: [Self; 7] = [
        Self::Normal,
        Self::Hover,
        Self::Active,
        Self::Focus,
        Self::Disabled,
        Self::Loading,
        Self::Error,
    ];

    pub(crate) const fn hittable(self) -> bool {
        !matches!(self, Self::Disabled | Self::Loading)
    }

    pub(crate) fn resolve(
        hover: bool,
        pressed: bool,
        focused: bool,
        disabled: bool,
        loading: bool,
        error: bool,
    ) -> Self {
        if disabled {
            Self::Disabled
        } else if loading {
            Self::Loading
        } else if pressed {
            Self::Active
        } else if hover {
            Self::Hover
        } else if error {
            Self::Error
        } else if focused {
            Self::Focus
        } else {
            Self::Normal
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TypeRole {
    Display,
    Title,
    Body,
    Label,
    Meta,
    Mono,
}

impl TypeRole {
    pub(crate) const fn px(self) -> i32 {
        match self {
            Self::Display => 22,
            Self::Title => 16,
            Self::Body => 14,
            Self::Label => 13,
            Self::Meta | Self::Mono => 12,
        }
    }

    pub(crate) const fn weight(self) -> u16 {
        match self {
            Self::Display | Self::Title => 700,
            Self::Label => 600,
            Self::Body | Self::Meta | Self::Mono => 500,
        }
    }

    pub(crate) const fn line(self) -> i32 {
        match self {
            Self::Display => 28,
            Self::Title => 22,
            Self::Body => 20,
            Self::Label => 18,
            Self::Meta | Self::Mono => 16,
        }
    }
}

/// Spacing scale: 2, 4, 8, 12, 16, 24, 32, 48.
pub(crate) const SPACE: [i32; 8] = [2, 4, 8, 12, 16, 24, 32, 48];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Metrics {
    pub button_h: i32,
    pub button_min_w: i32,
    pub button_pad_x: i32,
    pub icon_button: i32,
    pub compact_icon: i32,
    pub field_h: i32,
    pub field_min_w: i32,
    pub field_pad_x: i32,
    pub row_h: i32,
    pub row_pad_x: i32,
    pub tab_h: i32,
    pub tab_min_w: i32,
    pub tab_pad_x: i32,
    pub toolbar_h: i32,
    pub toolbar_pad_x: i32,
    pub status_h: i32,
    pub status_pad_x: i32,
    pub dialog_min_w: i32,
    pub dialog_pad: i32,
    pub node_h: i32,
    pub node_min_w: i32,
    pub node_pad: i32,
    pub port: i32,
    pub port_hit: i32,
    pub meter_h: i32,
    pub meter_min_w: i32,
    pub slider_h: i32,
    pub slider_min_w: i32,
    pub toggle_w: i32,
    pub toggle_h: i32,
    pub splitter_hit: i32,
    pub splitter_line: i32,
    pub hit_min: i32,
    pub hit_pref: i32,
    pub radius_panel: i32,
    pub radius_card: i32,
    pub radius_control: i32,
    pub radius_pill: i32,
    pub radius_monitor: i32,
    pub border_panel: i32,
    pub border_inner: i32,
    pub focus_ring: i32,
    pub icon_artboard: i32,
    pub icon_stroke: i32,
}

impl Metrics {
    pub(crate) const SPEC: Self = Self {
        button_h: 36,
        button_min_w: 88,
        button_pad_x: 12,
        icon_button: 36,
        compact_icon: 28,
        field_h: 36,
        field_min_w: 160,
        field_pad_x: 10,
        row_h: 40,
        row_pad_x: 12,
        tab_h: 32,
        tab_min_w: 72,
        tab_pad_x: 10,
        toolbar_h: 48,
        toolbar_pad_x: 12,
        status_h: 28,
        status_pad_x: 12,
        dialog_min_w: 480,
        dialog_pad: 20,
        node_h: 88,
        node_min_w: 160,
        node_pad: 10,
        port: 12,
        port_hit: 20,
        meter_h: 8,
        meter_min_w: 80,
        slider_h: 8,
        slider_min_w: 80,
        toggle_w: 56,
        toggle_h: 36,
        splitter_hit: 8,
        splitter_line: 2,
        hit_min: 32,
        hit_pref: 36,
        radius_panel: 8,
        radius_card: 8,
        radius_control: 6,
        radius_pill: 18,
        radius_monitor: 4,
        border_panel: 2,
        border_inner: 1,
        focus_ring: 2,
        icon_artboard: 24,
        icon_stroke: 2,
    };
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DesignTokens {
    pub dark: bool,
    pub bg: u32,
    pub bg_raised: u32,
    pub bg_sunken: u32,
    pub card: u32,
    pub ink: u32,
    pub ink_muted: u32,
    pub line: u32,
    pub line_soft: u32,
    pub accent: u32,
    pub accent_ink: u32,
    pub preview: u32,
    pub program: u32,
    pub record: u32,
    pub ok: u32,
    pub warn: u32,
    pub danger: u32,
    pub cat_source: u32,
    pub cat_filter: u32,
    pub cat_widget: u32,
    pub cat_output: u32,
    pub video_bg: u32,
    pub disabled_fill: u32,
    pub disabled_ink: u32,
    pub overlay: u32,
    pub overlay_alpha: u8,
}

impl DesignTokens {
    pub(crate) fn light() -> Self {
        Self {
            dark: false,
            bg: 0x00f4_efe6,
            bg_raised: 0x00ff_f9f1,
            bg_sunken: 0x00e7_dfd2,
            card: 0x00ff_ffff,
            ink: 0x001c_1915,
            ink_muted: 0x005e_574e,
            line: 0x001c_1915,
            line_soft: 0x00c9_bba8,
            accent: 0x001f_4fd6,
            accent_ink: 0x00ff_ffff,
            preview: 0x001f_4fd6,
            program: 0x00d6_3b2f,
            record: 0x00e2_4a32,
            ok: 0x001f_9d6a,
            warn: 0x00c4_8a12,
            danger: 0x00c4_332a,
            cat_source: 0x00e0_b000,
            cat_filter: 0x001f_9d6a,
            cat_widget: 0x00c4_6b2c,
            cat_output: 0x00d6_3b2f,
            video_bg: 0x0011_1111,
            disabled_fill: 0x00e7_dfd2,
            disabled_ink: 0x008a_8176,
            overlay: 0x001c_1915,
            overlay_alpha: 102, // 40%
        }
    }

    pub(crate) fn dark() -> Self {
        Self {
            dark: true,
            bg: 0x001a_1b1e,
            bg_raised: 0x0024_262b,
            bg_sunken: 0x0012_1316,
            card: 0x002c_2f36,
            ink: 0x00f3_ede4,
            ink_muted: 0x00b7_afa4,
            line: 0x00f3_ede4,
            line_soft: 0x003a_3e48,
            accent: 0x006b_8cff,
            accent_ink: 0x0010_1218,
            preview: 0x006b_8cff,
            program: 0x00ff_6a5a,
            record: 0x00ff_6a5a,
            ok: 0x003d_dc97,
            warn: 0x00e0_b000,
            danger: 0x00ff_6a5a,
            cat_source: 0x00e0_b000,
            cat_filter: 0x003d_dc97,
            cat_widget: 0x00e0_9a5a,
            cat_output: 0x00ff_6a5a,
            video_bg: 0x0000_0000,
            disabled_fill: 0x002c_2f36,
            disabled_ink: 0x007a_756c,
            overlay: 0x0000_0000,
            overlay_alpha: 128, // 50%
        }
    }

    pub(crate) fn hover_of(&self, fill: u32) -> u32 {
        hover_fill(fill, self.ink)
    }

    pub(crate) fn active_of(&self, fill: u32) -> u32 {
        active_fill(fill, self.ink)
    }

    pub(crate) fn fill_for(&self, fill: u32, state: ControlState) -> u32 {
        match state {
            ControlState::Disabled => self.disabled_fill,
            ControlState::Active => self.active_of(fill),
            ControlState::Hover => self.hover_of(fill),
            _ => fill,
        }
    }

    pub(crate) fn ink_for(&self, ink: u32, state: ControlState) -> u32 {
        if state == ControlState::Disabled {
            self.disabled_ink
        } else {
            ink
        }
    }

    pub(crate) fn border_for(&self, state: ControlState) -> u32 {
        match state {
            ControlState::Error => self.danger,
            ControlState::Focus => self.accent,
            _ => self.line,
        }
    }

    pub(crate) fn color_named(&self, name: &str) -> Option<u32> {
        Some(match name {
            "bg" | "background" => self.bg,
            "bg_raised" | "panel" => self.bg_raised,
            "bg_sunken" => self.bg_sunken,
            "card" => self.card,
            "ink" | "text" => self.ink,
            "ink_muted" | "muted" => self.ink_muted,
            "line" | "border" => self.line,
            "line_soft" => self.line_soft,
            "accent" => self.accent,
            "accent_ink" => self.accent_ink,
            "preview" => self.preview,
            "program" => self.program,
            "record" => self.record,
            "ok" | "audio_ok" => self.ok,
            "warn" | "warning" => self.warn,
            "danger" => self.danger,
            "cat_source" | "cat_input" => self.cat_source,
            "cat_filter" | "cat_effect" => self.cat_filter,
            "cat_widget" => self.cat_widget,
            "cat_output" => self.cat_output,
            "cat_color" => self.cat_source,
            "cat_audio" => self.cat_filter,
            "video_bg" => self.video_bg,
            "disabled_fill" => self.disabled_fill,
            "disabled_ink" => self.disabled_ink,
            "overlay" => self.overlay,
            "hover" => self.hover_of(self.card),
            "port_video" => self.preview,
            "port_audio" => self.ok,
            "port_widget" => self.cat_widget,
            "port_control" => self.accent,
            _ => return None,
        })
    }

    pub(crate) fn set_named(&mut self, name: &str, color: u32) -> bool {
        let slot = match name {
            "bg" | "background" => &mut self.bg,
            "bg_raised" | "panel" => &mut self.bg_raised,
            "bg_sunken" => &mut self.bg_sunken,
            "card" => &mut self.card,
            "ink" | "text" => &mut self.ink,
            "ink_muted" | "muted" => &mut self.ink_muted,
            "line" | "border" => &mut self.line,
            "line_soft" => &mut self.line_soft,
            "accent" => &mut self.accent,
            "accent_ink" => &mut self.accent_ink,
            "preview" => &mut self.preview,
            "program" => &mut self.program,
            "record" => &mut self.record,
            "ok" | "audio_ok" => &mut self.ok,
            "warn" | "warning" => &mut self.warn,
            "danger" => &mut self.danger,
            "cat_source" | "cat_input" => &mut self.cat_source,
            "cat_filter" | "cat_effect" => &mut self.cat_filter,
            "cat_widget" => &mut self.cat_widget,
            "cat_output" => &mut self.cat_output,
            "cat_color" => &mut self.cat_source,
            "cat_audio" => &mut self.cat_filter,
            "video_bg" => &mut self.video_bg,
            "disabled_fill" => &mut self.disabled_fill,
            "disabled_ink" => &mut self.disabled_ink,
            "overlay" => &mut self.overlay,
            _ => return false,
        };
        *slot = color & 0x00ff_ffff;
        true
    }

    pub(crate) const EDITABLE: &'static [&'static str] = &[
        "bg",
        "bg_raised",
        "bg_sunken",
        "card",
        "ink",
        "ink_muted",
        "line",
        "line_soft",
        "accent",
        "accent_ink",
        "preview",
        "program",
        "record",
        "ok",
        "warn",
        "danger",
        "cat_source",
        "cat_filter",
        "cat_widget",
        "cat_output",
        "video_bg",
        "disabled_fill",
        "disabled_ink",
        "overlay",
    ];
}

pub(crate) fn port_color(tokens: &DesignTokens, kind: PortKind) -> u32 {
    match kind {
        PortKind::Video => tokens.preview,
        PortKind::Audio => tokens.ok,
        PortKind::Widget => tokens.cat_widget,
        PortKind::Control => tokens.accent,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PortKind {
    Video,
    Audio,
    Widget,
    Control,
}

pub(crate) fn category_color(tokens: &DesignTokens, category: NodeCategory) -> u32 {
    match category {
        NodeCategory::Source => tokens.cat_source,
        NodeCategory::Filter => tokens.cat_filter,
        NodeCategory::Widget => tokens.cat_widget,
        NodeCategory::Output => tokens.cat_output,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NodeCategory {
    Source,
    Filter,
    Widget,
    Output,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_and_dark_match_the_inventory_hex() {
        let light = DesignTokens::light();
        assert_eq!(light.bg, 0x00f4_efe6);
        assert_eq!(light.accent, 0x001f_4fd6);
        assert_eq!(light.program, 0x00d6_3b2f);
        assert_eq!(light.overlay_alpha, 102);
        let dark = DesignTokens::dark();
        assert_eq!(dark.bg, 0x001a_1b1e);
        assert_eq!(dark.accent, 0x006b_8cff);
        assert_eq!(dark.video_bg, 0);
        assert_eq!(dark.overlay_alpha, 128);
    }

    #[test]
    fn hover_and_active_mix_ink_into_fill() {
        let light = DesignTokens::light();
        assert_eq!(light.hover_of(light.card), mix(light.card, light.ink, 8));
        assert_eq!(light.active_of(light.card), mix(light.card, light.ink, 16));
        assert_eq!(mix(0x00ff_ffff, 0x0000_0000, 0), 0x00ff_ffff);
        assert_eq!(mix(0x00ff_ffff, 0x0000_0000, 100), 0);
    }

    #[test]
    fn disabled_loading_and_error_states_resolve() {
        assert!(!ControlState::Disabled.hittable());
        assert!(!ControlState::Loading.hittable());
        assert!(ControlState::Error.hittable());
        assert_eq!(
            ControlState::resolve(true, false, true, true, false, true),
            ControlState::Disabled
        );
        let light = DesignTokens::light();
        assert_eq!(
            light.fill_for(light.card, ControlState::Disabled),
            light.disabled_fill
        );
        assert_eq!(light.border_for(ControlState::Error), light.danger);
        assert_eq!(light.border_for(ControlState::Focus), light.accent);
    }

    #[test]
    fn named_tokens_round_trip_for_the_live_editor() {
        let mut tokens = DesignTokens::light();
        for name in DesignTokens::EDITABLE {
            assert!(tokens.color_named(name).is_some(), "{name}");
        }
        assert!(tokens.set_named("accent", 0x0012_3456));
        assert_eq!(tokens.accent, 0x0012_3456);
        assert_eq!(tokens.color_named("background"), Some(tokens.bg));
        assert!(!tokens.set_named("nope", 0));
    }

    #[test]
    fn metrics_follow_the_rebuild_scale() {
        let m = Metrics::SPEC;
        assert_eq!(m.button_h, 36);
        assert_eq!(m.toolbar_h, 48);
        assert_eq!(m.status_h, 28);
        assert_eq!(m.radius_control, 6);
        assert_eq!(TypeRole::Display.px(), 22);
        assert_eq!(SPACE[2], 8);
    }
}
