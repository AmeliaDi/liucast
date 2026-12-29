//! DXGI Desktop Duplication video capture (`dxgi.dll` + `d3d11.dll`).
//!
//! A dedicated thread owns the COM objects (D3D11 device, immediate context,
//! `IDXGIOutputDuplication`, staging texture) and publishes owned BGRA/RGBA
//! frames through a bounded queue, mirroring the Linux PipeWire/ALSA pattern.
//!
//! Scope and limits:
//! - enumerates adapters/outputs in order and picks the first output whose
//!   `DuplicateOutput` succeeds (primary monitor first in practice);
//! - copies the desktop texture into a CPU-readable staging texture and then
//!   row-by-row into an owned `RawVideoFrame`;
//! - `DXGI_ERROR_ACCESS_LOST` (mode change, UAC secure desktop, monitor
//!   disconnect) stops the thread and reports a backend error instead of
//!   silently producing black frames.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use liucast_codec::{PixelFormat, RawVideoFrame};

use super::com::{com_method, ComPtr, ComScope, Guid, Hresult, QueryInterfaceFn};
use crate::{
    CaptureAvailability, CaptureBackendInfo, CaptureBackendKind, CaptureError, VideoCaptureSource,
};

const QUEUE_CAPACITY: usize = 8;
const ACQUIRE_TIMEOUT_MS: u32 = 250;

const DXGI_ERROR_NOT_FOUND: u32 = 0x887A_0002;
const DXGI_ERROR_ACCESS_LOST: u32 = 0x887A_0026;
const DXGI_ERROR_WAIT_TIMEOUT: u32 = 0x887A_0027;

const DXGI_FORMAT_R8G8B8A8_UNORM: u32 = 28;
const DXGI_FORMAT_B8G8R8A8_UNORM: u32 = 87;
const DXGI_FORMAT_B8G8R8X8_UNORM: u32 = 88;

const D3D11_SDK_VERSION: u32 = 7;
const D3D_DRIVER_TYPE_HARDWARE: u32 = 1;
const D3D11_USAGE_STAGING: u32 = 3;
const D3D11_CPU_ACCESS_READ: u32 = 0x20000;
const D3D11_MAP_READ: u32 = 1;

const IID_IDXGI_FACTORY1: Guid = Guid::new(
    0x770a_ae78,
    0xf26f,
    0x4dba,
    [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
);
const IID_IDXGI_OUTPUT1: Guid = Guid::new(
    0x00cd_dea8,
    0x939b,
    0x4b83,
    [0xa3, 0x40, 0xa6, 0x85, 0x22, 0x66, 0x66, 0xcc],
);
const IID_ID3D11_TEXTURE2D: Guid = Guid::new(
    0x6f15_aaf2,
    0xd208,
    0x4e89,
    [0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c],
);

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rational {
    num: u32,
    den: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ModeDesc {
    width: u32,
    height: u32,
    refresh_rate: Rational,
    format: u32,
    scanline_ordering: u32,
    scaling: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct OutduplDesc {
    mode_desc: ModeDesc,
    rotation: u32,
    desktop_image_in_system_memory: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct OutduplFrameInfo {
    last_present_time: i64,
    last_mouse_update_time: i64,
    accumulated_frames: u32,
    rects_coalesced: i32,
    protected_content_masked_out: i32,
    pointer_position_x: i32,
    pointer_position_y: i32,
    pointer_visible: i32,
    total_metadata_buffer_size: u32,
    pointer_shape_buffer_size: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Texture2dDesc {
    width: u32,
    height: u32,
    mip_levels: u32,
    array_size: u32,
    format: u32,
    sample_count: u32,
    sample_quality: u32,
    usage: u32,
    bind_flags: u32,
    cpu_access_flags: u32,
    misc_flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MappedSubresource {
    data: *mut c_void,
    row_pitch: u32,
    depth_pitch: u32,
}

impl Default for MappedSubresource {
    fn default() -> Self {
        Self {
            data: ptr::null_mut(),
            row_pitch: 0,
            depth_pitch: 0,
        }
    }
}

#[link(name = "dxgi")]
unsafe extern "system" {
    fn CreateDXGIFactory1(riid: *const Guid, factory: *mut *mut c_void) -> Hresult;
}

#[link(name = "d3d11")]
unsafe extern "system" {
    fn D3D11CreateDevice(
        adapter: *mut c_void,
        driver_type: u32,
        software: *mut c_void,
        flags: u32,
        feature_levels: *const u32,
        feature_level_count: u32,
        sdk_version: u32,
        device: *mut *mut c_void,
        feature_level: *mut u32,
        immediate_context: *mut *mut c_void,
    ) -> Hresult;
}

type EnumAdapters1Fn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> Hresult;
type EnumOutputsFn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> Hresult;
type DuplicateOutputFn =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> Hresult;
type GetDescOutduplFn = unsafe extern "system" fn(*mut c_void, *mut OutduplDesc);
type AcquireNextFrameFn =
    unsafe extern "system" fn(*mut c_void, u32, *mut OutduplFrameInfo, *mut *mut c_void) -> Hresult;
type ReleaseFrameFn = unsafe extern "system" fn(*mut c_void) -> Hresult;
type CreateTexture2dFn = unsafe extern "system" fn(
    *mut c_void,
    *const Texture2dDesc,
    *const c_void,
    *mut *mut c_void,
) -> Hresult;
type CopyResourceFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void);
type MapFn = unsafe extern "system" fn(
    *mut c_void,
    *mut c_void,
    u32,
    u32,
    u32,
    *mut MappedSubresource,
) -> Hresult;
type UnmapFn = unsafe extern "system" fn(*mut c_void, *mut c_void, u32);

struct DesktopDuplication {
    _device: ComPtr,
    context: ComPtr,
    duplication: ComPtr,
    staging: ComPtr,
    desc: OutduplDesc,
    pixel_format: PixelFormat,
}

// SAFETY: the COM interfaces are created, used and released exclusively by
// the dedicated capture thread; the object is moved into that thread before
// any call so no sharing crosses threads.
unsafe impl Send for DesktopDuplication {}

impl DesktopDuplication {
    fn open() -> Result<Self, String> {
        let mut factory_raw: *mut c_void = ptr::null_mut();
        // SAFETY: the IID and output pointer are valid for the call.
        let hr = unsafe { CreateDXGIFactory1(&IID_IDXGI_FACTORY1, &mut factory_raw) };
        if hr < 0 {
            return Err(format!("CreateDXGIFactory1 failed: hr=0x{:08X}", hr as u32));
        }
        let factory = ComPtr::new(factory_raw)
            .ok_or_else(|| "CreateDXGIFactory1 returned null".to_string())?;
        let enum_adapter: EnumAdapters1Fn = com_method!(factory.as_ptr(), 12, EnumAdapters1Fn);
        let mut last_error = String::from("no DXGI adapter/output available");
        let mut adapter_index = 0_u32;
        loop {
            let mut adapter_raw: *mut c_void = ptr::null_mut();
            // SAFETY: live factory, index loop until NOT_FOUND.
            let hr = unsafe { enum_adapter(factory.as_ptr(), adapter_index, &mut adapter_raw) };
            if hr < 0 {
                if hr as u32 == DXGI_ERROR_NOT_FOUND {
                    break;
                }
                return Err(format!(
                    "IDXGIFactory1::EnumAdapters1({adapter_index}) failed: hr=0x{:08X}",
                    hr as u32
                ));
            }
            let Some(adapter) = ComPtr::new(adapter_raw) else {
                break;
            };
            adapter_index += 1;
            match open_for_adapter(&adapter) {
                Ok(duplication) => return Ok(duplication),
                Err(error) => last_error = error,
            }
        }
        Err(last_error)
    }

    fn capture_into(&self, data: &mut Vec<u8>) -> Result<Option<()>, String> {
        let mut info = OutduplFrameInfo::default();
        let mut resource_raw: *mut c_void = ptr::null_mut();
        let acquire: AcquireNextFrameFn =
            com_method!(self.duplication.as_ptr(), 8, AcquireNextFrameFn);
        // SAFETY: live duplication interface, info/resource out pointers valid.
        let hr = unsafe {
            acquire(
                self.duplication.as_ptr(),
                ACQUIRE_TIMEOUT_MS,
                &mut info,
                &mut resource_raw,
            )
        };
        if hr < 0 {
            return match hr as u32 {
                DXGI_ERROR_WAIT_TIMEOUT => Ok(None),
                DXGI_ERROR_ACCESS_LOST => Err(
                    "DXGI desktop duplication access lost (mode change or secure desktop)".into(),
                ),
                other => Err(format!(
                    "IDXGIOutputDuplication::AcquireNextFrame failed: hr=0x{other:08X}"
                )),
            };
        }
        let _ = info.accumulated_frames;
        let Some(resource) = ComPtr::new(resource_raw) else {
            return Ok(None);
        };
        let release_frame: ReleaseFrameFn =
            com_method!(self.duplication.as_ptr(), 14, ReleaseFrameFn);
        let result = (|| -> Result<Option<()>, String> {
            let mut texture_raw: *mut c_void = ptr::null_mut();
            let query: QueryInterfaceFn = com_method!(resource.as_ptr(), 0, QueryInterfaceFn);
            // SAFETY: resource is a live IDXGIResource; QI for ID3D11Texture2D.
            let hr = unsafe { query(resource.as_ptr(), &IID_ID3D11_TEXTURE2D, &mut texture_raw) };
            if hr < 0 {
                return Err(format!(
                    "IDXGIResource::QueryInterface(ID3D11Texture2D) failed: hr=0x{:08X}",
                    hr as u32
                ));
            }
            let Some(texture) = ComPtr::new(texture_raw) else {
                return Err("ID3D11Texture2D is null".into());
            };
            let copy: CopyResourceFn = com_method!(self.context.as_ptr(), 47, CopyResourceFn);
            // SAFETY: both textures belong to the same D3D11 device.
            unsafe {
                copy(
                    self.context.as_ptr(),
                    self.staging.as_ptr(),
                    texture.as_ptr(),
                );
            }
            let mut mapped = MappedSubresource::default();
            let map: MapFn = com_method!(self.context.as_ptr(), 14, MapFn);
            // SAFETY: staging texture was created with CPU read access.
            let hr = unsafe {
                map(
                    self.context.as_ptr(),
                    self.staging.as_ptr(),
                    0,
                    D3D11_MAP_READ,
                    0,
                    &mut mapped,
                )
            };
            if hr < 0 {
                return Err(format!(
                    "ID3D11DeviceContext::Map failed: hr=0x{:08X}",
                    hr as u32
                ));
            }
            let unmap: UnmapFn = com_method!(self.context.as_ptr(), 15, UnmapFn);
            let row_bytes = self.desc.mode_desc.width as usize * 4;
            let pitch = mapped.row_pitch as usize;
            let height = self.desc.mode_desc.height as usize;
            if mapped.data.is_null() || pitch < row_bytes {
                // SAFETY: mapped staging texture.
                unsafe {
                    unmap(self.context.as_ptr(), self.staging.as_ptr(), 0);
                }
                return Err("DXGI staging texture has an invalid layout".into());
            }
            // TODO(opt-hw): the staging texture readback is a CPU copy of the
            // whole desktop every frame. Move BGRA->NV12 to a D3D11 VideoProcessor
            // or compute shader and share the output texture zero-copy with the
            // encoder; the row loop below is also a scalar memcpy candidate for
            // SIMD/non-temporal stores once profiling justifies it.
            data.clear();
            data.reserve(row_bytes * height);
            for row in 0..height {
                // SAFETY: mapped pointer exposes `pitch * height` readable bytes.
                let source = unsafe {
                    std::slice::from_raw_parts(mapped.data.cast::<u8>().add(row * pitch), row_bytes)
                };
                data.extend_from_slice(source);
            }
            // SAFETY: unmaps the staging texture mapped above.
            unsafe {
                unmap(self.context.as_ptr(), self.staging.as_ptr(), 0);
            }
            Ok(Some(()))
        })();
        // SAFETY: every acquired frame must be released, even on error paths.
        unsafe {
            let _ = release_frame(self.duplication.as_ptr());
        }
        result
    }
}

fn open_for_adapter(adapter: &ComPtr) -> Result<DesktopDuplication, String> {
    let mut device_raw: *mut c_void = ptr::null_mut();
    let mut context_raw: *mut c_void = ptr::null_mut();
    let mut feature_level = 0_u32;
    // SAFETY: adapter is a live IDXGIAdapter; out pointers are local.
    let hr = unsafe {
        D3D11CreateDevice(
            adapter.as_ptr(),
            D3D_DRIVER_TYPE_HARDWARE,
            ptr::null_mut(),
            0,
            ptr::null(),
            0,
            D3D11_SDK_VERSION,
            &mut device_raw,
            &mut feature_level,
            &mut context_raw,
        )
    };
    if hr < 0 {
        return Err(format!("D3D11CreateDevice failed: hr=0x{:08X}", hr as u32));
    }
    let _ = feature_level;
    let device = ComPtr::new(device_raw).ok_or_else(|| "D3D11 device is null".to_string())?;
    let context =
        ComPtr::new(context_raw).ok_or_else(|| "D3D11 immediate context is null".to_string())?;

    let enum_output: EnumOutputsFn = com_method!(adapter.as_ptr(), 7, EnumOutputsFn);
    let mut output_index = 0_u32;
    let mut last_error = String::from("no DXGI output on adapter");
    loop {
        let mut output_raw: *mut c_void = ptr::null_mut();
        // SAFETY: live adapter, index loop until NOT_FOUND.
        let hr = unsafe { enum_output(adapter.as_ptr(), output_index, &mut output_raw) };
        if hr < 0 {
            if hr as u32 == DXGI_ERROR_NOT_FOUND {
                break;
            }
            return Err(format!(
                "IDXGIAdapter1::EnumOutputs({output_index}) failed: hr=0x{:08X}",
                hr as u32
            ));
        }
        let Some(output) = ComPtr::new(output_raw) else {
            break;
        };
        output_index += 1;
        let mut output1_raw: *mut c_void = ptr::null_mut();
        let query: QueryInterfaceFn = com_method!(output.as_ptr(), 0, QueryInterfaceFn);
        // SAFETY: output is a live IDXGIOutput; QI for IDXGIOutput1.
        let hr = unsafe { query(output.as_ptr(), &IID_IDXGI_OUTPUT1, &mut output1_raw) };
        if hr < 0 {
            last_error = format!(
                "QueryInterface(IDXGIOutput1) failed: hr=0x{:08X}",
                hr as u32
            );
            continue;
        }
        let Some(output1) = ComPtr::new(output1_raw) else {
            continue;
        };
        let mut duplication_raw: *mut c_void = ptr::null_mut();
        let duplicate: DuplicateOutputFn = com_method!(output1.as_ptr(), 22, DuplicateOutputFn);
        // SAFETY: device and output1 are live and compatible.
        let hr = unsafe { duplicate(output1.as_ptr(), device.as_ptr(), &mut duplication_raw) };
        if hr < 0 {
            last_error = format!(
                "IDXGIOutput1::DuplicateOutput failed: hr=0x{:08X}",
                hr as u32
            );
            continue;
        }
        let Some(duplication) = ComPtr::new(duplication_raw) else {
            continue;
        };
        let mut desc = OutduplDesc::default();
        let get_desc: GetDescOutduplFn = com_method!(duplication.as_ptr(), 7, GetDescOutduplFn);
        // SAFETY: live duplication interface and local desc.
        unsafe {
            get_desc(duplication.as_ptr(), &mut desc);
        }
        if desc.mode_desc.width == 0 || desc.mode_desc.height == 0 {
            last_error = "DXGI output reports zero dimensions".into();
            continue;
        }
        let pixel_format = match desc.mode_desc.format {
            DXGI_FORMAT_B8G8R8A8_UNORM => PixelFormat::Bgra8,
            DXGI_FORMAT_B8G8R8X8_UNORM => PixelFormat::Bgrx8,
            DXGI_FORMAT_R8G8B8A8_UNORM => PixelFormat::Rgba8,
            other => {
                last_error = format!("unsupported DXGI output format {other}");
                continue;
            }
        };
        let staging_desc = Texture2dDesc {
            width: desc.mode_desc.width,
            height: desc.mode_desc.height,
            mip_levels: 1,
            array_size: 1,
            format: desc.mode_desc.format,
            sample_count: 1,
            sample_quality: 0,
            usage: D3D11_USAGE_STAGING,
            bind_flags: 0,
            cpu_access_flags: D3D11_CPU_ACCESS_READ,
            misc_flags: 0,
        };
        let mut staging_raw: *mut c_void = ptr::null_mut();
        let create_texture: CreateTexture2dFn = com_method!(device.as_ptr(), 5, CreateTexture2dFn);
        // SAFETY: device is live; staging descriptor is valid.
        let hr = unsafe {
            create_texture(
                device.as_ptr(),
                &staging_desc,
                ptr::null(),
                &mut staging_raw,
            )
        };
        if hr < 0 {
            last_error = format!(
                "ID3D11Device::CreateTexture2D(staging) failed: hr=0x{:08X}",
                hr as u32
            );
            continue;
        }
        let Some(staging) = ComPtr::new(staging_raw) else {
            last_error = "staging texture is null".into();
            continue;
        };
        return Ok(DesktopDuplication {
            _device: device,
            context,
            duplication,
            staging,
            desc,
            pixel_format,
        });
    }
    Err(last_error)
}

struct CapturedFrame {
    frame: RawVideoFrame,
    instant: Instant,
}

struct QueueState {
    frames: VecDeque<CapturedFrame>,
    error: Option<String>,
    closed: bool,
    dropped: u64,
}

struct QueueShared {
    state: Mutex<QueueState>,
    ready: Condvar,
}

struct DxgiCaptureState {
    shared: Arc<QueueShared>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

pub(crate) struct DxgiVideoSource {
    backend: DxgiCaptureState,
    last_instant: Option<Instant>,
}

// SAFETY: the public handle only shares the mutex-protected queue and the stop
// flag; all COM objects live and die on the capture thread.
unsafe impl Send for DxgiVideoSource {}

impl VideoCaptureSource for DxgiVideoSource {
    fn info(&self) -> CaptureBackendInfo {
        CaptureBackendInfo {
            kind: CaptureBackendKind::DxgiDesktopDuplication,
            name: "DXGI Desktop Duplication".into(),
            video: true,
            audio: false,
            availability: CaptureAvailability::Live,
            reason: "IDXGIOutputDuplication with D3D11 staging readback".into(),
        }
    }

    fn next_frame(&mut self) -> Result<RawVideoFrame, CaptureError> {
        let deadline = Instant::now() + Duration::from_millis(250);
        let mut state = self
            .backend
            .shared
            .state
            .lock()
            .map_err(|_| CaptureError::Backend("DXGI queue mutex poisoned".into()))?;
        loop {
            if let Some(captured) = state.frames.pop_front() {
                self.last_instant = Some(captured.instant);
                return Ok(captured.frame);
            }
            if let Some(error) = &state.error {
                return Err(CaptureError::Backend(error.clone()));
            }
            if state.closed {
                return Err(CaptureError::Backend(
                    "DXGI capture stream is closed".into(),
                ));
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(CaptureError::Timeout);
            }
            let wait = deadline.duration_since(now).min(Duration::from_millis(100));
            let (guard, _) = self
                .backend
                .shared
                .ready
                .wait_timeout(state, wait)
                .map_err(|_| CaptureError::Backend("DXGI queue condvar poisoned".into()))?;
            state = guard;
        }
    }

    fn last_frame_instant(&self) -> Option<Instant> {
        self.last_instant
    }
}

impl Drop for DxgiVideoSource {
    fn drop(&mut self) {
        self.backend.stop.store(true, Ordering::Release);
        if let Ok(mut state) = self.backend.shared.state.lock() {
            state.closed = true;
            self.backend.shared.ready.notify_all();
        }
        if let Some(thread) = self.backend.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(crate) fn open_dxgi_video(
    settings: &crate::VideoCaptureSettings,
) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
    if settings.fps == 0 {
        return Err(CaptureError::InvalidConfig(
            "DXGI capture fps must be non-zero".into(),
        ));
    }
    liucast_log::info!(
        "capture::dxgi",
        "open requested={}x{}@{} format={:?}",
        settings.width,
        settings.height,
        settings.fps,
        settings.format
    );
    let shared = Arc::new(QueueShared {
        state: Mutex::new(QueueState {
            frames: VecDeque::new(),
            error: None,
            closed: false,
            dropped: 0,
        }),
        ready: Condvar::new(),
    });
    let stop = Arc::new(AtomicBool::new(false));
    let thread_shared = Arc::clone(&shared);
    let thread_stop = Arc::clone(&stop);
    let requested_fps = settings.fps;
    let thread = thread::Builder::new()
        .name("liucast-dxgi".into())
        .spawn(move || {
            let com = match ComScope::enter() {
                Ok(com) => com,
                Err(error) => {
                    liucast_log::error!("capture::dxgi", "COM init failed: {error}");
                    if let Ok(mut state) = thread_shared.state.lock() {
                        state.error = Some(error);
                        state.closed = true;
                        thread_shared.ready.notify_all();
                    }
                    return;
                }
            };
            let duplication = match DesktopDuplication::open() {
                Ok(duplication) => duplication,
                Err(error) => {
                    liucast_log::error!("capture::dxgi", "open failed: {error}");
                    if let Ok(mut state) = thread_shared.state.lock() {
                        state.error = Some(error);
                        state.closed = true;
                        thread_shared.ready.notify_all();
                    }
                    return;
                }
            };
            let width = duplication.desc.mode_desc.width;
            let height = duplication.desc.mode_desc.height;
            let format = duplication.pixel_format;
            liucast_log::info!(
                "capture::dxgi",
                "desktop duplication opened: {width}x{height} format={format:?} raw_format={} refresh={}x{}",
                duplication.desc.mode_desc.format,
                duplication.desc.mode_desc.refresh_rate.num,
                duplication.desc.mode_desc.refresh_rate.den
            );
            let mut data = Vec::new();
            let mut frame_index = 0_u64;
            while !thread_stop.load(Ordering::Acquire) {
                match duplication.capture_into(&mut data) {
                    Ok(Some(())) => {
                        let instant = Instant::now();
                        let frame = RawVideoFrame {
                            width,
                            height,
                            format,
                            stride: width as usize * 4,
                            pts: frame_index as i64,
                            dts: frame_index as i64,
                            timebase_num: 1,
                            timebase_den: requested_fps,
                            // The queue owns the frame; the next capture clears
                            // and reuses the previous allocation.
                            data: std::mem::take(&mut data),
                        };
                        if frame_index == 0 {
                            liucast_log::info!(
                                "capture::dxgi",
                                "first frame {width}x{height} bytes={} format={format:?}",
                                frame.data.len()
                            );
                        }
                        frame_index = frame_index.wrapping_add(1);
                        if let Ok(mut state) = thread_shared.state.lock() {
                            if state.closed {
                                break;
                            }
                            if state.frames.len() >= QUEUE_CAPACITY {
                                state.frames.pop_front();
                                state.dropped += 1;
                                if state.dropped == 1 || state.dropped % 120 == 0 {
                                    liucast_log::warn!(
                                        "capture::dxgi",
                                        "queue full: dropped oldest frame (dropped_total={})",
                                        state.dropped
                                    );
                                }
                            }
                            state.frames.push_back(CapturedFrame { frame, instant });
                            thread_shared.ready.notify_one();
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        liucast_log::error!("capture::dxgi", "capture failed: {error}");
                        if let Ok(mut state) = thread_shared.state.lock() {
                            state.error = Some(error);
                            state.closed = true;
                            thread_shared.ready.notify_all();
                        }
                        break;
                    }
                }
            }
            drop(duplication);
            drop(com);
        })
        .map_err(|error| CaptureError::Backend(format!("spawn DXGI thread: {error}")))?;

    // Wait for the thread to report either the first frame or an error.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut state = shared
            .state
            .lock()
            .map_err(|_| CaptureError::Backend("DXGI queue mutex poisoned".into()))?;
        if let Some(error) = state.error.take() {
            return Err(CaptureError::Backend(error));
        }
        if !state.frames.is_empty() {
            drop(state);
            return Ok(Box::new(DxgiVideoSource {
                backend: DxgiCaptureState {
                    shared,
                    stop,
                    thread: Some(thread),
                },
                last_instant: None,
            }));
        }
        if Instant::now() >= deadline {
            return Err(CaptureError::Timeout);
        }
        let (guard, _) = shared
            .ready
            .wait_timeout(state, Duration::from_millis(100))
            .map_err(|_| CaptureError::Backend("DXGI queue condvar poisoned".into()))?;
        drop(guard);
    }
}
