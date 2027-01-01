//! DRM/KMS fallback capture for a bare console or when the Wayland portal is
//! unavailable. It snapshots the active CRTC framebuffer mapping. A compositor
//! holding DRM master (KWin/GNOME) may deny framebuffer handles; in that case
//! the backend fails closed with an explicit error instead of returning fake
//! pixels.

use std::ffi::{c_char, c_int, c_ulong, c_void};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::ptr;
use std::thread;
use std::time::{Duration, Instant};

use liucast_codec::{PixelFormat, RawVideoFrame};

use crate::{CaptureError, VideoCaptureSettings, VideoCaptureSource};

const DRM_IOCTL_MODE_GETRESOURCES: c_ulong = 0xC040_64A0;
const DRM_IOCTL_MODE_GETCRTC: c_ulong = 0xC068_64A1;
const DRM_IOCTL_MODE_GETFB2: c_ulong = 0xC064_64CE;
const DRM_IOCTL_PRIME_HANDLE_TO_FD: c_ulong = 0xC00C_642D;

const DRM_MODE_FB_MODIFIERS: u32 = 1 << 1;
const DRM_FORMAT_MOD_LINEAR: u64 = 0;

const PROT_READ: c_int = 1;
const MAP_SHARED: c_int = 1;

const DRM_FORMAT_XRGB8888: u32 = 0x3432_5258; // X R 2 4
const DRM_FORMAT_ARGB8888: u32 = 0x3432_5241; // A R 2 4
const DRM_FORMAT_XBGR8888: u32 = 0x3432_4258; // X B 2 4
const DRM_FORMAT_ABGR8888: u32 = 0x3432_4241; // A B 2 4

extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    fn mmap(
        addr: *mut c_void,
        length: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: i64,
    ) -> *mut c_void;
    fn munmap(addr: *mut c_void, length: usize) -> c_int;
    fn close(fd: c_int) -> c_int;
}

#[repr(C)]
struct DrmModeModeInfo {
    clock: u32,
    hdisplay: u16,
    hsync_start: u16,
    hsync_end: u16,
    htotal: u16,
    hskew: u16,
    vdisplay: u16,
    vsync_start: u16,
    vsync_end: u16,
    vtotal: u16,
    vscan: u16,
    vrefresh: u32,
    flags: u32,
    type_: u32,
    name: [c_char; 32],
}

#[repr(C)]
struct DrmModeCardRes {
    fb_id_ptr: *mut u32,
    crtc_id_ptr: *mut u32,
    connector_id_ptr: *mut u32,
    encoder_id_ptr: *mut u32,
    count_fbs: u32,
    count_crtcs: u32,
    count_connectors: u32,
    count_encoders: u32,
    min_width: u32,
    max_width: u32,
    min_height: u32,
    max_height: u32,
}

#[repr(C)]
struct DrmModeCrtc {
    set_connectors_ptr: *mut u32,
    count_connectors: u32,
    crtc_id: u32,
    fb_id: u32,
    x: u32,
    y: u32,
    gamma_size: u32,
    mode_valid: u32,
    mode: DrmModeModeInfo,
}

#[repr(C)]
struct DrmModeFbCmd2 {
    fb_id: u32,
    width: u32,
    height: u32,
    pixel_format: u32,
    flags: u32,
    handles: [u32; 4],
    pitches: [u32; 4],
    offsets: [u32; 4],
    modifier: [u64; 4],
}

#[repr(C)]
struct DrmPrimeHandle {
    handle: u32,
    flags: u32,
    fd: c_int,
}

fn zeroed_card_res() -> DrmModeCardRes {
    DrmModeCardRes {
        fb_id_ptr: ptr::null_mut(),
        crtc_id_ptr: ptr::null_mut(),
        connector_id_ptr: ptr::null_mut(),
        encoder_id_ptr: ptr::null_mut(),
        count_fbs: 0,
        count_crtcs: 0,
        count_connectors: 0,
        count_encoders: 0,
        min_width: 0,
        max_width: 0,
        min_height: 0,
        max_height: 0,
    }
}

fn zeroed_crtc() -> DrmModeCrtc {
    DrmModeCrtc {
        set_connectors_ptr: ptr::null_mut(),
        count_connectors: 0,
        crtc_id: 0,
        fb_id: 0,
        x: 0,
        y: 0,
        gamma_size: 0,
        mode_valid: 0,
        mode: DrmModeModeInfo {
            clock: 0,
            hdisplay: 0,
            hsync_start: 0,
            hsync_end: 0,
            htotal: 0,
            hskew: 0,
            vdisplay: 0,
            vsync_start: 0,
            vsync_end: 0,
            vtotal: 0,
            vscan: 0,
            vrefresh: 0,
            flags: 0,
            type_: 0,
            name: [0; 32],
        },
    }
}

fn zeroed_fb2() -> DrmModeFbCmd2 {
    DrmModeFbCmd2 {
        fb_id: 0,
        width: 0,
        height: 0,
        pixel_format: 0,
        flags: 0,
        handles: [0; 4],
        pitches: [0; 4],
        offsets: [0; 4],
        modifier: [0; 4],
    }
}

fn pixel_format_for_drm(fourcc: u32) -> Option<PixelFormat> {
    match fourcc {
        DRM_FORMAT_XRGB8888 => Some(PixelFormat::Bgrx8),
        DRM_FORMAT_ARGB8888 => Some(PixelFormat::Bgra8),
        DRM_FORMAT_XBGR8888 => Some(PixelFormat::Rgbx8),
        DRM_FORMAT_ABGR8888 => Some(PixelFormat::Rgba8),
        _ => None,
    }
}

struct MappedFramebuffer {
    address: usize,
    length: usize,
    width: u32,
    height: u32,
    stride: usize,
    format: PixelFormat,
}

fn map_active_framebuffer(path: &Path) -> Result<MappedFramebuffer, String> {
    let file = File::options()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|error| format!("open {}: {error}", path.display()))?;
    let fd = file.as_raw_fd();
    let mut resources = zeroed_card_res();
    // SAFETY: request matches drm_mode_card_res and pointer is valid.
    let status = unsafe { ioctl(fd, DRM_IOCTL_MODE_GETRESOURCES, &mut resources) };
    if status < 0 {
        return Err(format!(
            "GETRESOURCES on {}: {}",
            path.display(),
            std::io::Error::last_os_error()
        ));
    }
    if resources.count_crtcs == 0 {
        return Err(format!("{} has no CRTCs", path.display()));
    }
    let mut fb_ids = vec![0_u32; resources.count_fbs as usize];
    let mut crtc_ids = vec![0_u32; resources.count_crtcs as usize];
    let mut connector_ids = vec![0_u32; resources.count_connectors as usize];
    let mut encoder_ids = vec![0_u32; resources.count_encoders as usize];
    let fb_count = resources.count_fbs;
    let crtc_count = resources.count_crtcs;
    let connector_count = resources.count_connectors;
    let encoder_count = resources.count_encoders;
    let mut resources = zeroed_card_res();
    resources.fb_id_ptr = fb_ids.as_mut_ptr();
    resources.crtc_id_ptr = crtc_ids.as_mut_ptr();
    resources.connector_id_ptr = connector_ids.as_mut_ptr();
    resources.encoder_id_ptr = encoder_ids.as_mut_ptr();
    resources.count_fbs = fb_count;
    resources.count_crtcs = crtc_count;
    resources.count_connectors = connector_count;
    resources.count_encoders = encoder_count;
    // SAFETY: arrays match the count fields and request matches struct size.
    let status = unsafe { ioctl(fd, DRM_IOCTL_MODE_GETRESOURCES, &mut resources) };
    if status < 0 {
        return Err(format!(
            "GETRESOURCES(arrays) on {}: {}",
            path.display(),
            std::io::Error::last_os_error()
        ));
    }
    liucast_log::debug!(
        "capture::drm",
        "{}: fbs={} crtcs={} connectors={} encoders={}",
        path.display(),
        resources.count_fbs,
        resources.count_crtcs,
        resources.count_connectors,
        resources.count_encoders
    );
    let mut errors = Vec::new();
    for &crtc_id in crtc_ids.iter().take(resources.count_crtcs as usize) {
        let mut crtc = zeroed_crtc();
        crtc.crtc_id = crtc_id;
        // SAFETY: request matches drm_mode_crtc and pointer is valid.
        let status = unsafe { ioctl(fd, DRM_IOCTL_MODE_GETCRTC, &mut crtc) };
        if status < 0 {
            errors.push(format!(
                "GETCRTC {crtc_id}: {}",
                std::io::Error::last_os_error()
            ));
            continue;
        }
        if crtc.fb_id == 0 || crtc.mode_valid == 0 {
            continue;
        }
        let mut fb = zeroed_fb2();
        fb.fb_id = crtc.fb_id;
        // SAFETY: request matches drm_mode_fb_cmd2 and pointer is valid.
        let status = unsafe { ioctl(fd, DRM_IOCTL_MODE_GETFB2, &mut fb) };
        if status < 0 {
            errors.push(format!(
                "GETFB2 {}: {}",
                crtc.fb_id,
                std::io::Error::last_os_error()
            ));
            continue;
        }
        if fb.width == 0 || fb.height == 0 || fb.pitches[0] == 0 {
            continue;
        }
        if fb.handles.iter().all(|&handle| handle == 0) {
            errors.push(format!(
                "CRTC {crtc_id} fb {}: DRM framebuffer handles are unavailable (compositor holds DRM master or caller lacks permission)",
                crtc.fb_id
            ));
            continue;
        }
        let Some(format) = pixel_format_for_drm(fb.pixel_format) else {
            errors.push(format!(
                "CRTC {crtc_id} fb {} uses unsupported DRM fourcc 0x{:08x} (only 8-bit XRGB/ARGB/XBGR/ABGR)",
                crtc.fb_id, fb.pixel_format
            ));
            continue;
        };
        if fb.flags & DRM_MODE_FB_MODIFIERS != 0 && fb.modifier[0] != DRM_FORMAT_MOD_LINEAR {
            errors.push(format!(
                "CRTC {crtc_id} fb {} uses non-linear DRM modifier 0x{:016x}",
                crtc.fb_id, fb.modifier[0]
            ));
            continue;
        }
        let mut prime = DrmPrimeHandle {
            handle: fb.handles[0],
            flags: 0,
            fd: -1,
        };
        // SAFETY: request matches drm_prime_handle and handle is live.
        let status = unsafe { ioctl(fd, DRM_IOCTL_PRIME_HANDLE_TO_FD, &mut prime) };
        if status < 0 || prime.fd < 0 {
            errors.push(format!(
                "PRIME_HANDLE_TO_FD for fb {}: {}",
                crtc.fb_id,
                std::io::Error::last_os_error()
            ));
            continue;
        }
        let stride = fb.pitches[0] as usize;
        let width = fb.width as usize;
        let height = fb.height as usize;
        if stride < width * 4 {
            errors.push(format!(
                "fb {} pitch {stride} is smaller than width*4 {}",
                crtc.fb_id,
                width * 4
            ));
            // SAFETY: close the exported dma-buf fd.
            unsafe {
                close(prime.fd);
            }
            continue;
        }
        let map_len = stride
            .checked_mul(height)
            .ok_or_else(|| "DRM framebuffer mapping size overflow".to_string())?;
        // SAFETY: mapping the exported dma-buf read-only; mmap result checked.
        let mapping = unsafe { mmap(ptr::null_mut(), map_len, PROT_READ, MAP_SHARED, prime.fd, 0) };
        // SAFETY: close exported fd; mapping stays valid.
        unsafe {
            close(prime.fd);
        }
        if mapping.is_null() || mapping == usize::MAX as *mut c_void {
            errors.push(format!(
                "mmap fb {}: {}",
                crtc.fb_id,
                std::io::Error::last_os_error()
            ));
            continue;
        }
        liucast_log::info!(
            "capture::drm",
            "{}: mapped framebuffer {}x{} fourcc=0x{:08x} stride={stride} bytes={map_len} format={format:?}",
            path.display(),
            fb.width,
            fb.height,
            fb.pixel_format
        );
        return Ok(MappedFramebuffer {
            address: mapping as usize,
            length: map_len,
            width: fb.width,
            height: fb.height,
            stride,
            format,
        });
    }
    if errors.is_empty() {
        Err(format!("{} has no active framebuffer", path.display()))
    } else {
        Err(errors.join("; "))
    }
}

pub(crate) struct DrmKmsVideoSource {
    address: usize,
    length: usize,
    width: u32,
    height: u32,
    stride: usize,
    format: PixelFormat,
    fps: u32,
    next_deadline: Instant,
    frame_index: u64,
    last_instant: Option<Instant>,
}

impl Drop for DrmKmsVideoSource {
    fn drop(&mut self) {
        if self.address != 0 && self.length > 0 {
            // SAFETY: ptr/len came from the successful mmap above.
            let _ = unsafe { munmap(self.address as *mut c_void, self.length) };
        }
    }
}

impl VideoCaptureSource for DrmKmsVideoSource {
    fn info(&self) -> crate::CaptureBackendInfo {
        crate::CaptureBackendInfo {
            kind: crate::CaptureBackendKind::DrmKms,
            name: "DRM/KMS framebuffer fallback".into(),
            video: true,
            audio: false,
            availability: crate::CaptureAvailability::Live,
            reason: format!(
                "KMS primary framebuffer snapshot {}x{} {:?}",
                self.width, self.height, self.format
            ),
        }
    }

    fn next_frame(&mut self) -> Result<RawVideoFrame, CaptureError> {
        let now = Instant::now();
        if now < self.next_deadline {
            thread::sleep(self.next_deadline - now);
        }
        let captured_at = Instant::now();
        let period = Duration::from_secs_f64(1.0 / f64::from(self.fps.max(1)));
        self.next_deadline = captured_at + period;
        let row_bytes = self.width as usize * 4;
        let needed = (self.height as usize - 1)
            .saturating_mul(self.stride)
            .saturating_add(row_bytes);
        if needed > self.length {
            return Err(CaptureError::Backend(
                "DRM mapped framebuffer is smaller than visible rows".into(),
            ));
        }
        // SAFETY: mapping is readable for `length` bytes and lives while source
        // exists; KMS scanout may tear without a page-flip event.
        let data =
            unsafe { std::slice::from_raw_parts(self.address as *const u8, needed).to_vec() };
        let pts = self.frame_index as i64;
        self.frame_index = self.frame_index.wrapping_add(1);
        self.last_instant = Some(captured_at);
        Ok(RawVideoFrame {
            width: self.width,
            height: self.height,
            format: self.format,
            stride: self.stride,
            pts,
            dts: pts,
            timebase_num: 1,
            timebase_den: self.fps.max(1),
            data,
        })
    }

    fn last_frame_instant(&self) -> Option<Instant> {
        self.last_instant
    }
}

pub(crate) fn open_drm_kms_video(
    _settings: &VideoCaptureSettings,
) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
    let entries = std::fs::read_dir("/dev/dri").map_err(|error| CaptureError::NotLive {
        backend: crate::CaptureBackendKind::DrmKms,
        reason: format!("cannot enumerate /dev/dri: {error}"),
    })?;
    let mut cards: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.strip_prefix("card").is_some_and(|suffix| {
                        !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit())
                    })
                })
        })
        .collect();
    cards.sort();
    if cards.is_empty() {
        return Err(CaptureError::NotLive {
            backend: crate::CaptureBackendKind::DrmKms,
            reason: "no /dev/dri/card* nodes found".into(),
        });
    }
    liucast_log::debug!(
        "capture::drm",
        "DRM/KMS candidate cards: {:?}",
        cards
            .iter()
            .map(|card| card.display().to_string())
            .collect::<Vec<_>>()
    );
    let mut errors = Vec::new();
    for card in cards {
        match map_active_framebuffer(&card) {
            Ok(mapped) => {
                let fps = 30;
                liucast_log::info!(
                    "capture::drm",
                    "DRM/KMS capture selected {} {}x{} {:?} stride={} fps={fps}",
                    card.display(),
                    mapped.width,
                    mapped.height,
                    mapped.format,
                    mapped.stride
                );
                return Ok(Box::new(DrmKmsVideoSource {
                    address: mapped.address,
                    length: mapped.length,
                    width: mapped.width,
                    height: mapped.height,
                    stride: mapped.stride,
                    format: mapped.format,
                    fps,
                    next_deadline: Instant::now(),
                    frame_index: 0,
                    last_instant: None,
                }));
            }
            Err(error) => {
                liucast_log::debug!("capture::drm", "{}: {error}", card.display());
                errors.push(error);
            }
        }
    }
    liucast_log::warn!(
        "capture::drm",
        "DRM/KMS capture unavailable: {}",
        errors.join("; ")
    );
    Err(CaptureError::NotLive {
        backend: crate::CaptureBackendKind::DrmKms,
        reason: errors.join("; "),
    })
}

/// Non-invasive DRM/KMS inspect: GETRESOURCES/GETCRTC/GETFB2 without mapping
/// pixels or taking DRM master. Missing framebuffer handles are reported as
/// an explicit no-master/permission failure.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DrmInspect {
    pub path: String,
    pub crtcs: u32,
    pub connectors: u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: u32,
    pub master: bool,
    pub error: String,
}

pub(crate) fn inspect_cards() -> Vec<DrmInspect> {
    let mut cards: Vec<PathBuf> = std::fs::read_dir("/dev/dri")
        .ok()
        .into_iter()
        .flat_map(|entries| entries.filter_map(Result::ok))
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.strip_prefix("card").is_some_and(|suffix| {
                        !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit())
                    })
                })
        })
        .collect();
    cards.sort();
    cards.iter().map(|card| inspect_card(card)).collect()
}

fn inspect_card(path: &Path) -> DrmInspect {
    let mut report = DrmInspect {
        path: path.display().to_string(),
        crtcs: 0,
        connectors: 0,
        width: 0,
        height: 0,
        stride: 0,
        format: 0,
        master: false,
        error: String::new(),
    };
    let file = match File::options()
        .read(true)
        .write(true)
        .open(path)
        .or_else(|_| File::options().read(true).open(path))
    {
        Ok(file) => file,
        Err(error) => {
            report.error = format!("open {}: {error}", path.display());
            return report;
        }
    };
    let fd = file.as_raw_fd();
    let mut resources = zeroed_card_res();
    let status = unsafe { ioctl(fd, DRM_IOCTL_MODE_GETRESOURCES, &mut resources) };
    if status < 0 {
        report.error = format!(
            "GETRESOURCES on {}: {}",
            path.display(),
            std::io::Error::last_os_error()
        );
        return report;
    }
    report.crtcs = resources.count_crtcs;
    report.connectors = resources.count_connectors;
    if resources.count_crtcs == 0 {
        report.error = format!("{} has no CRTCs", path.display());
        return report;
    }
    let mut crtc_ids = vec![0_u32; resources.count_crtcs as usize];
    let mut fb_ids = vec![0_u32; resources.count_fbs as usize];
    let mut connector_ids = vec![0_u32; resources.count_connectors as usize];
    let mut encoder_ids = vec![0_u32; resources.count_encoders as usize];
    let fb_count = resources.count_fbs;
    let crtc_count = resources.count_crtcs;
    let connector_count = resources.count_connectors;
    let encoder_count = resources.count_encoders;
    let mut resources = zeroed_card_res();
    resources.fb_id_ptr = fb_ids.as_mut_ptr();
    resources.crtc_id_ptr = crtc_ids.as_mut_ptr();
    resources.connector_id_ptr = connector_ids.as_mut_ptr();
    resources.encoder_id_ptr = encoder_ids.as_mut_ptr();
    resources.count_fbs = fb_count;
    resources.count_crtcs = crtc_count;
    resources.count_connectors = connector_count;
    resources.count_encoders = encoder_count;
    let status = unsafe { ioctl(fd, DRM_IOCTL_MODE_GETRESOURCES, &mut resources) };
    if status < 0 {
        report.error = format!(
            "GETRESOURCES(arrays) on {}: {}",
            path.display(),
            std::io::Error::last_os_error()
        );
        return report;
    }
    for &crtc_id in crtc_ids.iter().take(resources.count_crtcs as usize) {
        let mut crtc = zeroed_crtc();
        crtc.crtc_id = crtc_id;
        let status = unsafe { ioctl(fd, DRM_IOCTL_MODE_GETCRTC, &mut crtc) };
        if status < 0 {
            report.error = format!("GETCRTC {crtc_id}: {}", std::io::Error::last_os_error());
            continue;
        }
        if crtc.fb_id == 0 || crtc.mode_valid == 0 {
            continue;
        }
        let mut fb = zeroed_fb2();
        fb.fb_id = crtc.fb_id;
        let status = unsafe { ioctl(fd, DRM_IOCTL_MODE_GETFB2, &mut fb) };
        if status < 0 {
            report.error = format!(
                "GETFB2 {}: {} (no DRM master or permission denied)",
                crtc.fb_id,
                std::io::Error::last_os_error()
            );
            continue;
        }
        report.width = fb.width;
        report.height = fb.height;
        report.stride = fb.pitches[0];
        report.format = fb.pixel_format;
        if fb.handles.iter().all(|&handle| handle == 0) {
            report.error = format!(
                "CRTC {crtc_id} fb {}: DRM framebuffer handles unavailable (compositor holds DRM master or caller lacks permission)",
                crtc.fb_id
            );
            return report;
        }
        report.master = true;
        report.error.clear();
        return report;
    }
    if report.error.is_empty() {
        report.error = format!("{} has no active CRTC framebuffer", path.display());
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drm_fourcc_mapping_is_explicit() {
        assert_eq!(
            pixel_format_for_drm(DRM_FORMAT_XRGB8888),
            Some(PixelFormat::Bgrx8)
        );
        assert_eq!(
            pixel_format_for_drm(DRM_FORMAT_ARGB8888),
            Some(PixelFormat::Bgra8)
        );
        assert_eq!(
            pixel_format_for_drm(DRM_FORMAT_XBGR8888),
            Some(PixelFormat::Rgbx8)
        );
        assert_eq!(
            pixel_format_for_drm(DRM_FORMAT_ABGR8888),
            Some(PixelFormat::Rgba8)
        );
        assert_eq!(pixel_format_for_drm(0x3834_4241), None);
    }
}
