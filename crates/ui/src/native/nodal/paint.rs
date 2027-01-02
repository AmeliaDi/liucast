//! Raster primitives for the Studio Lite workstation.

use super::super::theme::ThemeTokens;
use super::super::*;
use super::layout::Area;

pub(super) struct Paint {
    pub(super) out: RenderedUi,
    pub(super) size: (usize, usize),
    pub(super) clip: Area,
    pub(super) hover: Option<(i32, i32)>,
    pub(super) theme: ThemeTokens,
}

impl Paint {
    pub(super) fn fill(&mut self, area: Area, color: u32) {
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

    pub(super) fn round(&mut self, area: Area, radius: i32, color: u32) {
        let r = radius.clamp(0, area.2.min(area.3) / 2);
        if r <= 1 {
            self.fill(area, color);
            return;
        }
        self.fill(Area(area.0 + r, area.1, area.2 - 2 * r, area.3), color);
        self.fill(Area(area.0, area.1 + r, r, area.3 - 2 * r), color);
        self.fill(Area(area.right() - r, area.1 + r, r, area.3 - 2 * r), color);
        for dy in 0..r {
            for dx in 0..r {
                let cx = dx as f32 + 0.5 - r as f32;
                let cy = dy as f32 + 0.5 - r as f32;
                if (cx * cx + cy * cy).sqrt() > r as f32 {
                    continue;
                }
                self.fill(Area(area.0 + dx, area.1 + dy, 1, 1), color);
                self.fill(Area(area.right() - 1 - dx, area.1 + dy, 1, 1), color);
                self.fill(Area(area.0 + dx, area.bottom() - 1 - dy, 1, 1), color);
                self.fill(
                    Area(area.right() - 1 - dx, area.bottom() - 1 - dy, 1, 1),
                    color,
                );
            }
        }
    }

    pub(super) fn text(&mut self, area: Area, color: u32, text: &str, px: i32, mono: bool) {
        if area.0 < self.clip.right() && area.1 < self.clip.bottom() && area.bottom() >= self.clip.1
        {
            super::draw_text_ex(
                &mut self.out.pixels,
                self.size.0,
                self.size.1,
                area.0,
                area.1,
                px,
                mono,
                color,
                text,
                area.right().min(self.clip.right()),
                area.bottom().min(self.clip.bottom()),
            );
        }
    }

    pub(super) fn hit(&mut self, area: Area, hit: UiHit) {
        if let Some(area) = area.intersect(self.clip) {
            self.out.hitmap.regions.push(HotRegion {
                rect: area.rect(),
                hit,
            });
        }
    }

    pub(super) fn button(&mut self, area: Area, text: &str, hit: Option<UiHit>, primary: bool) {
        let hovered = self.hover.is_some_and(|(x, y)| area.contains(x, y));
        let fill = if primary {
            self.theme.program
        } else if hovered {
            self.theme.hover
        } else {
            self.theme.card
        };
        self.round(area, self.theme.radius_control, fill);
        outline(self, area, self.theme.border);
        let label = fit_label(text, (area.2 - 12).max(8), font::PX_CTRL);
        let label_w = font::text_width(&label, font::PX_CTRL, false);
        let text_x = area.0 + ((area.2 - label_w) / 2).max(4);
        self.text(
            Area(
                text_x,
                area.1 + (area.3 - font::PX_CTRL) / 2,
                (area.right() - text_x - 2).max(4),
                font::PX_CTRL + 2,
            ),
            if hit.is_some() {
                self.theme.text
            } else {
                self.theme.muted
            },
            &label,
            font::PX_CTRL,
            false,
        );
        if let Some(hit) = hit {
            self.hit(area, hit);
        }
    }

    pub(super) fn blit(&mut self, area: Area, width: u32, height: u32, pixels: &[u32]) {
        let Some(Area(x, y, w, h)) = area.intersect(self.clip) else {
            return;
        };
        if width == 0 || height == 0 || width as usize * height as usize != pixels.len() {
            return;
        }
        for row in y..y + h {
            let src_y = if area.3 == height as i32 {
                (row - area.1) as usize
            } else {
                ((row - area.1) as usize * height as usize) / area.3 as usize
            };
            let src = src_y * width as usize;
            let dst = row as usize * self.size.0;
            for col in x..x + w {
                let src_x = if area.2 == width as i32 {
                    (col - area.0) as usize
                } else {
                    ((col - area.0) as usize * width as usize) / area.2 as usize
                };
                self.out.pixels[dst + col as usize] = pixels[src + src_x];
            }
        }
    }
}

pub(super) fn outline(p: &mut Paint, Area(x, y, w, h): Area, color: u32) {
    if w <= 0 || h <= 0 {
        return;
    }
    let r = p
        .theme
        .radius_control
        .clamp(1, w.min(h) / 2)
        .min(p.theme.radius_panel);
    p.fill(Area(x + r, y, (w - 2 * r).max(0), 1), color);
    p.fill(Area(x + r, y + h - 1, (w - 2 * r).max(0), 1), color);
    p.fill(Area(x, y + r, 1, (h - 2 * r).max(0)), color);
    p.fill(Area(x + w - 1, y + r, 1, (h - 2 * r).max(0)), color);
    for dy in 0..r {
        for dx in 0..r {
            let cx = dx as f32 + 0.5 - r as f32;
            let cy = dy as f32 + 0.5 - r as f32;
            let dist = (cx * cx + cy * cy).sqrt();
            if (dist - (r as f32 - 0.5)).abs() > 0.75 {
                continue;
            }
            p.fill(Area(x + dx, y + dy, 1, 1), color);
            p.fill(Area(x + w - 1 - dx, y + dy, 1, 1), color);
            p.fill(Area(x + dx, y + h - 1 - dy, 1, 1), color);
            p.fill(Area(x + w - 1 - dx, y + h - 1 - dy, 1, 1), color);
        }
    }
}

pub(super) fn wrap_words(text: &str, width: i32, px: i32) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };
        if font::text_width(&candidate, px, false) <= width {
            current = candidate;
            continue;
        }
        if !current.is_empty() {
            lines.push(std::mem::take(&mut current));
        }
        if font::text_width(word, px, false) <= width {
            current = word.to_string();
        } else {
            current.clear();
            for ch in word.chars() {
                let next = format!("{current}{ch}");
                if font::text_width(&next, px, false) > width && !current.is_empty() {
                    lines.push(current);
                    current = ch.to_string();
                } else {
                    current = next;
                }
            }
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(text.to_string());
    }
    lines
}

pub(super) fn draw_wire(p: &mut Paint, x: i32, y: i32, ex: i32, ey: i32, color: u32, thick: bool) {
    let dx = ((ex - x).abs() / 2).max(24);
    let c1 = (x + dx, y);
    let c2 = (ex - dx, ey);
    let steps = 36;
    let radius = if thick { 1 } else { 0 };
    let mut prev = (x, y);
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        let px = (u * u * u * x as f32
            + 3.0 * u * u * t * c1.0 as f32
            + 3.0 * u * t * t * c2.0 as f32
            + t * t * t * ex as f32)
            .round() as i32;
        let py = (u * u * u * y as f32
            + 3.0 * u * u * t * c1.1 as f32
            + 3.0 * u * t * t * c2.1 as f32
            + t * t * t * ey as f32)
            .round() as i32;
        stamp_line(p, prev.0, prev.1, px, py, color, radius);
        prev = (px, py);
    }
}

pub(super) fn stamp_line(
    p: &mut Paint,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    color: u32,
    radius: i32,
) {
    let dx = (x1 - x0).abs();
    let dy = -(y1 - y0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    let mut x = x0;
    let mut y = y0;
    loop {
        p.fill(
            Area(x - radius, y - radius, 1 + radius * 2, 1 + radius * 2),
            color,
        );
        if x == x1 && y == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
}

pub(super) fn fit_label(text: &str, width: i32, px: i32) -> String {
    if font::text_width(text, px, false) <= width {
        text.to_string()
    } else {
        let mut fitted = String::new();
        for ch in text.chars() {
            let next = format!("{fitted}{ch}");
            if font::text_width(&next, px, false) + 6 > width {
                break;
            }
            fitted.push(ch);
        }
        fitted.push('.');
        fitted
    }
}
