//! Vector UI type for the studio.
//!
//! FreeType rasterizes grayscale coverage at the physical pixel size when
//! `libfreetype` is present. The integer-grid outline remains as a fallback
//! and now writes antialiased coverage instead of a hard threshold. Spanish
//! accents stay intact on the FreeType path. The 5x7 `glyph` shim remains
//! only for the existing Blood widget raster ABI, which still consumes bit
//! rows.
//!
//! Temporary module wiring: coordinator-owned `native/mod.rs` does not yet
//! declare the new render modules, so they are included here until that
//! split lands.

#[path = "freetype.rs"]
mod freetype;
#[path = "icons.rs"]
pub(crate) mod icons;
#[path = "preview.rs"]
pub(crate) mod preview;
#[path = "scale.rs"]
pub(crate) mod scale;
#[cfg(target_os = "linux")]
#[path = "wayland.rs"]
pub(crate) mod wayland;

/// Spec type sizes, in logical pixels.
pub(crate) const PX_META: i32 = 12;
pub(crate) const PX_LABEL: i32 = 13;
pub(crate) const PX_CTRL: i32 = 14;
pub(crate) const PX_HEAD: i32 = 16;
#[allow(dead_code)]
pub(crate) const PX_DISPLAY: i32 = 22;
#[allow(dead_code)]
pub(crate) const PX_BODY: i32 = 14;
#[allow(dead_code)]
pub(crate) const PX_MONO: i32 = 12;

/// Maps common Latin-1 characters onto ASCII glyphs present in the outline set
/// so Spanish labels can be written naturally in UI strings.
pub(crate) fn normalize(ch: char) -> char {
    match ch {
        'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        'Á' | 'À' | 'Ä' | 'Â' | 'Ã' => 'A',
        'É' | 'È' | 'Ë' | 'Ê' => 'E',
        'Í' | 'Ì' | 'Ï' | 'Î' => 'I',
        'Ó' | 'Ò' | 'Ö' | 'Ô' | 'Õ' => 'O',
        'Ú' | 'Ù' | 'Ü' | 'Û' => 'U',
        'Ñ' => 'N',
        'Ç' => 'C',
        '¡' => '!',
        '¿' => '?',
        '·' | '…' => '.',
        '—' | '–' => '-',
        '×' => 'x',
        '°' => ' ',
        other => other,
    }
}

#[derive(Clone)]
pub(crate) struct GlyphBitmap {
    pub width: i32,
    pub height: i32,
    pub advance: i32,
    pub coverage: Vec<u8>,
}

/// Compact 5x7 rows used only by the existing Blood widget raster ABI.
pub(crate) fn glyph(ch: char) -> [u8; 7] {
    let bitmap = raster_raw(ch, 7, true);
    let mut rows = [0_u8; 7];
    for (index, row) in rows.iter_mut().enumerate() {
        let mut bits = 0_u8;
        for column in 0..5 {
            let sx = column * bitmap.width.max(1) / 5;
            let sy = index as i32 * bitmap.height.max(1) / 7;
            let sample = bitmap
                .coverage
                .get((sy * bitmap.width + sx) as usize)
                .copied()
                .unwrap_or(0);
            if sample >= 96 {
                bits |= 1 << (4 - column);
            }
        }
        *row = bits;
    }
    rows
}

pub(crate) fn line_height(px: i32) -> i32 {
    scale::to_physical(px) + scale::to_physical(3).max(1)
}

pub(crate) fn text_width(text: &str, px: i32, mono: bool) -> i32 {
    text.chars().map(|ch| raster(ch, px, mono).advance).sum()
}

/// Rasterize `ch` at a logical pixel size, scaled to the active physical grid.
pub(crate) fn raster(ch: char, px: i32, mono: bool) -> GlyphBitmap {
    raster_raw(ch, scale::to_physical(px.max(8)).max(8), mono)
}

fn raster_raw(ch: char, px: i32, mono: bool) -> GlyphBitmap {
    if let Some(bitmap) = freetype::raster(ch, px, mono) {
        return bitmap;
    }
    raster_outline(ch, px, mono)
}

/// Draw coverage text in physical pixels. `px` is a logical size.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_text(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    px: i32,
    mono: bool,
    color: u32,
    text: &str,
    max_x: i32,
    max_y: i32,
) -> i32 {
    let mut cursor = x;
    for ch in text.chars() {
        let glyph = raster(ch, px, mono);
        if cursor + glyph.advance > max_x {
            break;
        }
        for row in 0..glyph.height {
            let py = y + row;
            if py >= max_y {
                break;
            }
            for column in 0..glyph.width {
                let coverage = glyph.coverage[(row * glyph.width + column) as usize];
                if coverage == 0 {
                    continue;
                }
                put_coverage(pixels, width, height, cursor + column, py, color, coverage);
            }
        }
        cursor += glyph.advance;
    }
    cursor
}

fn put_coverage(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    color: u32,
    coverage: u8,
) {
    if coverage == 0 || x < 0 || y < 0 {
        return;
    }
    let (x, y) = (x as usize, y as usize);
    if x >= width || y >= height {
        return;
    }
    let index = y * width + x;
    pixels[index] = blend_coverage(pixels[index], color, coverage);
}

fn blend_coverage(dst: u32, src: u32, coverage: u8) -> u32 {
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

fn raster_outline(ch: char, px: i32, mono: bool) -> GlyphBitmap {
    let px = px.max(8);
    let (strokes, unit_adv) = glyph_data(normalize(ch));
    let scale = px as f32 / 100.0;
    let mono_advance = ((px as f32) * 0.62).round().max(6.0) as i32;
    let space_advance = ((unit_adv as f32) * scale).round().max(3.0) as i32;
    let height = px + 4;
    if strokes.is_empty() {
        let advance = if mono { mono_advance } else { space_advance };
        return GlyphBitmap {
            width: advance.max(1),
            height,
            advance,
            coverage: vec![0; (advance.max(1) * height) as usize],
        };
    }
    let stroke = ((px as f32) * 0.12).round().clamp(1.0, 2.0);
    let canvas_w = ((112.0 * scale).ceil() as i32 + 4).max(8);
    let mut canvas = vec![0_u8; (canvas_w * height) as usize];
    let origin_x = 2;
    let radius = stroke * 0.5;
    for y in 0..height {
        for x in 0..canvas_w {
            let px_x = x as f32 + 0.5 - origin_x as f32;
            let px_y = y as f32 + 0.5;
            let mut best = f32::MAX;
            for stroke_pts in strokes {
                for pair in stroke_pts.windows(2) {
                    let (ax, ay) = pair[0];
                    let (bx, by) = pair[1];
                    best = best.min(dist_seg(
                        px_x,
                        px_y,
                        (ax as f32 * scale).round(),
                        (ay as f32 * scale).round(),
                        (bx as f32 * scale).round(),
                        (by as f32 * scale).round(),
                    ));
                }
                if stroke_pts.len() == 1 {
                    let (ax, ay) = stroke_pts[0];
                    let dx = px_x - (ax as f32 * scale).round();
                    let dy = px_y - (ay as f32 * scale).round();
                    best = best.min((dx * dx + dy * dy).sqrt());
                }
            }
            let coverage = ((radius + 0.5 - best) * 255.0).clamp(0.0, 255.0) as u8;
            if coverage > 0 {
                canvas[(y * canvas_w + x) as usize] = coverage;
            }
        }
    }
    let mut min_x = canvas_w;
    let mut max_x = -1;
    for y in 0..height {
        for x in 0..canvas_w {
            if canvas[(y * canvas_w + x) as usize] >= 16 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
            }
        }
    }
    if max_x < min_x {
        let advance = if mono { mono_advance } else { space_advance };
        return GlyphBitmap {
            width: advance.max(1),
            height,
            advance,
            coverage: vec![0; (advance.max(1) * height) as usize],
        };
    }
    let ink_w = max_x - min_x + 1;
    let advance = if mono {
        mono_advance.max(ink_w + 1)
    } else {
        (ink_w + 1).max(3)
    };
    let width = advance;
    let mut coverage = vec![0_u8; (width * height) as usize];
    let dest_x = if mono {
        ((advance - ink_w) / 2).max(0)
    } else {
        0
    };
    for y in 0..height {
        for x in 0..ink_w {
            let src = (y * canvas_w + min_x + x) as usize;
            let dst_x = dest_x + x;
            if dst_x < width {
                coverage[(y * width + dst_x) as usize] = canvas[src];
            }
        }
    }
    GlyphBitmap {
        width,
        height,
        advance,
        coverage,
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

fn glyph_data(ch: char) -> (&'static [&'static [(i8, i8)]], i32) {
    match ch {
        ' ' => (&[], 32),
        '!' => (&[&[(50, 18), (50, 62)], &[(50, 74), (50, 80)]], 36),
        '"' => (&[&[(38, 18), (38, 36)], &[(62, 18), (62, 36)]], 48),
        '#' => (
            &[
                &[(32, 28), (28, 78)],
                &[(68, 28), (64, 78)],
                &[(22, 42), (82, 42)],
                &[(18, 62), (78, 62)],
            ],
            78,
        ),
        '$' => (
            &[
                &[(50, 12), (50, 88)],
                &[
                    (68, 28),
                    (58, 20),
                    (40, 22),
                    (32, 32),
                    (34, 44),
                    (50, 50),
                    (66, 56),
                    (68, 70),
                    (58, 80),
                    (36, 78),
                    (30, 70),
                ],
            ],
            64,
        ),
        '%' => (
            &[
                &[(22, 28), (38, 28), (38, 44), (22, 44), (22, 28)],
                &[(62, 56), (78, 56), (78, 72), (62, 72), (62, 56)],
                &[(72, 22), (28, 80)],
            ],
            82,
        ),
        '&' => (
            &[&[
                (70, 78),
                (38, 42),
                (40, 28),
                (54, 20),
                (66, 30),
                (62, 42),
                (36, 62),
                (34, 74),
                (46, 82),
                (70, 70),
            ]],
            74,
        ),
        '\'' => (&[&[(50, 18), (50, 38)]], 28),
        '(' => (&[&[(62, 16), (42, 36), (42, 64), (62, 84)]], 40),
        ')' => (&[&[(38, 16), (58, 36), (58, 64), (38, 84)]], 40),
        '*' => (
            &[
                &[(50, 28), (50, 56)],
                &[(36, 34), (64, 50)],
                &[(64, 34), (36, 50)],
            ],
            52,
        ),
        '+' => (&[&[(50, 32), (50, 72)], &[(30, 52), (70, 52)]], 62),
        ',' => (&[&[(52, 70), (46, 88)]], 32),
        '-' => (&[&[(28, 52), (72, 52)]], 52),
        '.' => (&[&[(50, 74), (50, 80)]], 32),
        '/' => (&[&[(68, 18), (32, 82)]], 48),
        '0' => (
            &[&[
                (50, 20),
                (32, 28),
                (26, 50),
                (32, 72),
                (50, 80),
                (68, 72),
                (74, 50),
                (68, 28),
                (50, 20),
            ]],
            64,
        ),
        '1' => (
            &[&[(38, 32), (50, 20), (50, 80)], &[(36, 80), (64, 80)]],
            64,
        ),
        '2' => (
            &[&[
                (30, 32),
                (38, 22),
                (62, 22),
                (70, 32),
                (68, 44),
                (32, 78),
                (72, 78),
            ]],
            64,
        ),
        '3' => (
            &[&[
                (32, 24),
                (66, 24),
                (48, 48),
                (66, 50),
                (72, 62),
                (64, 78),
                (36, 78),
                (30, 68),
            ]],
            64,
        ),
        '4' => (&[&[(58, 80), (58, 20), (28, 58), (74, 58)]], 64),
        '5' => (
            &[&[
                (68, 22),
                (34, 22),
                (32, 46),
                (58, 44),
                (70, 54),
                (68, 70),
                (52, 80),
                (32, 74),
            ]],
            64,
        ),
        '6' => (
            &[&[
                (64, 24),
                (40, 28),
                (30, 48),
                (32, 70),
                (48, 80),
                (66, 72),
                (68, 58),
                (54, 48),
                (34, 52),
            ]],
            64,
        ),
        '7' => (&[&[(28, 22), (72, 22), (42, 80)]], 64),
        '8' => (
            &[
                &[
                    (50, 20),
                    (34, 28),
                    (34, 42),
                    (50, 50),
                    (66, 42),
                    (66, 28),
                    (50, 20),
                ],
                &[
                    (50, 50),
                    (32, 58),
                    (32, 72),
                    (50, 80),
                    (68, 72),
                    (68, 58),
                    (50, 50),
                ],
            ],
            64,
        ),
        '9' => (
            &[&[
                (36, 76),
                (60, 72),
                (70, 52),
                (68, 30),
                (52, 20),
                (34, 28),
                (32, 44),
                (46, 54),
                (68, 48),
            ]],
            64,
        ),
        ':' => (&[&[(50, 38), (50, 44)], &[(50, 70), (50, 76)]], 32),
        ';' => (&[&[(50, 38), (50, 44)], &[(52, 70), (46, 86)]], 32),
        '<' => (&[&[(68, 28), (32, 52), (68, 76)]], 56),
        '=' => (&[&[(28, 42), (72, 42)], &[(28, 62), (72, 62)]], 62),
        '>' => (&[&[(32, 28), (68, 52), (32, 76)]], 56),
        '?' => (
            &[
                &[
                    (32, 32),
                    (40, 22),
                    (62, 22),
                    (70, 34),
                    (62, 46),
                    (50, 54),
                    (50, 62),
                ],
                &[(50, 74), (50, 80)],
            ],
            58,
        ),
        '@' => (
            &[&[
                (62, 50),
                (50, 42),
                (40, 50),
                (50, 58),
                (62, 50),
                (64, 36),
                (50, 26),
                (32, 36),
                (28, 54),
                (36, 72),
                (58, 76),
                (72, 64),
            ]],
            82,
        ),
        'A' => (
            &[&[(22, 80), (50, 20), (78, 80)], &[(34, 56), (66, 56)]],
            72,
        ),
        'B' => (
            &[
                &[(28, 20), (28, 80)],
                &[(28, 20), (58, 20), (70, 30), (70, 42), (58, 50), (28, 50)],
                &[(28, 50), (62, 50), (74, 60), (74, 72), (60, 80), (28, 80)],
            ],
            70,
        ),
        'C' => (
            &[&[
                (72, 32),
                (60, 22),
                (40, 22),
                (28, 36),
                (28, 64),
                (40, 78),
                (60, 78),
                (72, 68),
            ]],
            70,
        ),
        'D' => (
            &[
                &[(28, 20), (28, 80)],
                &[(28, 20), (54, 20), (72, 36), (72, 64), (54, 80), (28, 80)],
            ],
            72,
        ),
        'E' => (
            &[
                &[(30, 20), (30, 80)],
                &[(30, 20), (72, 20)],
                &[(30, 50), (64, 50)],
                &[(30, 80), (72, 80)],
            ],
            66,
        ),
        'F' => (
            &[
                &[(30, 20), (30, 80)],
                &[(30, 20), (72, 20)],
                &[(30, 50), (62, 50)],
            ],
            64,
        ),
        'G' => (
            &[&[
                (72, 32),
                (60, 22),
                (40, 22),
                (28, 36),
                (28, 64),
                (40, 78),
                (62, 78),
                (72, 66),
                (72, 52),
                (54, 52),
            ]],
            74,
        ),
        'H' => (
            &[
                &[(28, 20), (28, 80)],
                &[(72, 20), (72, 80)],
                &[(28, 50), (72, 50)],
            ],
            76,
        ),
        'I' => (
            &[
                &[(50, 20), (50, 80)],
                &[(36, 20), (64, 20)],
                &[(36, 80), (64, 80)],
            ],
            44,
        ),
        'J' => (&[&[(64, 20), (64, 66), (54, 80), (38, 80), (30, 70)]], 58),
        'K' => (
            &[&[(28, 20), (28, 80)], &[(72, 20), (28, 52), (74, 80)]],
            70,
        ),
        'L' => (&[&[(30, 20), (30, 80)], &[(30, 80), (72, 80)]], 62),
        'M' => (&[&[(22, 80), (22, 20), (50, 56), (78, 20), (78, 80)]], 84),
        'N' => (&[&[(26, 80), (26, 20), (74, 80), (74, 20)]], 76),
        'O' => (
            &[&[
                (50, 20),
                (32, 28),
                (26, 50),
                (32, 72),
                (50, 80),
                (68, 72),
                (74, 50),
                (68, 28),
                (50, 20),
            ]],
            76,
        ),
        'P' => (
            &[
                &[(28, 20), (28, 80)],
                &[(28, 20), (60, 20), (72, 32), (72, 44), (60, 54), (28, 54)],
            ],
            68,
        ),
        'Q' => (
            &[
                &[
                    (50, 20),
                    (32, 28),
                    (26, 50),
                    (32, 72),
                    (50, 80),
                    (68, 72),
                    (74, 50),
                    (68, 28),
                    (50, 20),
                ],
                &[(54, 62), (76, 84)],
            ],
            76,
        ),
        'R' => (
            &[
                &[(28, 20), (28, 80)],
                &[(28, 20), (60, 20), (72, 32), (72, 44), (58, 54), (28, 54)],
                &[(50, 54), (74, 80)],
            ],
            72,
        ),
        'S' => (
            &[&[
                (70, 30),
                (58, 22),
                (40, 22),
                (30, 32),
                (34, 44),
                (50, 50),
                (66, 56),
                (70, 68),
                (58, 80),
                (38, 80),
                (28, 70),
            ]],
            66,
        ),
        'T' => (&[&[(24, 20), (76, 20)], &[(50, 20), (50, 80)]], 68),
        'U' => (
            &[&[(28, 20), (28, 62), (38, 78), (62, 78), (72, 62), (72, 20)]],
            74,
        ),
        'V' => (&[&[(22, 20), (50, 80), (78, 20)]], 72),
        'W' => (&[&[(14, 20), (32, 80), (50, 40), (68, 80), (86, 20)]], 92),
        'X' => (&[&[(24, 20), (76, 80)], &[(76, 20), (24, 80)]], 70),
        'Y' => (
            &[&[(22, 20), (50, 50), (78, 20)], &[(50, 50), (50, 80)]],
            70,
        ),
        'Z' => (&[&[(26, 20), (74, 20), (26, 80), (74, 80)]], 68),
        '[' => (&[&[(60, 16), (40, 16), (40, 84), (60, 84)]], 40),
        '\\' => (&[&[(32, 18), (68, 82)]], 48),
        ']' => (&[&[(40, 16), (60, 16), (60, 84), (40, 84)]], 40),
        '^' => (&[&[(28, 48), (50, 22), (72, 48)]], 58),
        '_' => (&[&[(18, 88), (82, 88)]], 62),
        '`' => (&[&[(42, 18), (58, 32)]], 32),
        'a' => (
            &[
                &[(66, 42), (66, 80)],
                &[
                    (66, 48),
                    (54, 40),
                    (38, 42),
                    (30, 54),
                    (32, 70),
                    (44, 80),
                    (60, 74),
                ],
            ],
            60,
        ),
        'b' => (
            &[
                &[(30, 18), (30, 80)],
                &[
                    (30, 48),
                    (42, 40),
                    (60, 42),
                    (68, 54),
                    (66, 70),
                    (54, 80),
                    (38, 76),
                    (30, 66),
                ],
            ],
            62,
        ),
        'c' => (
            &[&[
                (66, 48),
                (54, 40),
                (38, 42),
                (30, 56),
                (32, 72),
                (46, 80),
                (62, 74),
            ]],
            56,
        ),
        'd' => (
            &[
                &[(68, 18), (68, 80)],
                &[
                    (68, 48),
                    (56, 40),
                    (38, 42),
                    (30, 54),
                    (32, 70),
                    (44, 80),
                    (60, 74),
                ],
            ],
            62,
        ),
        'e' => (
            &[&[
                (30, 58),
                (68, 58),
                (66, 46),
                (52, 40),
                (36, 44),
                (30, 58),
                (34, 72),
                (50, 80),
                (66, 72),
            ]],
            58,
        ),
        'f' => (
            &[
                &[(62, 20), (50, 20), (42, 28), (42, 80)],
                &[(30, 42), (58, 42)],
            ],
            44,
        ),
        'g' => (
            &[
                &[(66, 42), (66, 86), (54, 96), (36, 92)],
                &[
                    (66, 48),
                    (54, 40),
                    (38, 42),
                    (30, 54),
                    (32, 70),
                    (44, 80),
                    (60, 74),
                ],
            ],
            62,
        ),
        'h' => (
            &[
                &[(30, 18), (30, 80)],
                &[(30, 52), (42, 42), (60, 42), (68, 52), (68, 80)],
            ],
            62,
        ),
        'i' => (&[&[(50, 42), (50, 80)], &[(50, 24), (50, 30)]], 32),
        'j' => (
            &[
                &[(54, 42), (54, 86), (44, 96), (32, 90)],
                &[(54, 24), (54, 30)],
            ],
            36,
        ),
        'k' => (
            &[&[(30, 18), (30, 80)], &[(64, 42), (30, 62), (66, 80)]],
            58,
        ),
        'l' => (&[&[(42, 18), (50, 18), (50, 80), (60, 80)]], 36),
        'm' => (
            &[
                &[(24, 42), (24, 80)],
                &[(24, 52), (34, 42), (46, 42), (52, 52), (52, 80)],
                &[(52, 52), (62, 42), (74, 42), (80, 52), (80, 80)],
            ],
            86,
        ),
        'n' => (
            &[
                &[(30, 42), (30, 80)],
                &[(30, 52), (42, 42), (60, 42), (68, 52), (68, 80)],
            ],
            62,
        ),
        'o' => (
            &[&[
                (50, 40),
                (34, 46),
                (28, 60),
                (34, 74),
                (50, 80),
                (66, 74),
                (72, 60),
                (66, 46),
                (50, 40),
            ]],
            62,
        ),
        'p' => (
            &[
                &[(30, 42), (30, 96)],
                &[
                    (30, 48),
                    (42, 40),
                    (60, 42),
                    (68, 54),
                    (66, 70),
                    (54, 80),
                    (38, 76),
                    (30, 66),
                ],
            ],
            62,
        ),
        'q' => (
            &[
                &[(68, 42), (68, 96)],
                &[
                    (68, 48),
                    (56, 40),
                    (38, 42),
                    (30, 54),
                    (32, 70),
                    (44, 80),
                    (60, 74),
                ],
            ],
            62,
        ),
        'r' => (
            &[&[(34, 42), (34, 80)], &[(34, 54), (46, 42), (62, 42)]],
            46,
        ),
        's' => (
            &[&[
                (64, 48),
                (52, 40),
                (38, 42),
                (34, 52),
                (46, 58),
                (60, 64),
                (64, 74),
                (50, 80),
                (34, 74),
            ]],
            54,
        ),
        't' => (
            &[
                &[(42, 26), (42, 70), (52, 80), (64, 76)],
                &[(30, 42), (60, 42)],
            ],
            44,
        ),
        'u' => (
            &[&[(30, 42), (30, 68), (40, 80), (58, 80), (68, 68), (68, 42)]],
            62,
        ),
        'v' => (&[&[(26, 42), (50, 80), (74, 42)]], 60),
        'w' => (&[&[(16, 42), (32, 80), (50, 52), (68, 80), (84, 42)]], 82),
        'x' => (&[&[(28, 42), (72, 80)], &[(72, 42), (28, 80)]], 58),
        'y' => (
            &[
                &[(26, 42), (50, 78), (74, 42)],
                &[(50, 78), (40, 96), (28, 92)],
            ],
            60,
        ),
        'z' => (&[&[(30, 42), (70, 42), (30, 80), (70, 80)]], 56),
        '{' => (
            &[&[
                (62, 16),
                (50, 16),
                (44, 28),
                (50, 48),
                (38, 52),
                (50, 56),
                (44, 76),
                (50, 84),
                (62, 84),
            ]],
            42,
        ),
        '|' => (&[&[(50, 16), (50, 86)]], 28),
        '}' => (
            &[&[
                (38, 16),
                (50, 16),
                (56, 28),
                (50, 48),
                (62, 52),
                (50, 56),
                (56, 76),
                (50, 84),
                (38, 84),
            ]],
            42,
        ),
        '~' => (&[&[(24, 52), (38, 42), (62, 62), (76, 52)]], 62),
        _ => (&[&[(28, 22), (72, 22), (72, 80), (28, 80), (28, 22)]], 64),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_covers_letters_digits_and_spanish_accents() {
        for ch in "ABCXYZabcxyz0123456789+-:/._".chars() {
            let glyph = raster(ch, 13, false);
            assert!(
                glyph.coverage.iter().any(|v| *v > 0),
                "missing outline for {ch:?}"
            );
        }
        assert_eq!(normalize('á'), 'a');
        assert_eq!(normalize('Ñ'), 'N');
        let a = raster('A', 15, false);
        assert!(a.coverage.iter().any(|v| *v > 0));
        if freetype::available() {
            let accent = raster('á', 16, false);
            assert!(accent.coverage.iter().any(|v| *v > 0));
        }
        let biblioteca = "Biblioteca";
        let audio = "Audio";
        assert!(text_width(biblioteca, 15, false) > text_width(audio, 15, false));
        let mut previous = 0;
        for ch in biblioteca.chars() {
            let glyph = raster(ch, 15, false);
            assert!(glyph.advance >= 3);
            previous += glyph.advance;
        }
        assert_eq!(previous, text_width(biblioteca, 15, false));
        let mono = raster('8', 12, true);
        let mono2 = raster('1', 12, true);
        assert_eq!(mono.advance, mono2.advance);
        assert!(glyph('A').iter().any(|row| *row != 0));
    }
}
