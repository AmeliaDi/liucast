//! Single-scale preview blit into a physical monitor rectangle.
//!
//! The engine snapshot may already be capped; this path scales that bitmap
//! once into the destination well. It never nearest-neighbour stretches a
//! previously scaled thumbnail.

/// How the source frame sits inside the monitor well.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PreviewFit {
    /// Letterbox / pillarbox, preserving aspect.
    Fit,
    /// 1:1 when the source fits; otherwise the same as [`PreviewFit::Fit`].
    OneToOne,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DestRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Compute the destination rectangle of a source frame inside `well`.
pub(crate) fn fit_rect(well: DestRect, src_w: u32, src_h: u32, mode: PreviewFit) -> DestRect {
    if well.w <= 0 || well.h <= 0 || src_w == 0 || src_h == 0 {
        return DestRect {
            x: well.x,
            y: well.y,
            w: 0,
            h: 0,
        };
    }
    if mode == PreviewFit::OneToOne && src_w as i32 <= well.w && src_h as i32 <= well.h {
        let w = src_w as i32;
        let h = src_h as i32;
        return DestRect {
            x: well.x + (well.w - w) / 2,
            y: well.y + (well.h - h) / 2,
            w,
            h,
        };
    }
    let scale = (well.w as f32 / src_w as f32).min(well.h as f32 / src_h as f32);
    let w = ((src_w as f32 * scale).round() as i32).clamp(1, well.w);
    let h = ((src_h as f32 * scale).round() as i32).clamp(1, well.h);
    DestRect {
        x: well.x + (well.w - w) / 2,
        y: well.y + (well.h - h) / 2,
        w,
        h,
    }
}

/// Blit `src` into `dst_pixels` with one scale step. Uses a box filter when
/// shrinking and bilinear when enlarging, so a 320 px snapshot is not
/// nearest-neighbour stretched and then stretched again by the compositor.
#[allow(clippy::too_many_arguments)]
pub(crate) fn blit_preview_physical(
    dst_pixels: &mut [u32],
    dst_width: usize,
    dst_height: usize,
    well: DestRect,
    src_w: u32,
    src_h: u32,
    src: &[u32],
    mode: PreviewFit,
    letterbox: u32,
) {
    if dst_width == 0 || dst_height == 0 || dst_pixels.len() < dst_width * dst_height {
        return;
    }
    fill_rect(dst_pixels, dst_width, dst_height, well, letterbox);
    if src_w == 0 || src_h == 0 || src.len() < (src_w as usize) * (src_h as usize) {
        return;
    }
    let dest = fit_rect(well, src_w, src_h, mode);
    if dest.w <= 0 || dest.h <= 0 {
        return;
    }
    if dest.w == src_w as i32 && dest.h == src_h as i32 {
        copy_1to1(dst_pixels, dst_width, dst_height, dest, src_w, src);
        return;
    }
    let shrinking = dest.w < src_w as i32 || dest.h < src_h as i32;
    for row in 0..dest.h {
        let dy = dest.y + row;
        if dy < 0 || dy >= dst_height as i32 {
            continue;
        }
        for col in 0..dest.w {
            let dx = dest.x + col;
            if dx < 0 || dx >= dst_width as i32 {
                continue;
            }
            let color = if shrinking {
                sample_box(src, src_w, src_h, col, row, dest.w, dest.h)
            } else {
                sample_bilinear(src, src_w, src_h, col, row, dest.w, dest.h)
            };
            dst_pixels[dy as usize * dst_width + dx as usize] = color;
        }
    }
}

/// Scale a packed RGB bitmap into `dest` without touching pixels outside it.
#[allow(clippy::too_many_arguments)]
#[allow(dead_code)]
pub(crate) fn blit_scaled(
    dst_pixels: &mut [u32],
    dst_width: usize,
    dst_height: usize,
    dest: DestRect,
    src_w: u32,
    src_h: u32,
    src: &[u32],
) {
    blit_preview_physical(
        dst_pixels,
        dst_width,
        dst_height,
        dest,
        src_w,
        src_h,
        src,
        PreviewFit::Fit,
        0x0011_1111,
    );
}

fn fill_rect(pixels: &mut [u32], width: usize, height: usize, rect: DestRect, color: u32) {
    if rect.w <= 0 || rect.h <= 0 {
        return;
    }
    let x0 = rect.x.clamp(0, width as i32) as usize;
    let y0 = rect.y.clamp(0, height as i32) as usize;
    let x1 = rect.x.saturating_add(rect.w).clamp(0, width as i32) as usize;
    let y1 = rect.y.saturating_add(rect.h).clamp(0, height as i32) as usize;
    for row in y0..y1 {
        pixels[row * width + x0..row * width + x1].fill(color);
    }
}

fn copy_1to1(
    dst: &mut [u32],
    dst_width: usize,
    dst_height: usize,
    dest: DestRect,
    src_w: u32,
    src: &[u32],
) {
    for row in 0..dest.h {
        let dy = dest.y + row;
        if dy < 0 || dy >= dst_height as i32 {
            continue;
        }
        for col in 0..dest.w {
            let dx = dest.x + col;
            if dx < 0 || dx >= dst_width as i32 {
                continue;
            }
            dst[dy as usize * dst_width + dx as usize] =
                src[row as usize * src_w as usize + col as usize];
        }
    }
}

fn sample_box(
    src: &[u32],
    src_w: u32,
    src_h: u32,
    col: i32,
    row: i32,
    dest_w: i32,
    dest_h: i32,
) -> u32 {
    let x0 = (col as u32 * src_w) / dest_w as u32;
    let y0 = (row as u32 * src_h) / dest_h as u32;
    let x1 = (((col + 1) as u32 * src_w) / dest_w as u32)
        .max(x0 + 1)
        .min(src_w);
    let y1 = (((row + 1) as u32 * src_h) / dest_h as u32)
        .max(y0 + 1)
        .min(src_h);
    let mut r = 0_u32;
    let mut g = 0_u32;
    let mut b = 0_u32;
    let mut n = 0_u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let pixel = src[(y * src_w + x) as usize];
            r += (pixel >> 16) & 0xff;
            g += (pixel >> 8) & 0xff;
            b += pixel & 0xff;
            n += 1;
        }
    }
    if n == 0 {
        return 0;
    }
    ((r / n) << 16) | ((g / n) << 8) | (b / n)
}

fn sample_bilinear(
    src: &[u32],
    src_w: u32,
    src_h: u32,
    col: i32,
    row: i32,
    dest_w: i32,
    dest_h: i32,
) -> u32 {
    let fx = (col as f32 + 0.5) * src_w as f32 / dest_w as f32 - 0.5;
    let fy = (row as f32 + 0.5) * src_h as f32 / dest_h as f32 - 0.5;
    let x0 = fx.floor() as i32;
    let y0 = fy.floor() as i32;
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let p00 = sample_nn(src, src_w, src_h, x0, y0);
    let p10 = sample_nn(src, src_w, src_h, x0 + 1, y0);
    let p01 = sample_nn(src, src_w, src_h, x0, y0 + 1);
    let p11 = sample_nn(src, src_w, src_h, x0 + 1, y0 + 1);
    mix(mix(p00, p10, tx), mix(p01, p11, tx), ty)
}

fn sample_nn(src: &[u32], src_w: u32, src_h: u32, x: i32, y: i32) -> u32 {
    let x = x.clamp(0, src_w as i32 - 1) as u32;
    let y = y.clamp(0, src_h as i32 - 1) as u32;
    src[(y * src_w + x) as usize]
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let lerp = |shift: u32| {
        let ca = ((a >> shift) & 0xff) as f32;
        let cb = ((b >> shift) & 0xff) as f32;
        (ca + (cb - ca) * t).round().clamp(0.0, 255.0) as u32
    };
    (lerp(16) << 16) | (lerp(8) << 8) | lerp(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_to_one_copies_without_filtering() {
        let src = [0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0x00ff_ffff];
        let mut dst = vec![0_u32; 16];
        blit_preview_physical(
            &mut dst,
            4,
            4,
            DestRect {
                x: 0,
                y: 0,
                w: 4,
                h: 4,
            },
            2,
            2,
            &src,
            PreviewFit::OneToOne,
            0x0011_1111,
        );
        assert_eq!(dst[4 + 1], 0x00ff_0000);
        assert_eq!(dst[4 + 2], 0x0000_ff00);
        assert_eq!(dst[2 * 4 + 1], 0x0000_00ff);
        assert_eq!(dst[2 * 4 + 2], 0x00ff_ffff);
        assert_eq!(dst[0], 0x0011_1111);
    }

    #[test]
    fn fit_letterboxes_and_does_not_double_scale() {
        let src = vec![0x00aa_bbcc; 4];
        let dest = fit_rect(
            DestRect {
                x: 0,
                y: 0,
                w: 16,
                h: 10,
            },
            2,
            2,
            PreviewFit::Fit,
        );
        assert_eq!(dest.w, 10);
        assert_eq!(dest.h, 10);
        assert_eq!(dest.x, 3);
        let mut pixels = vec![0_u32; 16 * 10];
        blit_preview_physical(
            &mut pixels,
            16,
            10,
            DestRect {
                x: 0,
                y: 0,
                w: 16,
                h: 10,
            },
            2,
            2,
            &src,
            PreviewFit::Fit,
            0x0011_1111,
        );
        assert_eq!(pixels[0], 0x0011_1111);
        assert_eq!(pixels[5 * 16 + 8], 0x00aa_bbcc);
    }
}
