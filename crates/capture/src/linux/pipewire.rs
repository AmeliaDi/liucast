//! Native PipeWire raw-video capture loaded dynamically from `libpipewire-0.3`.
//!
//! The stream can either connect to a portal-provided remote fd plus node id
//! or to the session daemon for an explicit target node. Frames are copied
//! once from the mapped PipeWire buffer into a bounded queue; see the
//! `TODO(opt-hw)` note on the process callback for the DMA-BUF/zero-copy path.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use liucast_codec::RawVideoFrame;

use super::dbus::PortalSession;
use super::dl::Library;
use super::pod::{
    format_to_pixel_format, parse_video_format_pod, raw_video_format_pod, SPA_PARAM_FORMAT,
    SPA_VIDEO_FORMAT_BGRX,
};
use super::CaptureError;
use crate::{VideoCaptureSettings, VideoCaptureSource};

const PW_DIRECTION_INPUT: c_int = 0;
const PW_STREAM_FLAG_AUTOCONNECT: u32 = 1;
const PW_STREAM_FLAG_MAP_BUFFERS: u32 = 4;
const PW_ID_ANY: u32 = u32::MAX;
const PW_STREAM_STATE_ERROR: c_int = -1;
const PW_STREAM_STATE_STREAMING: c_int = 3;
const PW_VERSION_STREAM_EVENTS: u32 = 2;
const QUEUE_CAPACITY: usize = 8;

extern "C" {
    fn close(fd: c_int) -> c_int;
}

type StateChangedFn = Option<unsafe extern "C" fn(*mut c_void, c_int, c_int, *const c_char)>;
type ParamChangedFn = Option<unsafe extern "C" fn(*mut c_void, u32, *const c_void)>;
type ProcessFn = Option<unsafe extern "C" fn(*mut c_void)>;

#[repr(C)]
struct PwStreamEvents {
    version: u32,
    destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    state_changed: StateChangedFn,
    control_info: Option<unsafe extern "C" fn(*mut c_void, u32, *const c_void)>,
    io_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *mut c_void, u32)>,
    param_changed: ParamChangedFn,
    add_buffer: Option<unsafe extern "C" fn(*mut c_void, *mut PwBuffer)>,
    remove_buffer: Option<unsafe extern "C" fn(*mut c_void, *mut PwBuffer)>,
    process: ProcessFn,
    drained: Option<unsafe extern "C" fn(*mut c_void)>,
    command: Option<unsafe extern "C" fn(*mut c_void, *const c_void)>,
    trigger_done: Option<unsafe extern "C" fn(*mut c_void)>,
}

#[repr(C)]
struct PwBuffer {
    buffer: *mut SpaBuffer,
    user_data: *mut c_void,
    size: u64,
    requested: u64,
    time: u64,
}

#[repr(C)]
struct SpaBuffer {
    n_metas: u32,
    n_datas: u32,
    metas: *mut c_void,
    datas: *mut SpaData,
}

#[repr(C)]
struct SpaData {
    type_: u32,
    flags: u32,
    fd: i64,
    mapoffset: u32,
    maxsize: u32,
    data: *mut c_void,
    chunk: *mut SpaChunk,
}

#[repr(C)]
struct SpaChunk {
    offset: u32,
    size: u32,
    stride: i32,
    flags: i32,
}

type PwInit = unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char);
type PwMainLoopNew = unsafe extern "C" fn(*const c_void) -> *mut c_void;
type PwMainLoopGetLoop = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type PwMainLoopRun = unsafe extern "C" fn(*mut c_void) -> c_int;
type PwMainLoopQuit = unsafe extern "C" fn(*mut c_void) -> c_int;
type PwMainLoopDestroy = unsafe extern "C" fn(*mut c_void);
type PwContextNew = unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void;
type PwContextConnect = unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void;
type PwContextConnectFd =
    unsafe extern "C" fn(*mut c_void, c_int, *mut c_void, usize) -> *mut c_void;
type PwContextDestroy = unsafe extern "C" fn(*mut c_void);
type PwCoreDisconnect = unsafe extern "C" fn(*mut c_void) -> c_int;
type PwPropertiesNew = unsafe extern "C" fn(*const c_char, ...) -> *mut c_void;
type PwStreamNewSimple = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    *mut c_void,
    *const PwStreamEvents,
    *mut c_void,
) -> *mut c_void;
type PwStreamConnect =
    unsafe extern "C" fn(*mut c_void, c_int, u32, u32, *const *const c_void, u32) -> c_int;
type PwStreamDisconnect = unsafe extern "C" fn(*mut c_void) -> c_int;
type PwStreamDestroy = unsafe extern "C" fn(*mut c_void);
type PwStreamDequeue = unsafe extern "C" fn(*mut c_void) -> *mut PwBuffer;
type PwStreamQueue = unsafe extern "C" fn(*mut c_void, *mut PwBuffer) -> c_int;

struct PipeWireApi {
    _lib: Library,
    init: PwInit,
    main_loop_new: PwMainLoopNew,
    main_loop_get_loop: PwMainLoopGetLoop,
    main_loop_run: PwMainLoopRun,
    main_loop_quit: PwMainLoopQuit,
    main_loop_destroy: PwMainLoopDestroy,
    context_new: PwContextNew,
    context_connect: PwContextConnect,
    context_connect_fd: PwContextConnectFd,
    context_destroy: PwContextDestroy,
    core_disconnect: PwCoreDisconnect,
    properties_new: PwPropertiesNew,
    stream_new_simple: PwStreamNewSimple,
    stream_connect: PwStreamConnect,
    stream_disconnect: PwStreamDisconnect,
    stream_destroy: PwStreamDestroy,
    stream_dequeue: PwStreamDequeue,
    stream_queue: PwStreamQueue,
}

impl PipeWireApi {
    fn load() -> Result<Self, String> {
        let lib = Library::open("libpipewire-0.3.so.0")?;
        // SAFETY: all symbols come from the live libpipewire-0.3 handle and the
        // signatures mirror pipewire/stream.h, core.h, context.h and main-loop.h.
        Ok(Self {
            init: unsafe { lib.symbol("pw_init")? },
            main_loop_new: unsafe { lib.symbol("pw_main_loop_new")? },
            main_loop_get_loop: unsafe { lib.symbol("pw_main_loop_get_loop")? },
            main_loop_run: unsafe { lib.symbol("pw_main_loop_run")? },
            main_loop_quit: unsafe { lib.symbol("pw_main_loop_quit")? },
            main_loop_destroy: unsafe { lib.symbol("pw_main_loop_destroy")? },
            context_new: unsafe { lib.symbol("pw_context_new")? },
            context_connect: unsafe { lib.symbol("pw_context_connect")? },
            context_connect_fd: unsafe { lib.symbol("pw_context_connect_fd")? },
            context_destroy: unsafe { lib.symbol("pw_context_destroy")? },
            core_disconnect: unsafe { lib.symbol("pw_core_disconnect")? },
            properties_new: unsafe { lib.symbol("pw_properties_new")? },
            stream_new_simple: unsafe { lib.symbol("pw_stream_new_simple")? },
            stream_connect: unsafe { lib.symbol("pw_stream_connect")? },
            stream_disconnect: unsafe { lib.symbol("pw_stream_disconnect")? },
            stream_destroy: unsafe { lib.symbol("pw_stream_destroy")? },
            stream_dequeue: unsafe { lib.symbol("pw_stream_dequeue_buffer")? },
            stream_queue: unsafe { lib.symbol("pw_stream_queue_buffer")? },
            _lib: lib,
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct FormatState {
    width: u32,
    height: u32,
    format: u32,
    fps: u32,
}

struct CapturedFrame {
    frame: RawVideoFrame,
    instant: Instant,
}

struct QueueState {
    frames: std::collections::VecDeque<CapturedFrame>,
    closed: bool,
    error: Option<String>,
    streaming: bool,
    state: c_int,
    format: FormatState,
    frame_index: u64,
    dropped: u64,
}

struct CaptureShared {
    queue: Mutex<QueueState>,
    ready: Condvar,
}

impl CaptureShared {
    fn new(format: FormatState) -> Self {
        Self {
            queue: Mutex::new(QueueState {
                frames: std::collections::VecDeque::new(),
                closed: false,
                error: None,
                streaming: false,
                state: 0,
                format,
                frame_index: 0,
                dropped: 0,
            }),
            ready: Condvar::new(),
        }
    }

    fn fail(&self, message: impl Into<String>) {
        if let Ok(mut state) = self.queue.lock() {
            if state.error.is_none() {
                state.error = Some(message.into());
            }
            state.closed = true;
            self.ready.notify_all();
        }
    }
}

struct CaptureContext {
    stream: AtomicPtr<c_void>,
    shared: Arc<CaptureShared>,
    dequeue: PwStreamDequeue,
    queue: PwStreamQueue,
    events: PwStreamEvents,
}

unsafe extern "C" fn state_changed_callback(
    data: *mut c_void,
    _old: c_int,
    new_state: c_int,
    error: *const c_char,
) {
    if data.is_null() {
        return;
    }
    // SAFETY: `data` is the CaptureContext owned by PipeWireVideoSource and
    // remains alive until the stream is destroyed.
    let context = unsafe { &*(data as *const CaptureContext) };
    if let Ok(mut state) = context.shared.queue.lock() {
        let previous = state.state;
        state.state = new_state;
        if new_state == PW_STREAM_STATE_STREAMING {
            state.streaming = true;
        }
        if new_state == PW_STREAM_STATE_ERROR {
            let detail = if error.is_null() {
                "PipeWire stream entered error state".to_string()
            } else {
                // SAFETY: error is a NUL-terminated string owned by PipeWire
                // for the duration of the callback.
                unsafe { CStr::from_ptr(error) }
                    .to_string_lossy()
                    .into_owned()
            };
            liucast_log::error!(
                "capture::pipewire",
                "state_changed old={previous} new={new_state} error={detail}"
            );
            state.error = Some(detail);
            state.closed = true;
        } else {
            liucast_log::debug!(
                "capture::pipewire",
                "state_changed old={previous} new={new_state}"
            );
        }
        context.shared.ready.notify_all();
    }
}

unsafe extern "C" fn param_changed_callback(data: *mut c_void, id: u32, param: *const c_void) {
    if data.is_null() || param.is_null() || id != SPA_PARAM_FORMAT {
        return;
    }
    // SAFETY: data is CaptureContext; param points to a valid spa_pod while
    // the callback runs. We read only bounded header/body fields.
    let context = unsafe { &*(data as *const CaptureContext) };
    let header = unsafe { std::slice::from_raw_parts(param.cast::<u8>(), 8) };
    let body_size = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
    if body_size > 4096 {
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(param.cast::<u8>(), body_size + 8) };
    if let Some(parsed) = parse_video_format_pod(bytes) {
        if let Ok(mut state) = context.shared.queue.lock() {
            let width = if parsed.width > 0 {
                parsed.width
            } else {
                state.format.width
            };
            let height = if parsed.height > 0 {
                parsed.height
            } else {
                state.format.height
            };
            let fps = if parsed.fps_num > 0 && parsed.fps_den > 0 {
                (parsed.fps_num / parsed.fps_den.max(1)).max(1)
            } else {
                state.format.fps
            };
            liucast_log::info!(
                "capture::pipewire",
                "param_changed format width={width} height={height} spa_format={} fps={fps}",
                parsed.format
            );
            state.format = FormatState {
                width,
                height,
                format: parsed.format,
                fps,
            };
            context.shared.ready.notify_all();
        }
    }
}

unsafe extern "C" fn process_callback(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    // SAFETY: data is CaptureContext whose Arc<CaptureShared> lives until the
    // stream is destroyed after the main loop thread exits.
    let context = unsafe { &*(data as *const CaptureContext) };
    let stream = context.stream.load(Ordering::Acquire);
    if stream.is_null() {
        return;
    }
    for _ in 0..16 {
        // SAFETY: stream is a live pw_stream; returned buffer stays owned by
        // PipeWire until queued back below.
        let buffer = unsafe { (context.dequeue)(stream) };
        if buffer.is_null() {
            break;
        }
        copy_pipewire_buffer(context, buffer);
        // SAFETY: buffer was just dequeued from this stream and is recycled.
        let _ = unsafe { (context.queue)(stream, buffer) };
    }
}

fn copy_pipewire_buffer(context: &CaptureContext, buffer: *mut PwBuffer) {
    // SAFETY: buffer is a valid pw_buffer from pw_stream_dequeue_buffer.
    let pw_buffer = unsafe { &*buffer };
    if pw_buffer.buffer.is_null() {
        return;
    }
    // SAFETY: pw_buffer owns a valid spa_buffer.
    let spa = unsafe { &*pw_buffer.buffer };
    if spa.n_datas == 0 || spa.datas.is_null() {
        return;
    }
    // SAFETY: datas points to spa.n_datas entries; we use the first plane.
    let data = unsafe { &*spa.datas };
    if data.chunk.is_null() || data.data.is_null() {
        context
            .shared
            .fail("PipeWire returned a buffer that is not CPU-mapped");
        return;
    }
    // SAFETY: chunk pointer checked non-null.
    let chunk = unsafe { &*data.chunk };
    let (format, frame_index) = {
        let Ok(state) = context.shared.queue.lock() else {
            return;
        };
        (state.format, state.frame_index)
    };
    let Some(pixel_format) = format_to_pixel_format(format.format) else {
        liucast_log::error!(
            "capture::pipewire",
            "unsupported negotiated spa_format={} (expected BGRx/RGBx)",
            format.format
        );
        context.shared.fail(format!(
            "PipeWire negotiated unsupported video format {} (expected BGRx/RGBx)",
            format.format
        ));
        return;
    };
    let width = format.width as usize;
    let height = format.height as usize;
    if width == 0 || height == 0 {
        return;
    }
    let row_bytes = match width.checked_mul(4) {
        Some(value) => value,
        None => {
            context.shared.fail("PipeWire frame row size overflow");
            return;
        }
    };
    let stride = if chunk.stride > 0 {
        chunk.stride as usize
    } else {
        row_bytes
    };
    if stride < row_bytes {
        context
            .shared
            .fail("PipeWire frame stride is smaller than width * 4");
        return;
    }
    let Some(copy_len) = height
        .checked_sub(1)
        .and_then(|rows| rows.checked_mul(stride))
        .and_then(|offset| offset.checked_add(row_bytes))
    else {
        context.shared.fail("PipeWire frame size overflow");
        return;
    };
    let maxsize = data.maxsize as usize;
    if maxsize == 0 {
        context.shared.fail("PipeWire buffer has zero maxsize");
        return;
    }
    let offset = (chunk.offset as usize) % maxsize;
    let available = maxsize.saturating_sub(offset);
    if (chunk.size as usize) < copy_len || available < copy_len {
        context.shared.fail(format!(
            "PipeWire chunk is too small: size={} available={} needed={copy_len}",
            chunk.size, available
        ));
        return;
    }
    // TODO(opt-hw): this is the single CPU copy from PipeWire's mapped BGRx
    // buffer into an owned frame. Import DMA-BUF directly into VA-API surfaces
    // (zero-copy) and vectorize the later BGRx/RGBA -> NV12 conversion with
    // AVX2/SSE2 on x86_64 and NEON on aarch64 once profiling justifies it.
    // SAFETY: checked available >= copy_len bytes starting at data + offset.
    let bytes = unsafe { std::slice::from_raw_parts(data.data.cast::<u8>().add(offset), copy_len) };
    let data_copy = bytes.to_vec();
    let data_len = data_copy.len();
    let instant = Instant::now();
    let frame = RawVideoFrame {
        width: format.width,
        height: format.height,
        format: pixel_format,
        stride,
        pts: frame_index as i64,
        dts: frame_index as i64,
        timebase_num: 1,
        timebase_den: format.fps.max(1),
        data: data_copy,
    };
    if let Ok(mut state) = context.shared.queue.lock() {
        if state.closed {
            return;
        }
        state.frame_index = state.frame_index.wrapping_add(1);
        if frame_index == 0 {
            liucast_log::info!(
                "capture::pipewire",
                "first frame {}x{} format={format:?} stride={stride} len={} chunk_size={} chunk_stride={}",
                format.width,
                format.height,
                data_len,
                chunk.size,
                chunk.stride
            );
        }
        if state.frames.len() >= QUEUE_CAPACITY {
            state.frames.pop_front();
            state.dropped += 1;
            // Log the first loss and every 120 afterwards so a slow consumer
            // cannot flood the trace with one line per frame.
            if state.dropped == 1 || state.dropped % 120 == 0 {
                liucast_log::warn!(
                    "capture::pipewire",
                    "queue full: dropped oldest frame (dropped_total={})",
                    state.dropped
                );
            }
        }
        state.frames.push_back(CapturedFrame { frame, instant });
        context.shared.ready.notify_one();
    }
}

enum PipeWireTarget {
    Daemon {
        target_id: u32,
        target_object: Option<String>,
    },
    Portal {
        node_id: u32,
    },
}

struct PipeWireResources {
    api: PipeWireApi,
    main_loop: *mut c_void,
    context: *mut c_void,
    core: *mut c_void,
    stream: *mut c_void,
    _portal: Option<PortalSession>,
}

impl Drop for PipeWireResources {
    fn drop(&mut self) {
        // SAFETY: all PipeWire objects were created successfully and the main
        // loop thread has been joined before this resources value is dropped.
        unsafe {
            if !self.stream.is_null() {
                let _ = (self.api.stream_disconnect)(self.stream);
                (self.api.stream_destroy)(self.stream);
            }
            if !self.core.is_null() {
                let _ = (self.api.core_disconnect)(self.core);
            }
            if !self.context.is_null() {
                (self.api.context_destroy)(self.context);
            }
            if !self.main_loop.is_null() {
                (self.api.main_loop_destroy)(self.main_loop);
            }
        }
    }
}

struct LoopThread {
    main_loop: *mut c_void,
    quit: PwMainLoopQuit,
    join: Option<JoinHandle<()>>,
}

// SAFETY: main_loop is owned by this wrapper and quit/join are only used after
// the setup completes; PipeWire main loop destruction happens after join.
unsafe impl Send for LoopThread {}

impl LoopThread {
    fn stop(&mut self) {
        if let Some(join) = self.join.take() {
            if !self.main_loop.is_null() {
                // SAFETY: main loop is running on `join` and quit wakes it.
                let _ = unsafe { (self.quit)(self.main_loop) };
            }
            let _ = join.join();
        }
    }
}

impl Drop for LoopThread {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(crate) struct PipeWireVideoSource {
    shared: Arc<CaptureShared>,
    context: Box<CaptureContext>,
    resources: Option<PipeWireResources>,
    loop_thread: LoopThread,
    last_instant: Option<Instant>,
}

// SAFETY: the PipeWire stream/main-loop pointers are used exclusively on the
// dedicated LoopThread; the source object is moved as a whole and Drop joins
// the thread before destroying resources. The context Box address is stable.
unsafe impl Send for PipeWireVideoSource {}

unsafe impl Send for CaptureContext {}

impl VideoCaptureSource for PipeWireVideoSource {
    fn info(&self) -> crate::CaptureBackendInfo {
        crate::CaptureBackendInfo {
            kind: crate::CaptureBackendKind::PipeWire,
            name: "PipeWire native video capture".into(),
            video: true,
            audio: false,
            availability: crate::CaptureAvailability::Live,
            reason: "PipeWire raw video stream".into(),
        }
    }

    fn next_frame(&mut self) -> Result<RawVideoFrame, CaptureError> {
        let deadline = Instant::now() + Duration::from_millis(250);
        let mut state = self
            .shared
            .queue
            .lock()
            .map_err(|_| CaptureError::Backend("PipeWire capture mutex poisoned".into()))?;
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
                    "PipeWire capture stream is closed".into(),
                ));
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(CaptureError::Timeout);
            }
            let wait = deadline.duration_since(now).min(Duration::from_millis(100));
            let (guard, _) =
                self.shared.ready.wait_timeout(state, wait).map_err(|_| {
                    CaptureError::Backend("PipeWire capture condvar poisoned".into())
                })?;
            state = guard;
        }
    }

    fn last_frame_instant(&self) -> Option<Instant> {
        self.last_instant
    }
}

impl Drop for PipeWireVideoSource {
    fn drop(&mut self) {
        liucast_log::debug!(
            "capture::pipewire",
            "PipeWireVideoSource drop: stopping loop thread"
        );
        if let Ok(mut state) = self.shared.queue.lock() {
            state.closed = true;
            state.frames.clear();
            self.shared.ready.notify_all();
        }
        self.loop_thread.stop();
        self.resources.take();
        let _ = &self.context;
        liucast_log::debug!("capture::pipewire", "PipeWireVideoSource dropped");
    }
}

pub(crate) fn open_pipewire_video(
    settings: &VideoCaptureSettings,
    direct_target: Option<&str>,
    portal: Option<PortalSession>,
) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
    let mut portal_ref = portal;
    liucast_log::info!(
        "capture::pipewire",
        "open_pipewire_video requested {}x{}@{} target={:?}",
        settings.width,
        settings.height,
        settings.fps,
        direct_target
    );
    let api = PipeWireApi::load().map_err(|error| {
        liucast_log::error!("capture::pipewire", "libpipewire load failed: {error}");
        CaptureError::Backend(error)
    })?;
    // SAFETY: pw_init initializes process-global state; argc/argv pointers are
    // valid (argc=0 means no arguments are inspected).
    unsafe {
        let mut argc: c_int = 0;
        let mut argv: *mut *mut c_char = ptr::null_mut();
        (api.init)(&mut argc, &mut argv);
    }

    let (target, portal_size) = match &portal_ref {
        Some(session) => (
            PipeWireTarget::Portal {
                node_id: session.node_id(),
            },
            Some(session.size()),
        ),
        None => {
            let target = match direct_target {
                Some(value) if !value.is_empty() => match value.parse::<u32>() {
                    Ok(id) => PipeWireTarget::Daemon {
                        target_id: id,
                        target_object: None,
                    },
                    Err(_) => PipeWireTarget::Daemon {
                        target_id: PW_ID_ANY,
                        target_object: Some(value.to_string()),
                    },
                },
                _ => {
                    return Err(CaptureError::NotLive {
                        backend: crate::CaptureBackendKind::PipeWire,
                        reason: "PipeWire node target is required (settings.source, LIOCAST_PIPEWIRE_TARGET or numeric node id)".into(),
                    })
                }
            };
            (target, None)
        }
    };

    let width = if settings.width > 0 {
        settings.width
    } else if let Some((width, _)) = portal_size {
        width
    } else {
        return Err(CaptureError::InvalidConfig(
            "PipeWire video capture needs explicit non-zero width/height".into(),
        ));
    };
    let height = if settings.height > 0 {
        settings.height
    } else if let Some((_, height)) = portal_size {
        height
    } else {
        return Err(CaptureError::InvalidConfig(
            "PipeWire video capture needs explicit non-zero width/height".into(),
        ));
    };
    let fps = settings.fps.max(1);
    let format = FormatState {
        width,
        height,
        format: SPA_VIDEO_FORMAT_BGRX,
        fps,
    };
    let shared = Arc::new(CaptureShared::new(format));

    // SAFETY: pw_main_loop_new accepts NULL properties.
    let main_loop = unsafe { (api.main_loop_new)(ptr::null()) };
    if main_loop.is_null() {
        return Err(CaptureError::Backend(
            "pw_main_loop_new returned null".into(),
        ));
    }
    // SAFETY: main_loop is a live pw_main_loop.
    let loop_ptr = unsafe { (api.main_loop_get_loop)(main_loop) };
    if loop_ptr.is_null() {
        // SAFETY: main_loop is owned and not running.
        unsafe { (api.main_loop_destroy)(main_loop) };
        return Err(CaptureError::Backend(
            "pw_main_loop_get_loop returned null".into(),
        ));
    }
    // SAFETY: loop_ptr is live; NULL properties are allowed.
    let context_ptr = unsafe { (api.context_new)(loop_ptr, ptr::null_mut(), 0) };
    if context_ptr.is_null() {
        // SAFETY: main_loop is not running and exclusively owned.
        unsafe { (api.main_loop_destroy)(main_loop) };
        return Err(CaptureError::Backend("pw_context_new returned null".into()));
    }
    let core_ptr = match &target {
        PipeWireTarget::Portal { .. } => {
            let Some(portal) = portal_ref.as_mut() else {
                // SAFETY: context/main_loop are live and not running.
                unsafe {
                    (api.context_destroy)(context_ptr);
                    (api.main_loop_destroy)(main_loop);
                }
                return Err(CaptureError::Backend(
                    "portal target is missing its D-Bus session".into(),
                ));
            };
            let fd = portal.take_pipewire_fd();
            // SAFETY: context_ptr is live; fd is a duplicated portal socket and
            // ownership is transferred to PipeWire on success.
            let core = unsafe { (api.context_connect_fd)(context_ptr, fd, ptr::null_mut(), 0) };
            if core.is_null() {
                // SAFETY: fd is valid and not owned if connect failed.
                if fd >= 0 {
                    unsafe {
                        close(fd);
                    }
                }
                // SAFETY: context/main_loop are live and not running.
                unsafe {
                    (api.context_destroy)(context_ptr);
                    (api.main_loop_destroy)(main_loop);
                }
                return Err(CaptureError::Backend(format!(
                    "pw_context_connect_fd failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            core
        }
        PipeWireTarget::Daemon { .. } => {
            // SAFETY: context_ptr is live; NULL properties are allowed.
            let core = unsafe { (api.context_connect)(context_ptr, ptr::null_mut(), 0) };
            if core.is_null() {
                // SAFETY: context/main_loop are live and not running.
                unsafe {
                    (api.context_destroy)(context_ptr);
                    (api.main_loop_destroy)(main_loop);
                }
                return Err(CaptureError::Backend(format!(
                    "pw_context_connect failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            core
        }
    };
    let portal_keepalive = portal_ref;

    let props = build_stream_properties(&api, &target);
    if props.is_null() {
        // SAFETY: created objects are not running and exclusively owned.
        unsafe {
            (api.core_disconnect)(core_ptr);
            (api.context_destroy)(context_ptr);
            (api.main_loop_destroy)(main_loop);
        }
        return Err(CaptureError::Backend(
            "pw_properties_new returned null".into(),
        ));
    }
    let events = PwStreamEvents {
        version: PW_VERSION_STREAM_EVENTS,
        destroy: None,
        state_changed: Some(state_changed_callback),
        control_info: None,
        io_changed: None,
        param_changed: Some(param_changed_callback),
        add_buffer: None,
        remove_buffer: None,
        process: Some(process_callback),
        drained: None,
        command: None,
        trigger_done: None,
    };
    let mut context = Box::new(CaptureContext {
        stream: AtomicPtr::new(ptr::null_mut()),
        shared: Arc::clone(&shared),
        dequeue: api.stream_dequeue,
        queue: api.stream_queue,
        events,
    });
    let data = (&mut *context as *mut CaptureContext).cast::<c_void>();
    let events_ptr = &context.events as *const PwStreamEvents;
    // SAFETY: loop_ptr and name are valid; props ownership is taken by
    // PipeWire; events/context live until stream destruction.
    let stream_ptr = unsafe {
        (api.stream_new_simple)(
            loop_ptr,
            c"liucast-capture".as_ptr(),
            props,
            events_ptr,
            data,
        )
    };
    if stream_ptr.is_null() {
        // SAFETY: created objects are not running and exclusively owned.
        unsafe {
            (api.core_disconnect)(core_ptr);
            (api.context_destroy)(context_ptr);
            (api.main_loop_destroy)(main_loop);
        }
        return Err(CaptureError::Backend(
            "pw_stream_new_simple returned null".into(),
        ));
    }
    context.stream.store(stream_ptr, Ordering::Release);
    let pod = raw_video_format_pod(width, height, fps, SPA_VIDEO_FORMAT_BGRX);
    let (target_id, flags) = match &target {
        PipeWireTarget::Portal { node_id, .. } => (
            *node_id,
            PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS,
        ),
        PipeWireTarget::Daemon { target_id, .. } => (
            *target_id,
            PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS,
        ),
    };
    if std::env::var_os("LIOCAST_CAPTURE_DEBUG").is_some() {
        eprintln!("pipewire: target_id={target_id} width={width} height={height} pod={pod:02x?}");
    }
    let params = [pod.as_ptr().cast::<c_void>()];
    // SAFETY: stream_ptr is live, pod buffer lives through this call and
    // PipeWire copies the parameter array.
    let connect_result = unsafe {
        (api.stream_connect)(
            stream_ptr,
            PW_DIRECTION_INPUT,
            target_id,
            flags,
            params.as_ptr(),
            params.len() as u32,
        )
    };
    if connect_result < 0 {
        // SAFETY: stream/context/main_loop are live and not running.
        unsafe {
            (api.stream_destroy)(stream_ptr);
            (api.core_disconnect)(core_ptr);
            (api.context_destroy)(context_ptr);
            (api.main_loop_destroy)(main_loop);
        }
        return Err(CaptureError::Backend(format!(
            "pw_stream_connect failed with {connect_result}"
        )));
    }

    let run = api.main_loop_run;
    let run_loop = main_loop as usize;
    let join = thread::Builder::new()
        .name("liucast-pipewire".into())
        .spawn(move || {
            liucast_log::debug!("capture::pipewire", "main loop thread started");
            // SAFETY: main loop lives until LoopThread stop/join before destroy.
            let _ = unsafe { run(run_loop as *mut c_void) };
            liucast_log::debug!("capture::pipewire", "main loop thread exiting");
        })
        .map_err(|error| CaptureError::Backend(format!("spawn PipeWire loop thread: {error}")))?;
    let loop_thread = LoopThread {
        main_loop,
        quit: api.main_loop_quit,
        join: Some(join),
    };

    // Wait for streaming state or an explicit error before exposing the source.
    let deadline = Instant::now() + Duration::from_secs(5);
    let wait_result = {
        let mut state = shared
            .queue
            .lock()
            .map_err(|_| CaptureError::Backend("PipeWire capture mutex poisoned".into()))?;
        loop {
            if state.streaming {
                break Ok(());
            }
            if let Some(error) = &state.error {
                break Err(error.clone());
            }
            if state.closed {
                break Err("PipeWire stream closed before streaming".into());
            }
            let now = Instant::now();
            if now >= deadline {
                break Err("timed out waiting for PipeWire stream to start".into());
            }
            let wait = deadline.duration_since(now).min(Duration::from_millis(100));
            let (guard, _) = shared
                .ready
                .wait_timeout(state, wait)
                .map_err(|_| CaptureError::Backend("PipeWire capture condvar poisoned".into()))?;
            state = guard;
        }
    };

    let resources = PipeWireResources {
        api,
        main_loop,
        context: context_ptr,
        core: core_ptr,
        stream: stream_ptr,
        _portal: portal_keepalive,
    };
    let source = PipeWireVideoSource {
        shared,
        context,
        resources: Some(resources),
        loop_thread,
        last_instant: None,
    };
    if let Err(error) = wait_result {
        liucast_log::error!("capture::pipewire", "stream did not start: {error}");
        // Drop stops the loop and destroys resources.
        drop(source);
        return Err(CaptureError::Backend(error));
    }
    liucast_log::info!("capture::pipewire", "stream streaming");
    Ok(Box::new(source))
}

fn build_stream_properties(api: &PipeWireApi, target: &PipeWireTarget) -> *mut c_void {
    let key_media_type = c"media.type";
    let value_video = c"Video";
    let key_media_category = c"media.category";
    let value_capture = c"Capture";
    let key_media_role = c"media.role";
    let value_screen = c"Screen";
    let key_node_name = c"node.name";
    let value_node_name = c"liucast-capture";
    let key_target = c"target.object";
    let target_object = match target {
        PipeWireTarget::Daemon {
            target_object: Some(name),
            ..
        } => CString::new(name.as_str()).ok(),
        _ => None,
    };
    // SAFETY: all passed pointers are valid NUL-terminated strings and the
    // argument list is terminated by NULL as expected by pw_properties_new.
    unsafe {
        if let Some(target_object) = &target_object {
            (api.properties_new)(
                key_media_type.as_ptr(),
                value_video.as_ptr(),
                key_media_category.as_ptr(),
                value_capture.as_ptr(),
                key_media_role.as_ptr(),
                value_screen.as_ptr(),
                key_node_name.as_ptr(),
                value_node_name.as_ptr(),
                key_target.as_ptr(),
                target_object.as_ptr(),
                ptr::null::<c_char>(),
            )
        } else {
            (api.properties_new)(
                key_media_type.as_ptr(),
                value_video.as_ptr(),
                key_media_category.as_ptr(),
                value_capture.as_ptr(),
                key_media_role.as_ptr(),
                value_screen.as_ptr(),
                key_node_name.as_ptr(),
                value_node_name.as_ptr(),
                ptr::null::<c_char>(),
            )
        }
    }
}

/// Opens the Wayland portal ScreenCast path and wraps the returned PipeWire
/// node as a video capture source.
pub(crate) fn open_portal_video(
    settings: &VideoCaptureSettings,
) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
    let session = PortalSession::open()?;
    open_pipewire_video(settings, None, Some(session))
}
