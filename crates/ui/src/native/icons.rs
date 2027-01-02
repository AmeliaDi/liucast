//! Vector UI icons on a 24×24 artboard, 2 px stroke, 20×20 live area.
//!
//! Icons rasterize at 16 / 20 / 24 logical pixels, then at the active physical
//! scale. Coverage is grayscale so edges stay sharp on HiDPI.

use super::scale;

/// Named studio icons. Screens request these; they do not rasterize.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[allow(dead_code)]
pub(crate) enum Icon {
    Play,
    Stop,
    Record,
    Cut,
    Plus,
    Minus,
    Close,
    Search,
    Settings,
    Mute,
    Unmute,
    ChevronLeft,
    ChevronRight,
    Check,
}

#[derive(Clone, Debug)]
pub(crate) struct IconBitmap {
    pub width: i32,
    pub height: i32,
    pub coverage: Vec<u8>,
}

/// Snap a requested size onto the 16 / 20 / 24 grid.
pub(crate) fn snap_size(px: i32) -> i32 {
    if px <= 18 {
        16
    } else if px <= 22 {
        20
    } else {
        24
    }
}

pub(crate) fn raster(icon: Icon, logical_px: i32) -> IconBitmap {
    let logical = snap_size(logical_px);
    let physical = scale::to_physical(logical).max(8);
    let mut coverage = vec![0_u8; (physical * physical) as usize];
    let stroke = (2.0 * physical as f32 / 24.0).max(1.0);
    let map = |v: f32| v * physical as f32 / 24.0;
    for &(x0, y0, x1, y1) in strokes(icon) {
        stroke_line(
            &mut coverage,
            physical,
            map(x0),
            map(y0),
            map(x1),
            map(y1),
            stroke,
        );
    }
    IconBitmap {
        width: physical,
        height: physical,
        coverage,
    }
}

/// Blend an icon into an RGB framebuffer.
#[allow(clippy::too_many_arguments)]
#[allow(dead_code)]
pub(crate) fn draw_icon(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    icon: Icon,
    logical_px: i32,
    color: u32,
) {
    let bitmap = raster(icon, logical_px);
    for row in 0..bitmap.height {
        let py = y + row;
        if py < 0 || py >= height as i32 {
            continue;
        }
        for col in 0..bitmap.width {
            let px = x + col;
            if px < 0 || px >= width as i32 {
                continue;
            }
            let coverage = bitmap.coverage[(row * bitmap.width + col) as usize];
            if coverage == 0 {
                continue;
            }
            let index = py as usize * width + px as usize;
            pixels[index] = blend(pixels[index], color, coverage);
        }
    }
}

fn strokes(icon: Icon) -> &'static [(f32, f32, f32, f32)] {
    match icon {
        Icon::Play => &[
            (8.0, 6.0, 8.0, 18.0),
            (8.0, 6.0, 18.0, 12.0),
            (8.0, 18.0, 18.0, 12.0),
        ],
        Icon::Stop => &[
            (7.0, 7.0, 17.0, 7.0),
            (17.0, 7.0, 17.0, 17.0),
            (17.0, 17.0, 7.0, 17.0),
            (7.0, 17.0, 7.0, 7.0),
        ],
        Icon::Record => &[
            (12.0, 6.0, 16.5, 8.0),
            (16.5, 8.0, 18.0, 12.0),
            (18.0, 12.0, 16.5, 16.0),
            (16.5, 16.0, 12.0, 18.0),
            (12.0, 18.0, 7.5, 16.0),
            (7.5, 16.0, 6.0, 12.0),
            (6.0, 12.0, 7.5, 8.0),
            (7.5, 8.0, 12.0, 6.0),
        ],
        Icon::Cut => &[
            (6.0, 12.0, 18.0, 12.0),
            (14.0, 8.0, 18.0, 12.0),
            (14.0, 16.0, 18.0, 12.0),
        ],
        Icon::Plus => &[(12.0, 6.0, 12.0, 18.0), (6.0, 12.0, 18.0, 12.0)],
        Icon::Minus => &[(6.0, 12.0, 18.0, 12.0)],
        Icon::Close => &[(7.0, 7.0, 17.0, 17.0), (17.0, 7.0, 7.0, 17.0)],
        Icon::Search => &[
            (11.0, 6.5, 15.5, 8.0),
            (15.5, 8.0, 16.5, 12.0),
            (16.5, 12.0, 15.0, 15.5),
            (15.0, 15.5, 11.0, 16.5),
            (11.0, 16.5, 7.0, 15.0),
            (7.0, 15.0, 6.0, 11.0),
            (6.0, 11.0, 7.5, 7.5),
            (7.5, 7.5, 11.0, 6.5),
            (14.5, 14.5, 18.5, 18.5),
        ],
        Icon::Settings => &[
            (12.0, 5.0, 12.0, 8.0),
            (12.0, 16.0, 12.0, 19.0),
            (5.0, 12.0, 8.0, 12.0),
            (16.0, 12.0, 19.0, 12.0),
            (7.0, 7.0, 9.0, 9.0),
            (15.0, 15.0, 17.0, 17.0),
            (17.0, 7.0, 15.0, 9.0),
            (9.0, 15.0, 7.0, 17.0),
            (12.0, 9.0, 15.0, 12.0),
            (15.0, 12.0, 12.0, 15.0),
            (12.0, 15.0, 9.0, 12.0),
            (9.0, 12.0, 12.0, 9.0),
        ],
        Icon::Mute => &[
            (6.0, 10.0, 9.0, 10.0),
            (9.0, 10.0, 13.0, 7.0),
            (13.0, 7.0, 13.0, 17.0),
            (13.0, 17.0, 9.0, 14.0),
            (9.0, 14.0, 6.0, 14.0),
            (6.0, 14.0, 6.0, 10.0),
            (16.0, 9.0, 19.0, 15.0),
            (19.0, 9.0, 16.0, 15.0),
        ],
        Icon::Unmute => &[
            (6.0, 10.0, 9.0, 10.0),
            (9.0, 10.0, 13.0, 7.0),
            (13.0, 7.0, 13.0, 17.0),
            (13.0, 17.0, 9.0, 14.0),
            (9.0, 14.0, 6.0, 14.0),
            (6.0, 14.0, 6.0, 10.0),
            (16.0, 9.0, 18.0, 12.0),
            (18.0, 12.0, 16.0, 15.0),
        ],
        Icon::ChevronLeft => &[(14.0, 6.0, 8.0, 12.0), (8.0, 12.0, 14.0, 18.0)],
        Icon::ChevronRight => &[(10.0, 6.0, 16.0, 12.0), (16.0, 12.0, 10.0, 18.0)],
        Icon::Check => &[(6.0, 12.0, 10.0, 17.0), (10.0, 17.0, 18.0, 7.0)],
    }
}

fn stroke_line(coverage: &mut [u8], size: i32, x0: f32, y0: f32, x1: f32, y1: f32, stroke: f32) {
    let radius = stroke * 0.5;
    let min_x = (x0.min(x1) - radius - 1.0).floor().max(0.0) as i32;
    let max_x = (x0.max(x1) + radius + 1.0).ceil().min(size as f32 - 1.0) as i32;
    let min_y = (y0.min(y1) - radius - 1.0).floor().max(0.0) as i32;
    let max_y = (y0.max(y1) + radius + 1.0).ceil().min(size as f32 - 1.0) as i32;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let dist = dist_seg(x as f32 + 0.5, y as f32 + 0.5, x0, y0, x1, y1);
            let alpha = ((radius + 0.5 - dist) * 255.0).clamp(0.0, 255.0) as u8;
            let index = (y * size + x) as usize;
            coverage[index] = coverage[index].max(alpha);
        }
    }
}

fn dist_seg(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let vx = bx - ax;
    let vy = by - ay;
    let len2 = vx * vx + vy * vy;
    let t = if len2 <= f32::EPSILON {
        0.0
    } else {
        ((px - ax) * vx + (py - ay) * vy) / len2
    }
    .clamp(0.0, 1.0);
    let dx = px - (ax + t * vx);
    let dy = py - (ay + t * vy);
    (dx * dx + dy * dy).sqrt()
}

fn blend(dst: u32, src: u32, coverage: u8) -> u32 {
    if coverage == 255 {
        return src;
    }
    let alpha = u32::from(coverage);
    let inverse = 255 - alpha;
    let mix = |shift: u32| {
        let dest = (dst >> shift) & 0xff;
        let source = (src >> shift) & 0xff;
        ((source * alpha + dest * inverse) / 255) & 0xff
    };
    (mix(16) << 16) | (mix(8) << 8) | mix(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_rasterize_on_the_allowed_grid_with_ink() {
        scale::set_percent(100);
        for icon in [
            Icon::Play,
            Icon::Record,
            Icon::Plus,
            Icon::Search,
            Icon::Check,
        ] {
            let bitmap = raster(icon, 24);
            assert_eq!(bitmap.width, 24);
            assert!(bitmap.coverage.iter().any(|value| *value > 0));
        }
        assert_eq!(snap_size(16), 16);
        assert_eq!(snap_size(20), 20);
        assert_eq!(snap_size(24), 24);
        scale::set_percent(200);
        let hidpi = raster(Icon::Plus, 24);
        assert_eq!(hidpi.width, 48);
        scale::set_percent(100);
    }
}
