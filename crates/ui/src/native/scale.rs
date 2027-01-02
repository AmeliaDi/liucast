//! Logical-to-physical UI scale for sharp HiDPI raster.
//!
//! Layout stays in logical pixels. Backends query the host scale, snap it to
//! 100 / 125 / 150 / 175 / 200, and present a physical framebuffer. Text,
//! icons and preview blit consume physical pixels. The 1× framebuffer is never
//! upscaled.

use std::sync::atomic::{AtomicU16, Ordering};

/// Allowed UI scale steps, matching the rebuild spec.
pub(crate) const STEPS: [u16; 5] = [100, 125, 150, 175, 200];

static ACTIVE: AtomicU16 = AtomicU16::new(100);

/// Snap a raw percent onto the supported 100–200 scale.
pub(crate) fn snap(percent: u16) -> u16 {
    let clamped = percent.clamp(100, 200);
    let mut best = STEPS[0];
    let mut best_delta = u16::MAX;
    for step in STEPS {
        let delta = clamped.abs_diff(step);
        if delta < best_delta {
            best = step;
            best_delta = delta;
        }
    }
    best
}

/// Convert a reported DPI value (96 = 100 %) into a snapped scale.
pub(crate) fn from_dpi(dpi: u32) -> u16 {
    if dpi == 0 {
        return 100;
    }
    snap(((dpi * 100) / 96) as u16)
}

/// Convert an integer buffer scale (1 = 100 %, 2 = 200 %) into UI scale.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn from_buffer_scale(factor: i32) -> u16 {
    snap((factor.max(1) as u16).saturating_mul(100))
}

pub(crate) fn set_percent(percent: u16) {
    ACTIVE.store(snap(percent), Ordering::Relaxed);
}

pub(crate) fn percent() -> u16 {
    ACTIVE.load(Ordering::Relaxed)
}

/// Map a logical length onto the physical pixel grid.
pub(crate) fn to_physical(logical: i32) -> i32 {
    let scale = i32::from(percent());
    ((i64::from(logical) * i64::from(scale) + 50) / 100) as i32
}

pub(crate) fn to_physical_usize(logical: usize) -> usize {
    to_physical(logical as i32).max(0) as usize
}

/// Map a physical pointer coordinate back to logical layout space.
#[allow(dead_code)]
pub(crate) fn to_logical(physical: i32) -> i32 {
    let scale = i32::from(percent()).max(1);
    ((i64::from(physical) * 100) / i64::from(scale)) as i32
}

pub(crate) fn physical_size(logical_w: usize, logical_h: usize) -> (usize, usize) {
    (
        to_physical_usize(logical_w).max(1),
        to_physical_usize(logical_h).max(1),
    )
}

/// Read an explicit process override, then desktop scale environment vars.
pub(crate) fn from_environment() -> Option<u16> {
    if let Ok(value) = std::env::var("LIUCAST_UI_SCALE") {
        if let Ok(parsed) = value.parse::<u16>() {
            return Some(snap(parsed));
        }
    }
    if let Ok(value) = std::env::var("GDK_SCALE") {
        if let Ok(parsed) = value.parse::<f32>() {
            return Some(snap((parsed * 100.0).round() as u16));
        }
    }
    if let Ok(value) = std::env::var("QT_SCALE_FACTOR") {
        if let Ok(parsed) = value.parse::<f32>() {
            return Some(snap((parsed * 100.0).round() as u16));
        }
    }
    None
}

/// Parse `Xft.dpi` from an X resource manager string.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn dpi_from_xrm(resources: &str) -> Option<u32> {
    for line in resources.lines() {
        let line = line.trim();
        let Some(rest) = line
            .strip_prefix("Xft.dpi:")
            .or_else(|| line.strip_prefix("Xft.dpi :"))
        else {
            continue;
        };
        if let Ok(dpi) = rest.trim().parse::<f32>() {
            if dpi.is_finite() && dpi > 0.0 {
                return Some(dpi.round() as u32);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snaps_to_supported_steps_and_maps_dpi() {
        assert_eq!(snap(100), 100);
        assert_eq!(snap(112), 100);
        assert_eq!(snap(113), 125);
        assert_eq!(snap(150), 150);
        assert_eq!(snap(188), 200);
        assert_eq!(snap(240), 200);
        assert_eq!(from_dpi(96), 100);
        assert_eq!(from_dpi(120), 125);
        assert_eq!(from_dpi(144), 150);
        assert_eq!(from_dpi(168), 175);
        assert_eq!(from_dpi(192), 200);
        assert_eq!(from_buffer_scale(2), 200);
        assert_eq!(
            dpi_from_xrm("Xft.dpi:\t144\nXft.antialias:\t1\n"),
            Some(144)
        );
    }

    #[test]
    fn physical_logical_round_trip_stays_on_the_pixel_grid() {
        set_percent(150);
        assert_eq!(percent(), 150);
        assert_eq!(to_physical(100), 150);
        assert_eq!(to_logical(150), 100);
        assert_eq!(physical_size(1280, 720), (1920, 1080));
        set_percent(100);
        assert_eq!(to_physical(36), 36);
    }
}
