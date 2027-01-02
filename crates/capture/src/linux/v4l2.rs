//! V4L2 webcam capture backend (Linux only).
//!
//! Opens a `/dev/video*` node, negotiates YUYV 4:2:2, sets up four mmap
//! buffers, and converts every dequeued frame to RGBA8 on the fly.
//! MJPEG, UYVY and planar formats are not supported by this backend; the
//! device must expose YUYV as the first format returned by VIDIOC_ENUM_FMT
//! or as the only capture-capable format.
//!
//! The implementation uses `extern "C"` ioctl/mmap/poll calls in the same
//! pattern as `drm.rs` — no external crates are required.

use std::ffi::{c_int, c_ulong, c_void};
use std::fs::OpenOptions;
use std::io;
use std::mem::size_of;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::Instant;

use liucast_codec::{PixelFormat, RawVideoFrame};

use crate::{
    CaptureAvailability, CaptureBackendInfo, CaptureBackendKind, CaptureError,
    VideoCaptureSettings, VideoCaptureSource,
};

// ---------------------------------------------------------------------------
// Ioctl encoding helper (mirrors the Linux kernel _IOC macro)
// ---------------------------------------------------------------------------

const fn ioc(dir: u64, typ: u8, nr: u8, size: usize) -> c_ulong {
    (dir << 30) | ((size as u64) << 16) | ((typ as u64) << 8) | (nr as u64)
}

// ---------------------------------------------------------------------------
// C structs (x86_64 layout)
// ---------------------------------------------------------------------------

/// struct v4l2_capability — 104 bytes
#[repr(C)]
#[derive(Default)]
struct V4l2Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus_info: [u8; 32],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}

const _: () = assert!(size_of::<V4l2Capability>() == 104);

/// struct v4l2_pix_format — 48 bytes on x86_64 (12 x u32, no reserved tail)
#[repr(C)]
#[derive(Clone, Copy, Default)]
#[allow(non_snake_case)]
struct V4l2PixFormat {
    width: u32,
    height: u32,
    pixelformat: u32,
    field: u32,
    bytesperline: u32,
    sizeimage: u32,
    colorspace: u32,
    priv_: u32,
    flags: u32,
    ycbcr_enc: u32,
    quantization: u32,
    transfer: u32,
}

/// struct v4l2_format — __u32 type + 4 padding + union(200, align 8) = 208
/// The kernel union has alignment 8 because v4l2_window contains a pointer.
#[repr(C)]
union V4l2FormatUnion {
    pix: V4l2PixFormat,
    raw_data: [u8; 200],
    // Force 8-byte alignment (matches kernel v4l2_window void* member)
    _align: u64,
}

#[repr(C)]
struct V4l2Format {
    type_: u32,
    _pad: u32, // padding to align fmt union at offset 8 (kernel ABI)
    fmt: V4l2FormatUnion,
}

const _: () = assert!(size_of::<V4l2Format>() == 208);

/// struct v4l2_requestbuffers — 20 bytes
#[repr(C)]
#[derive(Default)]
struct V4l2RequestBuffers {
    count: u32,
    type_: u32,
    memory: u32,
    reserved: [u32; 2],
}

const _: () = assert!(size_of::<V4l2RequestBuffers>() == 20);

/// struct timeval (kernel UAPI, x86_64: time_t=long=8, suseconds_t=long=8)
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct V4l2Timeval {
    tv_sec: i64,
    tv_usec: i64,
}

/// struct v4l2_timecode — 16 bytes
#[repr(C)]
#[derive(Default, Clone, Copy)]
#[allow(non_snake_case)]
struct V4l2Timecode {
    type_: u32,
    flags: u32,
    frames: u8,
    seconds: u8,
    minutes: u8,
    hours: u8,
    userbits: [u8; 4],
}

/// union v4l2_buffer.m — 8 bytes on x86_64 (pointer-sized)
#[repr(C)]
#[derive(Clone, Copy)]
union V4l2BufferM {
    offset: u32,
    userptr: usize,
}

/// struct v4l2_buffer — 88 bytes on x86_64 Linux
#[repr(C)]
struct V4l2Buffer {
    index: u32,
    type_: u32,
    bytesused: u32,
    flags: u32,
    field: u32,
    // 4 bytes of implicit padding to align timestamp (i64 needs align=8)
    _pad0: u32,
    timestamp: V4l2Timeval,
    timecode: V4l2Timecode,
    sequence: u32,
    memory: u32,
    m: V4l2BufferM,
    length: u32,
    reserved2: u32,
    request_fd: u32,
    reserved: u32,
}

impl Default for V4l2Buffer {
    fn default() -> Self {
        Self {
            index: 0,
            type_: 0,
            bytesused: 0,
            flags: 0,
            field: 0,
            _pad0: 0,
            timestamp: V4l2Timeval::default(),
            timecode: V4l2Timecode::default(),
            sequence: 0,
            memory: 0,
            m: V4l2BufferM { offset: 0 },
            length: 0,
            reserved2: 0,
            request_fd: 0,
            reserved: 0,
        }
    }
}

const _: () = assert!(size_of::<V4l2Buffer>() == 88);

/// struct pollfd
#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

// ---------------------------------------------------------------------------
// Ioctl request numbers (computed from actual struct sizes)
// ---------------------------------------------------------------------------

const VIDIOC_QUERYCAP: c_ulong = ioc(2, b'V', 0, size_of::<V4l2Capability>());
const VIDIOC_S_FMT: c_ulong = ioc(3, b'V', 5, size_of::<V4l2Format>());
const VIDIOC_REQBUFS: c_ulong = ioc(3, b'V', 8, size_of::<V4l2RequestBuffers>());
const VIDIOC_QUERYBUF: c_ulong = ioc(3, b'V', 9, size_of::<V4l2Buffer>());
const VIDIOC_QBUF: c_ulong = ioc(3, b'V', 15, size_of::<V4l2Buffer>());
const VIDIOC_DQBUF: c_ulong = ioc(3, b'V', 17, size_of::<V4l2Buffer>());
const VIDIOC_STREAMON: c_ulong = ioc(1, b'V', 18, size_of::<i32>());
const VIDIOC_STREAMOFF: c_ulong = ioc(1, b'V', 19, size_of::<i32>());

// ---------------------------------------------------------------------------
// V4L2 constants
// ---------------------------------------------------------------------------

const V4L2_BUF_TYPE_VIDEO_CAPTURE: u32 = 1;
const V4L2_MEMORY_MMAP: u32 = 1;
const V4L2_CAP_VIDEO_CAPTURE: u32 = 0x0000_0001;
const V4L2_PIX_FMT_YUYV: u32 = 0x5659_5559; // fourcc('Y','U','Y','V')

const PROT_READ: c_int = 1;
const PROT_WRITE: c_int = 2;
const MAP_SHARED: c_int = 1;
const POLLIN: i16 = 0x0001;

const BUFFER_COUNT: u32 = 4;
/// DQBUF timeout in milliseconds; short enough for responsive UI cancellation.
const POLL_TIMEOUT_MS: c_int = 500;

// ---------------------------------------------------------------------------
// extern C functions (same pattern as drm.rs)
// ---------------------------------------------------------------------------

unsafe extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    fn mmap(
        addr: *mut c_void,
        len: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: i64,
    ) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
    fn poll(fds: *mut PollFd, nfds: u64, timeout: c_int) -> c_int;
}

// ---------------------------------------------------------------------------
// Device enumeration
// ---------------------------------------------------------------------------

/// One entry per `/dev/videoN` node found in sysfs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct V4l2DeviceInfo {
    pub path: PathBuf,
    /// Value of `/sys/class/video4linux/videoN/name` (e.g. "C505 HD Webcam").
    pub name: String,
}

/// Scans `/sys/class/video4linux/video*` and returns one entry per capture
/// node whose corresponding `/dev/videoN` exists.
pub fn enumerate_devices() -> Vec<V4l2DeviceInfo> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir("/sys/class/video4linux") else {
        return out;
    };
    for entry in entries.filter_map(Result::ok) {
        let fname = entry.file_name().to_string_lossy().into_owned();
        let Some(suffix) = fname.strip_prefix("video") else {
            continue;
        };
        let Ok(index) = suffix.parse::<u32>() else {
            continue;
        };
        let dev_path = PathBuf::from(format!("/dev/video{index}"));
        if !dev_path.exists() {
            continue;
        }
        // Read the friendly name; fall back to the bare path if unavailable.
        let name = std::fs::read_to_string(entry.path().join("name"))
            .unwrap_or_default()
            .trim()
            .to_string();
        // Skip metadata-only nodes: UVC metadata nodes are always > video0.
        // We include all so the user can pick; the capture backend will fail
        // gracefully with EINVAL if the node cannot do VIDEO_CAPTURE.
        out.push(V4l2DeviceInfo {
            path: dev_path,
            name: if name.is_empty() {
                format!("video{index}")
            } else {
                name
            },
        });
    }
    out.sort_by_key(|d| d.path.clone());
    out
}

// ---------------------------------------------------------------------------
// YUYV → RGBA8 conversion
// ---------------------------------------------------------------------------

/// Converts a YUYV 4:2:2 packed frame to a flat RGBA u8 vector.
/// Output size must be `width * height * 4` bytes.
/// Uses BT.601 integer approximation:
///   R = Y + (359*(V-128)+128)/256
///   G = Y - (88*(U-128) + 183*(V-128) + 128)/256
///   B = Y + (443*(U-128)+128)/256
pub fn yuyv_to_rgba8(src: &[u8], dst: &mut [u8], width: usize, height: usize) {
    let clamp = |v: i32| -> u8 { v.clamp(0, 255) as u8 };
    let row_bytes = width * 2; // 2 bytes per pixel in YUYV
    for row in 0..height {
        let s = row * row_bytes;
        for col in (0..width).step_by(2) {
            let base = s + col * 2;
            if base + 3 >= src.len() {
                break;
            }
            let y0 = src[base] as i32;
            let u = src[base + 1] as i32;
            let y1 = src[base + 2] as i32;
            let v = src[base + 3] as i32;
            let c = |y: i32| -> [u8; 3] {
                let du = u - 128;
                let dv = v - 128;
                let r = clamp(y + (359 * dv + 128) / 256);
                let g = clamp(y - (88 * du + 183 * dv + 128) / 256);
                let b = clamp(y + (443 * du + 128) / 256);
                [r, g, b]
            };
            let [r0, g0, b0] = c(y0);
            let [r1, g1, b1] = c(y1);
            let di = (row * width + col) * 4;
            if di + 7 < dst.len() {
                dst[di] = r0;
                dst[di + 1] = g0;
                dst[di + 2] = b0;
                dst[di + 3] = 255;
                dst[di + 4] = r1;
                dst[di + 5] = g1;
                dst[di + 6] = b1;
                dst[di + 7] = 255;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// V4l2Source
// ---------------------------------------------------------------------------

struct MappedBuffer {
    ptr: *mut c_void,
    length: usize,
}

// SAFETY: each buffer is exclusively owned by one V4l2Source instance and the
// instance is Send (the capture worker owns it on its own thread).
unsafe impl Send for MappedBuffer {}

/// VideoCaptureSource backed by a V4L2 mmap capture loop.
pub struct V4l2Source {
    info: CaptureBackendInfo,
    file: std::fs::File,
    width: u32,
    height: u32,
    buffers: Vec<MappedBuffer>,
    last_instant: Option<Instant>,
    frame_count: i64,
    fps: u32,
    bytes_per_line: u32,
}

impl V4l2Source {
    fn new(path: &Path, settings: &VideoCaptureSettings) -> Result<Self, CaptureError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|e| CaptureError::Backend(format!("open {path:?}: {e}")))?;
        let fd = file.as_raw_fd();

        // Query capability: reject nodes that do not support video capture.
        let mut cap = V4l2Capability::default();
        // SAFETY: fd is valid, cap points to a 104-byte struct.
        if unsafe { ioctl(fd, VIDIOC_QUERYCAP, &mut cap as *mut _) } < 0 {
            return Err(CaptureError::Backend(format!(
                "VIDIOC_QUERYCAP {path:?}: {}",
                io::Error::last_os_error()
            )));
        }
        if cap.capabilities & V4L2_CAP_VIDEO_CAPTURE == 0 {
            return Err(CaptureError::Backend(format!(
                "{path:?} does not support VIDEO_CAPTURE (cap=0x{:x})",
                cap.capabilities
            )));
        }

        // Negotiate YUYV format.
        let req_w = if settings.width > 0 {
            settings.width
        } else {
            640
        };
        let req_h = if settings.height > 0 {
            settings.height
        } else {
            480
        };
        let fps = settings.fps.max(1);

        let mut fmt = V4l2Format {
            type_: V4L2_BUF_TYPE_VIDEO_CAPTURE,
            _pad: 0,
            fmt: V4l2FormatUnion { raw_data: [0; 200] },
        };
        // SAFETY: fmt is a valid 208-byte struct; we write pix before calling S_FMT.
        unsafe {
            let pix = &mut fmt.fmt.pix;
            pix.width = req_w;
            pix.height = req_h;
            pix.pixelformat = V4L2_PIX_FMT_YUYV;
            pix.field = 1; // V4L2_FIELD_NONE
        }
        // SAFETY: fd valid, fmt valid.
        if unsafe { ioctl(fd, VIDIOC_S_FMT, &mut fmt as *mut _) } < 0 {
            return Err(CaptureError::Backend(format!(
                "VIDIOC_S_FMT YUYV {req_w}x{req_h} on {path:?}: {}",
                io::Error::last_os_error()
            )));
        }
        // SAFETY: S_FMT succeeded, pix fields are initialized.
        let (actual_w, actual_h, bytes_per_line) = unsafe {
            let p = &fmt.fmt.pix;
            (p.width, p.height, p.bytesperline)
        };

        // Request mmap buffers.
        let mut req = V4l2RequestBuffers {
            count: BUFFER_COUNT,
            type_: V4L2_BUF_TYPE_VIDEO_CAPTURE,
            memory: V4L2_MEMORY_MMAP,
            reserved: [0; 2],
        };
        // SAFETY: fd valid, req valid.
        if unsafe { ioctl(fd, VIDIOC_REQBUFS, &mut req as *mut _) } < 0 {
            return Err(CaptureError::Backend(format!(
                "VIDIOC_REQBUFS: {}",
                io::Error::last_os_error()
            )));
        }
        if req.count < 2 {
            return Err(CaptureError::Backend(format!(
                "device granted only {} buffers",
                req.count
            )));
        }

        // Map each buffer.
        let mut buffers = Vec::with_capacity(req.count as usize);
        for i in 0..req.count {
            let mut buf = V4l2Buffer {
                index: i,
                type_: V4L2_BUF_TYPE_VIDEO_CAPTURE,
                memory: V4L2_MEMORY_MMAP,
                ..V4l2Buffer::default()
            };
            // SAFETY: fd valid, buf valid.
            if unsafe { ioctl(fd, VIDIOC_QUERYBUF, &mut buf as *mut _) } < 0 {
                return Err(CaptureError::Backend(format!(
                    "VIDIOC_QUERYBUF {i}: {}",
                    io::Error::last_os_error()
                )));
            }
            // SAFETY: buf.m.offset was set by the kernel.
            let offset = unsafe { buf.m.offset };
            // SAFETY: standard mmap call; buf.length was set by kernel.
            let addr = unsafe {
                mmap(
                    ptr::null_mut(),
                    buf.length as usize,
                    PROT_READ | PROT_WRITE,
                    MAP_SHARED,
                    fd,
                    offset as i64,
                )
            };
            if addr == usize::MAX as *mut c_void {
                return Err(CaptureError::Backend(format!(
                    "mmap buf {i}: {}",
                    io::Error::last_os_error()
                )));
            }
            buffers.push(MappedBuffer {
                ptr: addr,
                length: buf.length as usize,
            });
            // Queue the buffer.
            buf.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
            buf.memory = V4L2_MEMORY_MMAP;
            buf.index = i;
            // SAFETY: fd valid, buf valid.
            if unsafe { ioctl(fd, VIDIOC_QBUF, &mut buf as *mut _) } < 0 {
                return Err(CaptureError::Backend(format!(
                    "VIDIOC_QBUF {i}: {}",
                    io::Error::last_os_error()
                )));
            }
        }

        // Start streaming.
        let buf_type: i32 = V4L2_BUF_TYPE_VIDEO_CAPTURE as i32;
        // SAFETY: fd valid, buf_type valid pointer.
        if unsafe { ioctl(fd, VIDIOC_STREAMON, &buf_type as *const i32) } < 0 {
            return Err(CaptureError::Backend(format!(
                "VIDIOC_STREAMON: {}",
                io::Error::last_os_error()
            )));
        }

        let device_name = String::from_utf8_lossy(&cap.card)
            .trim_end_matches('\0')
            .to_string();
        let info = CaptureBackendInfo {
            kind: CaptureBackendKind::V4l2,
            name: format!("V4L2 ({device_name})"),
            video: true,
            audio: false,
            availability: CaptureAvailability::Live,
            reason: format!("{actual_w}x{actual_h} YUYV mmap"),
        };
        Ok(Self {
            info,
            file,
            width: actual_w,
            height: actual_h,
            buffers,
            last_instant: None,
            frame_count: 0,
            fps,
            bytes_per_line,
        })
    }
}

impl VideoCaptureSource for V4l2Source {
    fn info(&self) -> CaptureBackendInfo {
        self.info.clone()
    }

    fn next_frame(&mut self) -> Result<RawVideoFrame, CaptureError> {
        let fd = self.file.as_raw_fd();

        // Wait for a frame with a short poll so the recording thread can
        // check its cancellation flag without blocking indefinitely.
        let mut pfd = PollFd {
            fd,
            events: POLLIN,
            revents: 0,
        };
        // SAFETY: fd valid, pfd valid.
        let ready = unsafe { poll(&mut pfd, 1, POLL_TIMEOUT_MS) };
        if ready < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(LIBC_EINTR) {
                return Err(CaptureError::Timeout);
            }
            return Err(CaptureError::Backend(format!("poll: {err}")));
        }
        if ready == 0 {
            return Err(CaptureError::Timeout);
        }

        let mut buf = V4l2Buffer {
            type_: V4L2_BUF_TYPE_VIDEO_CAPTURE,
            memory: V4L2_MEMORY_MMAP,
            ..V4l2Buffer::default()
        };
        // SAFETY: fd valid, buf valid.
        if unsafe { ioctl(fd, VIDIOC_DQBUF, &mut buf as *mut _) } < 0 {
            return Err(CaptureError::Backend(format!(
                "VIDIOC_DQBUF: {}",
                io::Error::last_os_error()
            )));
        }

        // Convert YUYV → RGBA8.
        let stride = self.bytes_per_line as usize;
        let src_len = stride * self.height as usize;
        // SAFETY: buf.index < buffers.len(); mmap region was returned by the kernel
        // and is at least `length` bytes (>= stride * height for YUYV).
        let yuyv = unsafe {
            std::slice::from_raw_parts(self.buffers[buf.index as usize].ptr as *const u8, src_len)
        };
        let out_len = (self.width * self.height * 4) as usize;
        let mut rgba = vec![0u8; out_len];
        yuyv_to_rgba8(yuyv, &mut rgba, self.width as usize, self.height as usize);

        // Requeue the buffer.
        buf.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
        buf.memory = V4L2_MEMORY_MMAP;
        // SAFETY: fd valid, buf valid.
        if unsafe { ioctl(fd, VIDIOC_QBUF, &mut buf as *mut _) } < 0 {
            return Err(CaptureError::Backend(format!(
                "VIDIOC_QBUF requeue: {}",
                io::Error::last_os_error()
            )));
        }

        let now = Instant::now();
        self.last_instant = Some(now);
        let pts = self.frame_count;
        self.frame_count += 1;

        Ok(RawVideoFrame {
            width: self.width,
            height: self.height,
            format: PixelFormat::Rgba8,
            stride: (self.width * 4) as usize,
            pts,
            dts: pts,
            timebase_num: 1,
            timebase_den: self.fps,
            data: rgba,
        })
    }

    fn last_frame_instant(&self) -> Option<Instant> {
        self.last_instant
    }
}

impl Drop for V4l2Source {
    fn drop(&mut self) {
        let fd = self.file.as_raw_fd();
        let buf_type: i32 = V4L2_BUF_TYPE_VIDEO_CAPTURE as i32;
        // SAFETY: fd is still valid; ignoring errors is intentional — the
        // kernel releases resources when the fd is closed.
        unsafe {
            ioctl(fd, VIDIOC_STREAMOFF, &buf_type as *const i32);
        }
        for buffer in &self.buffers {
            // SAFETY: each buffer was mapped with the same length.
            unsafe {
                munmap(buffer.ptr, buffer.length);
            }
        }
    }
}

/// EINTR on x86_64 Linux.
const LIBC_EINTR: i32 = 4;

// ---------------------------------------------------------------------------
// Backend entry-point
// ---------------------------------------------------------------------------

/// Opens the first available capture-capable V4L2 device (or the one named in
/// `settings.source`).
pub(crate) fn open_v4l2_video(
    settings: &VideoCaptureSettings,
) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
    let path = settings
        .source
        .as_ref()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| enumerate_devices().into_iter().next().map(|d| d.path))
        .ok_or_else(|| CaptureError::NotLive {
            backend: CaptureBackendKind::V4l2,
            reason: "no /dev/video* device found; pass --v4l2-device PATH".into(),
        })?;
    if !path.exists() {
        return Err(CaptureError::Backend(format!("{path:?} does not exist")));
    }
    V4l2Source::new(&path, settings).map(|s| Box::new(s) as Box<dyn VideoCaptureSource>)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctl_constants_match_known_x86_64_values() {
        // Cross-check against values used in the v4l-utils codebase.
        assert_eq!(VIDIOC_QUERYCAP, 0x80685600);
        assert_eq!(VIDIOC_S_FMT, 0xC0D0_5605);
        assert_eq!(VIDIOC_REQBUFS, 0xC0145608);
        // QUERYBUF/QBUF/DQBUF use size=88 on x86_64 (struct timeval uses i64).
        assert_eq!(VIDIOC_QUERYBUF, 0xC0585609);
        assert_eq!(VIDIOC_QBUF, 0xC058560F);
        assert_eq!(VIDIOC_DQBUF, 0xC0585611);
        assert_eq!(VIDIOC_STREAMON, 0x40045612);
        assert_eq!(VIDIOC_STREAMOFF, 0x40045613);
    }

    #[test]
    fn yuyv_black_maps_to_rgb_black() {
        // Full-range: Y=0, U=128, V=128 → R=G=B=0
        let src = [0u8, 128, 0, 128];
        let mut dst = [0u8; 8];
        yuyv_to_rgba8(&src, &mut dst, 2, 1);
        assert!(dst[0] < 2, "R should be 0, got {}", dst[0]);
        assert!(dst[1] < 2, "G should be 0, got {}", dst[1]);
        assert!(dst[2] < 2, "B should be 0, got {}", dst[2]);
        assert_eq!(dst[3], 255);
    }

    #[test]
    fn yuyv_white_maps_to_rgb_white() {
        // Full-range: Y=255, U=128, V=128 → R=G=B=255
        let src = [255u8, 128, 255, 128];
        let mut dst = [0u8; 8];
        yuyv_to_rgba8(&src, &mut dst, 2, 1);
        assert!(dst[0] > 253, "R should be 255, got {}", dst[0]);
        assert!(dst[1] > 253);
        assert!(dst[2] > 253);
    }

    #[test]
    fn yuyv_full_range_mid_gray() {
        // Y=128, U=128, V=128 (full range, no chroma) → R=G=B≈128
        let src = [128u8, 128, 128, 128];
        let mut dst = [0u8; 8];
        yuyv_to_rgba8(&src, &mut dst, 2, 1);
        assert!((dst[0] as i32 - 128).abs() <= 2, "R≈128, got {}", dst[0]);
        assert!((dst[1] as i32 - 128).abs() <= 2);
        assert!((dst[2] as i32 - 128).abs() <= 2);
    }

    #[test]
    fn enumerate_returns_empty_or_valid_paths() {
        let devices = enumerate_devices();
        for d in &devices {
            assert!(
                d.path.exists(),
                "enumerated path {} missing",
                d.path.display()
            );
            assert!(
                !d.name.is_empty(),
                "device {} has empty name",
                d.path.display()
            );
        }
    }

    #[test]
    fn v4l2_format_struct_is_208_bytes() {
        assert_eq!(size_of::<V4l2Format>(), 208);
    }

    #[test]
    fn v4l2_buffer_struct_is_88_bytes() {
        assert_eq!(size_of::<V4l2Buffer>(), 88);
    }

    #[test]
    fn v4l2_capability_struct_is_104_bytes() {
        assert_eq!(size_of::<V4l2Capability>(), 104);
    }
}
