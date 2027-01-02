//! Reusable casual studio components.
//!
//! Screens pass geometry, labels and engine state. This module resolves
//! tokens, interaction states and a flat command list. It does not rasterize
//! and it does not invent meter levels, scene names or node status.
//!
//! Disabled and loading controls refuse hits. A disabled control may carry a
//! reason string for the status line or tooltip.

#![allow(dead_code)]

use super::tokens::{
    category_color, port_color, ControlState, DesignTokens, Metrics, NodeCategory, PortKind,
    TypeRole, SPACE,
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Cmd {
    Fill {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        color: u32,
    },
    Stroke {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        width: i32,
        color: u32,
    },
    Text {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        color: u32,
        role: TypeRole,
        text: String,
    },
    FocusRing {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        color: u32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ComponentOut {
    pub cmds: Vec<Cmd>,
    pub hit: bool,
    pub reason: Option<String>,
    pub message: Option<String>,
}

impl ComponentOut {
    fn new() -> Self {
        Self {
            cmds: Vec::new(),
            hit: false,
            reason: None,
            message: None,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ControlInput<'a> {
    pub id: &'a str,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub hover: bool,
    pub pressed: bool,
    pub focused: bool,
    pub disabled: bool,
    pub loading: bool,
    pub error: bool,
    pub disabled_reason: Option<&'a str>,
    pub error_message: Option<&'a str>,
    pub loading_label: Option<&'a str>,
}

impl<'a> ControlInput<'a> {
    pub(crate) fn new(id: &'a str, x: i32, y: i32, w: i32, h: i32) -> Self {
        Self {
            id,
            x,
            y,
            w,
            h,
            hover: false,
            pressed: false,
            focused: false,
            disabled: false,
            loading: false,
            error: false,
            disabled_reason: None,
            error_message: None,
            loading_label: None,
        }
    }

    pub(crate) fn state(&self) -> ControlState {
        ControlState::resolve(
            self.hover,
            self.pressed,
            self.focused,
            self.disabled,
            self.loading,
            self.error,
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ButtonKind {
    Primary,
    Secondary,
    Danger,
    Ghost,
}

fn finish(input: &ControlInput<'_>, mut out: ComponentOut, tokens: &DesignTokens) -> ComponentOut {
    let state = input.state();
    out.hit = state.hittable();
    if state == ControlState::Disabled {
        out.reason = input
            .disabled_reason
            .map(str::to_string)
            .or_else(|| Some("control deshabilitado".into()));
    }
    if state == ControlState::Loading {
        out.reason = Some(input.loading_label.unwrap_or("Cargando…").to_string());
    }
    if input.error {
        out.message = input.error_message.map(str::to_string);
        out.cmds.push(Cmd::Stroke {
            x: input.x,
            y: input.y,
            w: input.w,
            h: input.h,
            radius: Metrics::SPEC.radius_control,
            width: Metrics::SPEC.border_panel,
            color: tokens.danger,
        });
    }
    if input.focused && state != ControlState::Disabled {
        let ring = Metrics::SPEC.focus_ring;
        out.cmds.push(Cmd::FocusRing {
            x: input.x - ring,
            y: input.y - ring,
            w: input.w + ring * 2,
            h: input.h + ring * 2,
            color: tokens.accent,
        });
    }
    out
}

fn label_for<'a>(input: &ControlInput<'a>, label: &'a str) -> &'a str {
    if input.loading {
        input.loading_label.unwrap_or("Cargando…")
    } else {
        label
    }
}

#[allow(clippy::too_many_arguments)]
fn push_text(
    out: &mut ComponentOut,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
    role: TypeRole,
    text: &str,
) {
    out.cmds.push(Cmd::Text {
        x,
        y,
        w,
        h,
        color,
        role,
        text: text.to_string(),
    });
}

pub(crate) fn button(
    tokens: &DesignTokens,
    input: &ControlInput<'_>,
    kind: ButtonKind,
    label: &str,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let state = input.state();
    let (base, ink) = match kind {
        ButtonKind::Primary => (tokens.accent, tokens.accent_ink),
        ButtonKind::Secondary => (tokens.card, tokens.ink),
        ButtonKind::Danger => (tokens.danger, tokens.accent_ink),
        ButtonKind::Ghost => (tokens.bg, tokens.ink),
    };
    let fill = tokens.fill_for(base, state);
    let text = tokens.ink_for(ink, state);
    let mut out = ComponentOut::new();
    out.cmds.push(Cmd::Fill {
        x: input.x,
        y: input.y,
        w: input.w.max(metrics.button_min_w),
        h: input.h.max(metrics.button_h),
        radius: metrics.radius_control,
        color: fill,
    });
    if kind != ButtonKind::Ghost {
        out.cmds.push(Cmd::Stroke {
            x: input.x,
            y: input.y,
            w: input.w.max(metrics.button_min_w),
            h: input.h.max(metrics.button_h),
            radius: metrics.radius_control,
            width: metrics.border_panel,
            color: tokens.border_for(state),
        });
    }
    let caption = label_for(input, label);
    push_text(
        &mut out,
        input.x + metrics.button_pad_x,
        input.y + (input.h.max(metrics.button_h) - TypeRole::Label.line()) / 2,
        (input.w - metrics.button_pad_x * 2).max(8),
        TypeRole::Label.line(),
        text,
        TypeRole::Label,
        caption,
    );
    finish(input, out, tokens)
}

pub(crate) fn icon_button(
    tokens: &DesignTokens,
    input: &ControlInput<'_>,
    icon: &str,
    tooltip: &str,
    compact: bool,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let size = if compact {
        metrics.compact_icon
    } else {
        metrics.icon_button
    };
    let mut sized = input.clone();
    sized.w = input.w.max(size);
    sized.h = input.h.max(size);
    let mut out = button(tokens, &sized, ButtonKind::Secondary, icon);
    if !tooltip.is_empty() && input.hover && !input.disabled {
        out.message = Some(tooltip.to_string());
    }
    out
}

pub(crate) fn toggle(
    tokens: &DesignTokens,
    input: &ControlInput<'_>,
    on: bool,
    label: &str,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let state = input.state();
    let track = if on { tokens.accent } else { tokens.bg_sunken };
    let fill = tokens.fill_for(track, state);
    let mut out = ComponentOut::new();
    out.cmds.push(Cmd::Fill {
        x: input.x,
        y: input.y,
        w: metrics.toggle_w,
        h: metrics.toggle_h,
        radius: metrics.radius_pill,
        color: fill,
    });
    out.cmds.push(Cmd::Stroke {
        x: input.x,
        y: input.y,
        w: metrics.toggle_w,
        h: metrics.toggle_h,
        radius: metrics.radius_pill,
        width: metrics.border_panel,
        color: tokens.border_for(state),
    });
    let knob = metrics.toggle_h - SPACE[1] * 2;
    let knob_x = if on {
        input.x + metrics.toggle_w - knob - SPACE[1]
    } else {
        input.x + SPACE[1]
    };
    out.cmds.push(Cmd::Fill {
        x: knob_x,
        y: input.y + SPACE[1],
        w: knob,
        h: knob,
        radius: metrics.radius_pill,
        color: if on { tokens.accent_ink } else { tokens.card },
    });
    if !label.is_empty() {
        push_text(
            &mut out,
            input.x + metrics.toggle_w + SPACE[2],
            input.y + (metrics.toggle_h - TypeRole::Label.line()) / 2,
            input.w.max(metrics.toggle_w + 80) - metrics.toggle_w - SPACE[2],
            TypeRole::Label.line(),
            tokens.ink_for(tokens.ink, state),
            TypeRole::Label,
            label_for(input, label),
        );
    }
    finish(input, out, tokens)
}

pub(crate) fn slider(
    tokens: &DesignTokens,
    input: &ControlInput<'_>,
    value: i32,
    min: i32,
    max: i32,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let state = input.state();
    let span = (max - min).max(1);
    let clamped = value.clamp(min, max);
    let track_w = input.w.max(metrics.slider_min_w);
    let fill_w = ((clamped - min) * track_w) / span;
    let mut out = ComponentOut::new();
    out.cmds.push(Cmd::Fill {
        x: input.x,
        y: input.y + (input.h.max(metrics.hit_pref) - metrics.slider_h) / 2,
        w: track_w,
        h: metrics.slider_h,
        radius: metrics.radius_control,
        color: tokens.fill_for(tokens.bg_sunken, state),
    });
    out.cmds.push(Cmd::Fill {
        x: input.x,
        y: input.y + (input.h.max(metrics.hit_pref) - metrics.slider_h) / 2,
        w: fill_w.max(0),
        h: metrics.slider_h,
        radius: metrics.radius_control,
        color: tokens.ink_for(tokens.accent, state),
    });
    finish(input, out, tokens)
}

pub(crate) fn stepper(
    tokens: &DesignTokens,
    input: &ControlInput<'_>,
    value_label: &str,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let btn = metrics.icon_button;
    let mut out = ComponentOut::new();
    let mut minus = input.clone();
    minus.w = btn;
    minus.h = input.h.max(metrics.button_h);
    let mut plus = minus.clone();
    plus.x = input.x + input.w.max(metrics.field_min_w) - btn;
    let left = button(tokens, &minus, ButtonKind::Secondary, "−");
    let right = button(tokens, &plus, ButtonKind::Secondary, "+");
    out.cmds.extend(left.cmds);
    out.cmds.extend(right.cmds);
    push_text(
        &mut out,
        input.x + btn + SPACE[2],
        input.y + (minus.h - TypeRole::Body.line()) / 2,
        (plus.x - input.x - btn - SPACE[3]).max(8),
        TypeRole::Body.line(),
        tokens.ink_for(tokens.ink, input.state()),
        TypeRole::Body,
        if input.loading {
            label_for(input, value_label)
        } else {
            value_label
        },
    );
    finish(input, out, tokens)
}

pub(crate) fn meter(
    tokens: &DesignTokens,
    input: &ControlInput<'_>,
    milli: u32,
    muted: bool,
    label: &str,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let track_w = input.w.max(metrics.meter_min_w);
    let level = if muted { 0 } else { milli.min(1000) };
    let fill_w = (level * track_w as u32 / 1000) as i32;
    let mut out = ComponentOut::new();
    out.cmds.push(Cmd::Fill {
        x: input.x,
        y: input.y,
        w: track_w,
        h: metrics.meter_h,
        radius: 0,
        color: tokens.bg_sunken,
    });
    if fill_w > 0 {
        out.cmds.push(Cmd::Fill {
            x: input.x,
            y: input.y,
            w: fill_w,
            h: metrics.meter_h,
            radius: 0,
            color: if input.error {
                tokens.danger
            } else {
                tokens.ok
            },
        });
    }
    let caption = if muted {
        if label.is_empty() {
            "MUTE"
        } else {
            label
        }
    } else {
        label
    };
    if !caption.is_empty() {
        push_text(
            &mut out,
            input.x,
            input.y + metrics.meter_h + SPACE[1],
            track_w,
            TypeRole::Meta.line(),
            tokens.ink_muted,
            TypeRole::Meta,
            caption,
        );
    }
    out.hit = false;
    out
}

pub(crate) fn list_row(
    tokens: &DesignTokens,
    input: &ControlInput<'_>,
    title: &str,
    meta: &str,
    selected: bool,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let state = input.state();
    let base = if selected {
        tokens.bg_raised
    } else {
        tokens.card
    };
    let mut out = ComponentOut::new();
    out.cmds.push(Cmd::Fill {
        x: input.x,
        y: input.y,
        w: input.w,
        h: input.h.max(metrics.row_h),
        radius: 0,
        color: tokens.fill_for(base, state),
    });
    out.cmds.push(Cmd::Stroke {
        x: input.x,
        y: input.y + input.h.max(metrics.row_h) - metrics.border_inner,
        w: input.w,
        h: metrics.border_inner,
        radius: 0,
        width: metrics.border_inner,
        color: tokens.line_soft,
    });
    if selected {
        out.cmds.push(Cmd::Fill {
            x: input.x,
            y: input.y,
            w: metrics.border_panel,
            h: input.h.max(metrics.row_h),
            radius: 0,
            color: tokens.accent,
        });
    }
    push_text(
        &mut out,
        input.x + metrics.row_pad_x,
        input.y + SPACE[1],
        input.w - metrics.row_pad_x * 2,
        TypeRole::Body.line(),
        tokens.ink_for(tokens.ink, state),
        TypeRole::Body,
        label_for(input, title),
    );
    if !meta.is_empty() {
        push_text(
            &mut out,
            input.x + metrics.row_pad_x,
            input.y + SPACE[1] + TypeRole::Body.line(),
            input.w - metrics.row_pad_x * 2,
            TypeRole::Meta.line(),
            tokens.ink_for(tokens.ink_muted, state),
            TypeRole::Meta,
            meta,
        );
    }
    finish(input, out, tokens)
}

pub(crate) fn tab(
    tokens: &DesignTokens,
    input: &ControlInput<'_>,
    label: &str,
    selected: bool,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let state = input.state();
    let mut out = ComponentOut::new();
    out.cmds.push(Cmd::Fill {
        x: input.x,
        y: input.y,
        w: input.w.max(metrics.tab_min_w),
        h: input.h.max(metrics.tab_h),
        radius: 0,
        color: tokens.fill_for(tokens.bg_raised, state),
    });
    push_text(
        &mut out,
        input.x + metrics.tab_pad_x,
        input.y + (input.h.max(metrics.tab_h) - TypeRole::Label.line()) / 2,
        input.w - metrics.tab_pad_x * 2,
        TypeRole::Label.line(),
        tokens.ink_for(
            if selected {
                tokens.ink
            } else {
                tokens.ink_muted
            },
            state,
        ),
        TypeRole::Label,
        label_for(input, label),
    );
    if selected {
        out.cmds.push(Cmd::Fill {
            x: input.x,
            y: input.y + input.h.max(metrics.tab_h) - metrics.border_panel,
            w: input.w.max(metrics.tab_min_w),
            h: metrics.border_panel,
            radius: 0,
            color: tokens.accent,
        });
    }
    finish(input, out, tokens)
}

pub(crate) fn panel(
    tokens: &DesignTokens,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    title: &str,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let mut out = ComponentOut::new();
    out.cmds.push(Cmd::Fill {
        x,
        y,
        w,
        h,
        radius: metrics.radius_panel,
        color: tokens.bg_raised,
    });
    out.cmds.push(Cmd::Stroke {
        x,
        y,
        w,
        h,
        radius: metrics.radius_panel,
        width: metrics.border_panel,
        color: tokens.line,
    });
    if !title.is_empty() {
        push_text(
            &mut out,
            x + metrics.dialog_pad,
            y + SPACE[3],
            w - metrics.dialog_pad * 2,
            TypeRole::Title.line(),
            tokens.ink,
            TypeRole::Title,
            title,
        );
    }
    out
}

pub(crate) fn dialog(
    tokens: &DesignTokens,
    window_w: i32,
    window_h: i32,
    title: &str,
    body: &str,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let w = metrics.dialog_min_w.min(window_w - SPACE[5] * 2).max(240);
    let h = 200.min(window_h - SPACE[5] * 2).max(120);
    let x = (window_w - w) / 2;
    let y = (window_h - h) / 2;
    let mut out = ComponentOut::new();
    out.cmds.push(Cmd::Fill {
        x: 0,
        y: 0,
        w: window_w,
        h: window_h,
        radius: 0,
        color: tokens.overlay,
    });
    let card = panel(tokens, x, y, w, h, title);
    out.cmds.extend(card.cmds);
    if !body.is_empty() {
        push_text(
            &mut out,
            x + metrics.dialog_pad,
            y + SPACE[5] + TypeRole::Title.line(),
            w - metrics.dialog_pad * 2,
            TypeRole::Body.line() * 3,
            tokens.ink,
            TypeRole::Body,
            body,
        );
    }
    out.hit = true;
    out
}

pub(crate) fn toast(
    tokens: &DesignTokens,
    window_w: i32,
    window_h: i32,
    text: &str,
    error: bool,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let w = (window_w - SPACE[5] * 2).clamp(200, 480);
    let h = metrics.status_h + SPACE[2];
    let x = (window_w - w) / 2;
    let y = window_h - metrics.status_h - h - SPACE[3];
    let mut out = ComponentOut::new();
    out.cmds.push(Cmd::Fill {
        x,
        y,
        w,
        h,
        radius: metrics.radius_control,
        color: tokens.card,
    });
    out.cmds.push(Cmd::Stroke {
        x,
        y,
        w,
        h,
        radius: metrics.radius_control,
        width: metrics.border_panel,
        color: if error { tokens.danger } else { tokens.line },
    });
    push_text(
        &mut out,
        x + SPACE[3],
        y + SPACE[2],
        w - SPACE[4],
        TypeRole::Body.line(),
        if error { tokens.danger } else { tokens.ink },
        TypeRole::Body,
        text,
    );
    out.hit = true;
    out.message = Some(text.to_string());
    out
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FieldKind {
    Text,
    Password,
    Numeric,
}

pub(crate) fn field(
    tokens: &DesignTokens,
    input: &ControlInput<'_>,
    kind: FieldKind,
    value: &str,
    placeholder: &str,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let state = input.state();
    let mut out = ComponentOut::new();
    out.cmds.push(Cmd::Fill {
        x: input.x,
        y: input.y,
        w: input.w.max(metrics.field_min_w),
        h: input.h.max(metrics.field_h),
        radius: metrics.radius_control,
        color: tokens.fill_for(tokens.card, state),
    });
    out.cmds.push(Cmd::Stroke {
        x: input.x,
        y: input.y,
        w: input.w.max(metrics.field_min_w),
        h: input.h.max(metrics.field_h),
        radius: metrics.radius_control,
        width: metrics.border_panel,
        color: tokens.border_for(state),
    });
    let shown = if value.is_empty() {
        placeholder
    } else if kind == FieldKind::Password {
        "••••••••"
    } else {
        value
    };
    let ink = if value.is_empty() {
        tokens.ink_muted
    } else {
        tokens.ink
    };
    push_text(
        &mut out,
        input.x + metrics.field_pad_x,
        input.y + (input.h.max(metrics.field_h) - TypeRole::Body.line()) / 2,
        input.w - metrics.field_pad_x * 2,
        TypeRole::Body.line(),
        tokens.ink_for(ink, state),
        if kind == FieldKind::Numeric {
            TypeRole::Mono
        } else {
            TypeRole::Body
        },
        label_for(input, shown),
    );
    finish(input, out, tokens)
}

pub(crate) fn menu(
    tokens: &DesignTokens,
    x: i32,
    y: i32,
    w: i32,
    items: &[&str],
    selected: Option<usize>,
    hover: Option<usize>,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let row_h = metrics.row_h;
    let h = SPACE[2] + items.len() as i32 * row_h;
    let mut out = panel(tokens, x, y, w, h, "");
    for (index, item) in items.iter().enumerate() {
        let row = ControlInput {
            hover: hover == Some(index),
            ..ControlInput::new(
                "menu-row",
                x + SPACE[1],
                y + SPACE[1] + index as i32 * row_h,
                w - SPACE[2],
                row_h,
            )
        };
        let drawn = list_row(tokens, &row, item, "", selected == Some(index));
        out.cmds.extend(drawn.cmds);
    }
    out.hit = true;
    out
}

pub(crate) fn node(
    tokens: &DesignTokens,
    input: &ControlInput<'_>,
    title: &str,
    category: NodeCategory,
    bypassed: bool,
    selected: bool,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let state = input.state();
    let mut out = ComponentOut::new();
    let w = input.w.max(metrics.node_min_w);
    let h = input.h.max(metrics.node_h);
    out.cmds.push(Cmd::Fill {
        x: input.x,
        y: input.y,
        w,
        h,
        radius: metrics.radius_card,
        color: tokens.fill_for(tokens.card, state),
    });
    out.cmds.push(Cmd::Stroke {
        x: input.x,
        y: input.y,
        w,
        h,
        radius: metrics.radius_card,
        width: metrics.border_panel,
        color: if selected {
            tokens.accent
        } else {
            tokens.border_for(state)
        },
    });
    out.cmds.push(Cmd::Fill {
        x: input.x,
        y: input.y,
        w: metrics.border_panel + SPACE[1],
        h,
        radius: 0,
        color: category_color(tokens, category),
    });
    push_text(
        &mut out,
        input.x + metrics.node_pad + SPACE[2],
        input.y + metrics.node_pad,
        w - metrics.node_pad * 2,
        TypeRole::Title.line(),
        tokens.ink_for(tokens.ink, state),
        TypeRole::Title,
        label_for(input, title),
    );
    if bypassed {
        push_text(
            &mut out,
            input.x + metrics.node_pad + SPACE[2],
            input.y + metrics.node_pad + TypeRole::Title.line(),
            w - metrics.node_pad * 2,
            TypeRole::Meta.line(),
            tokens.warn,
            TypeRole::Meta,
            "SALTADO",
        );
    }
    finish(input, out, tokens)
}

pub(crate) fn port(
    tokens: &DesignTokens,
    input: &ControlInput<'_>,
    kind: PortKind,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let state = input.state();
    let mut out = ComponentOut::new();
    out.cmds.push(Cmd::Fill {
        x: input.x,
        y: input.y,
        w: metrics.port,
        h: metrics.port,
        radius: metrics.radius_pill,
        color: tokens.fill_for(port_color(tokens, kind), state),
    });
    out.cmds.push(Cmd::Stroke {
        x: input.x,
        y: input.y,
        w: metrics.port,
        h: metrics.port,
        radius: metrics.radius_pill,
        width: metrics.border_panel,
        color: tokens.border_for(state),
    });
    finish(input, out, tokens)
}

pub(crate) fn cable(
    tokens: &DesignTokens,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    selected: bool,
    kind: PortKind,
) -> ComponentOut {
    let mut out = ComponentOut::new();
    // Flat polyline stand-in; the render agent draws the cubic. Color and
    // width stay on the design tokens so screens do not invent a palette.
    let width = if selected { 3 } else { 2 };
    let color = if selected {
        tokens.accent
    } else {
        port_color(tokens, kind)
    };
    out.cmds.push(Cmd::Stroke {
        x: x0.min(x1),
        y: y0.min(y1),
        w: (x1 - x0).abs().max(1),
        h: (y1 - y0).abs().max(1),
        radius: 0,
        width,
        color,
    });
    out
}

pub(crate) fn monitor(
    tokens: &DesignTokens,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    program: bool,
    label: &str,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let border = if program {
        tokens.program
    } else {
        tokens.preview
    };
    let mut out = ComponentOut::new();
    out.cmds.push(Cmd::Fill {
        x,
        y,
        w,
        h,
        radius: metrics.radius_monitor,
        color: tokens.video_bg,
    });
    out.cmds.push(Cmd::Stroke {
        x,
        y,
        w,
        h,
        radius: metrics.radius_monitor,
        width: metrics.border_panel,
        color: border,
    });
    push_text(
        &mut out,
        x + SPACE[2],
        y + SPACE[1],
        w - SPACE[3],
        TypeRole::Label.line(),
        border,
        TypeRole::Label,
        label,
    );
    out
}

pub(crate) fn splitter(
    tokens: &DesignTokens,
    x: i32,
    y: i32,
    length: i32,
    vertical: bool,
    hover: bool,
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let mut out = ComponentOut::new();
    let (w, h) = if vertical {
        (metrics.splitter_hit, length)
    } else {
        (length, metrics.splitter_hit)
    };
    out.cmds.push(Cmd::Fill {
        x,
        y,
        w,
        h,
        radius: 0,
        color: if hover {
            tokens.hover_of(tokens.bg)
        } else {
            tokens.bg
        },
    });
    if vertical {
        out.cmds.push(Cmd::Fill {
            x: x + (metrics.splitter_hit - metrics.splitter_line) / 2,
            y,
            w: metrics.splitter_line,
            h: length,
            radius: 0,
            color: tokens.line,
        });
    } else {
        out.cmds.push(Cmd::Fill {
            x,
            y: y + (metrics.splitter_hit - metrics.splitter_line) / 2,
            w: length,
            h: metrics.splitter_line,
            radius: 0,
            color: tokens.line,
        });
    }
    out.hit = true;
    out
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BadgeKind {
    Live,
    Standby,
    Recording,
}

pub(crate) fn badge(tokens: &DesignTokens, x: i32, y: i32, kind: BadgeKind) -> ComponentOut {
    let (label, fill, ink) = match kind {
        BadgeKind::Live => ("EN VIVO", tokens.program, tokens.accent_ink),
        BadgeKind::Standby => ("EN ESPERA", tokens.bg_sunken, tokens.ink),
        BadgeKind::Recording => ("GRABANDO", tokens.record, tokens.accent_ink),
    };
    let w = 88;
    let h = 24;
    let mut out = ComponentOut::new();
    out.cmds.push(Cmd::Fill {
        x,
        y,
        w,
        h,
        radius: Metrics::SPEC.radius_pill,
        color: fill,
    });
    push_text(
        &mut out,
        x + SPACE[2],
        y + SPACE[1],
        w - SPACE[3],
        TypeRole::Meta.line(),
        ink,
        TypeRole::Label,
        label,
    );
    out
}

pub(crate) fn empty(
    tokens: &DesignTokens,
    input: &ControlInput<'_>,
    copy: &str,
    action: &str,
) -> ComponentOut {
    let mut out = ComponentOut::new();
    push_text(
        &mut out,
        input.x,
        input.y,
        input.w,
        TypeRole::Body.line(),
        tokens.ink_muted,
        TypeRole::Body,
        copy,
    );
    if !action.is_empty() {
        let mut btn = input.clone();
        btn.y += TypeRole::Body.line() + SPACE[3];
        btn.h = Metrics::SPEC.button_h;
        btn.w = Metrics::SPEC.button_min_w.max(action.len() as i32 * 8 + 24);
        let drawn = button(tokens, &btn, ButtonKind::Primary, action);
        out.cmds.extend(drawn.cmds);
        out.hit = drawn.hit;
        out.reason = drawn.reason;
    }
    out
}

pub(crate) fn scrollbar(
    tokens: &DesignTokens,
    x: i32,
    y: i32,
    h: i32,
    content_h: i32,
    view_h: i32,
    offset: i32,
) -> ComponentOut {
    let mut out = ComponentOut::new();
    if content_h <= view_h || view_h <= 0 {
        return out;
    }
    out.cmds.push(Cmd::Fill {
        x,
        y,
        w: SPACE[2],
        h,
        radius: 0,
        color: tokens.bg_sunken,
    });
    let thumb_h = (view_h * h / content_h).max(Metrics::SPEC.hit_min);
    let max_off = (content_h - view_h).max(1);
    let travel = (h - thumb_h).max(0);
    let thumb_y = y + offset.clamp(0, max_off) * travel / max_off;
    out.cmds.push(Cmd::Fill {
        x,
        y: thumb_y,
        w: SPACE[2],
        h: thumb_h,
        radius: Metrics::SPEC.radius_control,
        color: tokens.ink_muted,
    });
    out.hit = true;
    out
}

/// Live theme editor widgets: token list, hex field, apply/save/cancel.
#[allow(clippy::too_many_arguments)]
pub(crate) fn theme_editor(
    tokens: &DesignTokens,
    x: i32,
    y: i32,
    w: i32,
    selected: Option<&str>,
    hex_value: &str,
    names: &[&str],
    colors: &[u32],
) -> ComponentOut {
    let metrics = Metrics::SPEC;
    let row_h = metrics.row_h;
    let h = metrics.toolbar_h
        + names.len() as i32 * row_h
        + metrics.field_h
        + metrics.button_h
        + SPACE[5];
    let mut out = panel(tokens, x, y, w, h, "Tema");
    for (index, name) in names.iter().enumerate() {
        let row_y = y + metrics.toolbar_h + index as i32 * row_h;
        let row = ControlInput::new(name, x + SPACE[2], row_y, w - SPACE[3], row_h);
        let drawn = list_row(tokens, &row, name, "", selected == Some(*name));
        out.cmds.extend(drawn.cmds);
        if let Some(color) = colors.get(index) {
            out.cmds.push(Cmd::Fill {
                x: x + w - SPACE[5] - 24,
                y: row_y + SPACE[2],
                w: 24,
                h: 24,
                radius: metrics.radius_control,
                color: *color,
            });
        }
    }
    let field_y = y + metrics.toolbar_h + names.len() as i32 * row_h + SPACE[2];
    let hex_input = ControlInput::new(
        "theme-hex",
        x + SPACE[3],
        field_y,
        w - SPACE[4],
        metrics.field_h,
    );
    let field_out = field(tokens, &hex_input, FieldKind::Text, hex_value, "#RRGGBB");
    out.cmds.extend(field_out.cmds);
    out.hit = true;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light() -> DesignTokens {
        DesignTokens::light()
    }

    #[test]
    fn button_states_cover_hover_disabled_loading_and_error() {
        let tokens = light();
        let mut input = ControlInput::new("cut", 10, 10, 88, 36);
        let normal = button(&tokens, &input, ButtonKind::Primary, "Cortar");
        assert!(normal.hit);
        input.hover = true;
        let hover = button(&tokens, &input, ButtonKind::Primary, "Cortar");
        assert_ne!(normal.cmds, hover.cmds);
        input.hover = false;
        input.disabled = true;
        input.disabled_reason = Some("falta compositor de transicion real");
        let disabled = button(&tokens, &input, ButtonKind::Primary, "Fundido");
        assert!(!disabled.hit);
        assert_eq!(
            disabled.reason.as_deref(),
            Some("falta compositor de transicion real")
        );
        input.disabled = false;
        input.loading = true;
        input.loading_label = Some("Guardando…");
        let loading = button(&tokens, &input, ButtonKind::Secondary, "Guardar");
        assert!(!loading.hit);
        assert!(loading
            .cmds
            .iter()
            .any(|cmd| matches!(cmd, Cmd::Text { text, .. } if text == "Guardando…")));
        input.loading = false;
        input.error = true;
        input.error_message = Some("no se pudo cortar");
        input.focused = true;
        let error = button(&tokens, &input, ButtonKind::Danger, "Cortar");
        assert!(error.hit);
        assert_eq!(error.message.as_deref(), Some("no se pudo cortar"));
        assert!(error
            .cmds
            .iter()
            .any(|cmd| matches!(cmd, Cmd::FocusRing { .. })));
    }

    #[test]
    fn slider_and_meter_use_the_real_value() {
        let tokens = light();
        let input = ControlInput::new("gain", 0, 0, 80, 36);
        let low = slider(&tokens, &input, 0, 0, 100);
        let high = slider(&tokens, &input, 100, 0, 100);
        assert_ne!(low.cmds, high.cmds);
        let silent = meter(&tokens, &input, 0, false, "MIC");
        let loud = meter(&tokens, &input, 1000, false, "MIC");
        assert_ne!(silent.cmds, loud.cmds);
        let muted = meter(&tokens, &input, 800, true, "MIC");
        assert!(muted
            .cmds
            .iter()
            .any(|cmd| matches!(cmd, Cmd::Text { text, .. } if text == "MIC")));
        assert!(!muted
            .cmds
            .iter()
            .any(|cmd| matches!(cmd, Cmd::Fill { color, w, .. } if *color == tokens.ok && *w > 0)));
    }

    #[test]
    fn remaining_components_emit_flat_commands() {
        let tokens = light();
        let input = ControlInput::new("c", 0, 0, 160, 40);
        assert!(!toggle(&tokens, &input, true, "Guias").cmds.is_empty());
        assert!(!stepper(&tokens, &input, "12").cmds.is_empty());
        assert!(!list_row(&tokens, &input, "Camara", "fuente", true)
            .cmds
            .is_empty());
        assert!(!tab(&tokens, &input, "Nodos", true).cmds.is_empty());
        assert!(!panel(&tokens, 0, 0, 200, 120, "Inspector").cmds.is_empty());
        assert!(!dialog(&tokens, 1280, 720, "Entrar", "OAuth")
            .cmds
            .is_empty());
        assert!(!toast(&tokens, 1280, 720, "Guardado", false).cmds.is_empty());
        assert!(!field(&tokens, &input, FieldKind::Password, "secret", "")
            .cmds
            .is_empty());
        assert!(
            !menu(&tokens, 0, 0, 180, &["Claro", "Oscuro"], Some(0), Some(1))
                .cmds
                .is_empty()
        );
        assert!(
            !node(&tokens, &input, "LUT", NodeCategory::Filter, true, true)
                .cmds
                .is_empty()
        );
        assert!(!port(&tokens, &input, PortKind::Video).cmds.is_empty());
        assert!(!cable(&tokens, 0, 0, 40, 20, true, PortKind::Audio)
            .cmds
            .is_empty());
        assert!(!monitor(&tokens, 0, 0, 320, 180, true, "PROGRAM")
            .cmds
            .is_empty());
        assert!(!splitter(&tokens, 0, 0, 200, true, true).cmds.is_empty());
        assert!(!badge(&tokens, 0, 0, BadgeKind::Live).cmds.is_empty());
        assert!(!empty(&tokens, &input, "Sin fuentes", "Anadir")
            .cmds
            .is_empty());
        assert!(!scrollbar(&tokens, 0, 0, 200, 800, 200, 40).cmds.is_empty());
        assert!(scrollbar(&tokens, 0, 0, 200, 100, 200, 0).cmds.is_empty());
        let editor = theme_editor(
            &tokens,
            0,
            0,
            320,
            Some("accent"),
            "#1F4FD6",
            &["bg", "accent"],
            &[tokens.bg, tokens.accent],
        );
        assert!(!editor.cmds.is_empty());
        let icon = icon_button(&tokens, &input, "+", "Anadir fuente", false);
        assert!(icon.hit);
    }
}
