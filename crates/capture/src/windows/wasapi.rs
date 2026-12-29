//! WASAPI audio capture (`mmdevapi.dll` + `ole32.dll`).
//!
//! A dedicated thread owns the COM objects (`IMMDeviceEnumerator`,
//! `IMMDevice`, `IAudioClient`, `IAudioCaptureClient`) and publishes
//! interleaved PCM S16_LE buffers through a bounded queue, mirroring the Linux
//! ALSA backend.
//!
//! Endpoint selection:
//! - `settings.device` (or `LIOCAST_WASAPI_DEVICE`) containing `loopback`
//!   selects the default *render* endpoint in loopback mode (system audio);
//! - anything else selects the default *capture* endpoint (microphone).
//!
//! Format negotiation:
//! - first tries the requested PCM S16_LE rate/channels in shared mode with
//!   `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY`
//!   (Windows 10 1809+); the engine converts to the requested format;
//! - if that is rejected, falls back to the endpoint mix format and converts
//!   IEEE float32 (or copies PCM16) into S16_LE at the device's own rate and
//!   channel count.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use liucast_codec::{AudioSampleFormat, RawAudioBuffer};

use super::com::{com_method, ComPtr, ComScope, Guid, Hresult};
use crate::wasapi_format::{convert_f32le_to_s16le, pcm16_wave_format, MixEncoding, MixFormat};
use crate::{
    AudioCaptureSettings, AudioCaptureSource, CaptureAvailability, CaptureBackendInfo,
    CaptureBackendKind, CaptureError,
};

const AUDIO_QUEUE_CAPACITY: usize = 64;
const BUFFER_DURATION_100NS: i64 = 1_000_000; // 100 ms

const CLSCTX_ALL: u32 = 0x17;

const AUDCLNT_SHAREMODE_SHARED: u32 = 0;
const AUDCLNT_STREAMFLAGS_LOOPBACK: u32 = 0x0002_0000;
const AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM: u32 = 0x8000_0000;
const AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY: u32 = 0x0800_0000;
const AUDCLNT_BUFFERFLAGS_SILENT: u32 = 0x2;

const E_RENDER: u32 = 0;
const E_CAPTURE: u32 = 1;
const E_CONSOLE: u32 = 0;

const CLSID_MM_DEVICE_ENUMERATOR: Guid = Guid::new(
    0xbcde_0395,
    0xe52f,
    0x467c,
    [0x8e, 0x3d, 0xc4, 0x57, 0x92, 0x91, 0x69, 0x2e],
);
const IID_IMM_DEVICE_ENUMERATOR: Guid = Guid::new(
    0xa956_64d2,
    0x9614,
    0x4f35,
    [0xa7, 0x46, 0xde, 0x8d, 0xb6, 0x36, 0x17, 0xe6],
);
const IID_IAUDIO_CLIENT: Guid = Guid::new(
    0x1cb9_ad4c,
    0xdbfa,
    0x4c32,
    [0xb1, 0x78, 0xc2, 0xf5, 0x68, 0xa7, 0x03, 0xb2],
);
const IID_IAUDIO_CAPTURE_CLIENT: Guid = Guid::new(
    0xc8ad_bd64,
    0xe71e,
    0x48a0,
    [0xa4, 0xde, 0x18, 0x5c, 0x39, 0x5c, 0xd3, 0x17],
);

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoCreateInstance(
        class_id: *const Guid,
        outer: *mut c_void,
        context: u32,
        interface_id: *const Guid,
        out: *mut *mut c_void,
    ) -> Hresult;
    fn CoTaskMemFree(pointer: *mut c_void);
}

// Vtable function types; slot indexes follow mmdeviceapi.h and audioclient.h.
type GetDefaultAudioEndpointFn =
    unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> Hresult;
type ActivateFn = unsafe extern "system" fn(
    *mut c_void,
    *const Guid,
    u32,
    *mut c_void,
    *mut *mut c_void,
) -> Hresult;
type InitializeFn = unsafe extern "system" fn(
    *mut c_void,
    u32,
    u32,
    i64,
    i64,
    *const c_void,
    *const Guid,
) -> Hresult;
type GetMixFormatFn = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hresult;
type StartFn = unsafe extern "system" fn(*mut c_void) -> Hresult;
type StopFn = unsafe extern "system" fn(*mut c_void) -> Hresult;
type GetServiceFn =
    unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hresult;
type GetBufferFn = unsafe extern "system" fn(
    *mut c_void,
    *mut *mut u8,
    *mut u32,
    *mut u32,
    *mut u64,
    *mut u64,
) -> Hresult;
type ReleaseBufferFn = unsafe extern "system" fn(*mut c_void, u32) -> Hresult;
type GetNextPacketSizeFn = unsafe extern "system" fn(*mut c_void, *mut u32) -> Hresult;

struct QueuedAudio {
    buffer: RawAudioBuffer,
    start_instant: Instant,
}

struct AudioQueueState {
    buffers: VecDeque<QueuedAudio>,
    error: Option<String>,
    closed: bool,
    dropped: u64,
}

struct AudioShared {
    state: Mutex<AudioQueueState>,
    ready: Condvar,
}

struct WasapiCaptureState {
    shared: Arc<AudioShared>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

pub(crate) struct WasapiAudioSource {
    backend: WasapiCaptureState,
    last_start_instant: Option<Instant>,
}

// SAFETY: the public handle only shares the mutex-protected queue and the stop
// flag; every COM object lives and dies on the capture thread.
unsafe impl Send for WasapiAudioSource {}

impl AudioCaptureSource for WasapiAudioSource {
    fn info(&self) -> CaptureBackendInfo {
        CaptureBackendInfo {
            kind: CaptureBackendKind::Wasapi,
            name: "WASAPI audio capture".into(),
            video: false,
            audio: true,
            availability: CaptureAvailability::Live,
            reason: "IAudioCaptureClient shared-mode capture (PCM S16_LE)".into(),
        }
    }

    fn next_buffer(&mut self) -> Result<RawAudioBuffer, CaptureError> {
        let deadline = Instant::now() + Duration::from_millis(250);
        let mut state = self
            .backend
            .shared
            .state
            .lock()
            .map_err(|_| CaptureError::Backend("WASAPI queue mutex poisoned".into()))?;
        loop {
            if let Some(queued) = state.buffers.pop_front() {
                self.last_start_instant = Some(queued.start_instant);
                return Ok(queued.buffer);
            }
            if let Some(error) = &state.error {
                return Err(CaptureError::Backend(error.clone()));
            }
            if state.closed {
                return Err(CaptureError::Backend(
                    "WASAPI capture stream is closed".into(),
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
                .map_err(|_| CaptureError::Backend("WASAPI queue condvar poisoned".into()))?;
            state = guard;
        }
    }

    fn last_buffer_start_instant(&self) -> Option<Instant> {
        self.last_start_instant
    }
}

impl Drop for WasapiAudioSource {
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

struct CaptureParams {
    sample_rate: u32,
    channels: u16,
    encoding: MixEncoding,
    block_align: usize,
}

fn push_error(shared: &Arc<AudioShared>, message: String) {
    liucast_log::error!("capture::wasapi", "{message}");
    if let Ok(mut state) = shared.state.lock() {
        state.error = Some(message);
        state.closed = true;
        shared.ready.notify_all();
    }
}

fn open_audio_format(
    client: &ComPtr,
    loopback: bool,
    settings: &AudioCaptureSettings,
) -> Result<(CaptureParams, [u8; 18]), String> {
    let format_blob = pcm16_wave_format(settings.sample_rate, settings.channels);
    let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    if loopback {
        flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
    }
    let initialize: InitializeFn = com_method!(client.as_ptr(), 3, InitializeFn);
    // SAFETY: live client; the format blob is an 18-byte WAVEFORMATEX with
    // alignment 1 (packed(1) in mmreg.h).
    let hr = unsafe {
        initialize(
            client.as_ptr(),
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            BUFFER_DURATION_100NS,
            0,
            format_blob.as_ptr().cast::<c_void>(),
            ptr::null(),
        )
    };
    if hr >= 0 {
        return Ok((
            CaptureParams {
                sample_rate: settings.sample_rate,
                channels: settings.channels,
                encoding: MixEncoding::S16,
                block_align: usize::from(settings.channels) * 2,
            },
            format_blob,
        ));
    }
    liucast_log::warn!(
        "capture::wasapi",
        "AUTOCONVERTPCM initialize rejected hr=0x{:08X}; trying endpoint mix format",
        hr as u32
    );
    // Fallback: ask the endpoint for its native mix format and use it directly.
    let get_mix_format: GetMixFormatFn = com_method!(client.as_ptr(), 8, GetMixFormatFn);
    let mut mix_pointer: *mut c_void = ptr::null_mut();
    // SAFETY: live client, writable out pointer.
    let hr = unsafe { get_mix_format(client.as_ptr(), &mut mix_pointer) };
    if hr < 0 || mix_pointer.is_null() {
        return Err(format!(
            "WASAPI GetMixFormat failed: hr=0x{:08X}",
            hr as u32
        ));
    }
    // SAFETY: GetMixFormat returned a live format block owned by us.
    let mix = unsafe { MixFormat::read(mix_pointer.cast::<u8>()) };
    // SAFETY: the block came from CoTaskMemAlloc inside GetMixFormat.
    unsafe {
        CoTaskMemFree(mix_pointer);
    }
    let mix = mix?;
    let mut mix_flags = 0_u32;
    if loopback {
        mix_flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
    }
    // SAFETY: `mix.blob` is the exact WAVEFORMATEX* returned by GetMixFormat.
    let hr = unsafe {
        initialize(
            client.as_ptr(),
            AUDCLNT_SHAREMODE_SHARED,
            mix_flags,
            BUFFER_DURATION_100NS,
            0,
            mix.blob.as_ptr().cast::<c_void>(),
            ptr::null(),
        )
    };
    if hr < 0 {
        return Err(format!(
            "WASAPI IAudioClient::Initialize failed with mix format: hr=0x{:08X}",
            hr as u32
        ));
    }
    let block_align = usize::from(mix.channels)
        * match mix.encoding {
            MixEncoding::S16 => 2,
            MixEncoding::F32 => 4,
        };
    let params = CaptureParams {
        sample_rate: mix.sample_rate,
        channels: mix.channels,
        encoding: mix.encoding,
        block_align,
    };
    let mut dummy = [0_u8; 18];
    dummy[0] = 1; // marker: mix format was used (blob not needed after init)
    Ok((params, dummy))
}

pub(crate) fn open_wasapi_audio(
    settings: &AudioCaptureSettings,
) -> Result<Box<dyn AudioCaptureSource>, CaptureError> {
    if settings.sample_rate == 0 || settings.channels == 0 {
        return Err(CaptureError::InvalidConfig(
            "WASAPI capture rate/channels must be non-zero".into(),
        ));
    }
    let device = settings
        .device
        .clone()
        .or_else(|| std::env::var("LIOCAST_WASAPI_DEVICE").ok())
        .unwrap_or_default();
    let loopback = device.to_ascii_lowercase().contains("loopback");
    liucast_log::info!(
        "capture::wasapi",
        "open rate={} channels={} loopback={loopback} endpoint={}",
        settings.sample_rate,
        settings.channels,
        if loopback {
            "default-render"
        } else {
            "default-capture"
        }
    );
    let shared = Arc::new(AudioShared {
        state: Mutex::new(AudioQueueState {
            buffers: VecDeque::new(),
            error: None,
            closed: false,
            dropped: 0,
        }),
        ready: Condvar::new(),
    });
    let stop = Arc::new(AtomicBool::new(false));
    let thread_shared = Arc::clone(&shared);
    let thread_stop = Arc::clone(&stop);
    let requested = settings.clone();
    let thread = thread::Builder::new()
        .name("liucast-wasapi".into())
        .spawn(move || {
            let com = match ComScope::enter() {
                Ok(com) => com,
                Err(error) => {
                    push_error(&thread_shared, format!("WASAPI COM init failed: {error}"));
                    return;
                }
            };
            let _ = CLSCTX_ALL;
            let mut enumerator_raw: *mut c_void = ptr::null_mut();
            // SAFETY: class/interface GUIDs are valid constants.
            let hr = unsafe {
                CoCreateInstance(
                    &CLSID_MM_DEVICE_ENUMERATOR,
                    ptr::null_mut(),
                    CLSCTX_ALL,
                    &IID_IMM_DEVICE_ENUMERATOR,
                    &mut enumerator_raw,
                )
            };
            if hr < 0 {
                push_error(
                    &thread_shared,
                    format!("CoCreateInstance(MMDeviceEnumerator) failed: hr=0x{:08X}", hr as u32),
                );
                return;
            }
            let Some(enumerator) = ComPtr::new(enumerator_raw) else {
                push_error(&thread_shared, "MMDeviceEnumerator is null".into());
                return;
            };
            let get_endpoint: GetDefaultAudioEndpointFn =
                com_method!(enumerator.as_ptr(), 4, GetDefaultAudioEndpointFn);
            let (data_flow, endpoint_name) = if loopback {
                (E_RENDER, "render")
            } else {
                (E_CAPTURE, "capture")
            };
            let mut device_raw: *mut c_void = ptr::null_mut();
            // SAFETY: live enumerator, writable out pointer.
            let hr = unsafe {
                get_endpoint(
                    enumerator.as_ptr(),
                    data_flow,
                    E_CONSOLE,
                    &mut device_raw,
                )
            };
            if hr < 0 {
                push_error(
                    &thread_shared,
                    format!(
                        "WASAPI GetDefaultAudioEndpoint({endpoint_name}) failed: hr=0x{:08X}",
                        hr as u32
                    ),
                );
                return;
            }
            let Some(device) = ComPtr::new(device_raw) else {
                push_error(&thread_shared, "WASAPI device is null".into());
                return;
            };
            let activate: ActivateFn = com_method!(device.as_ptr(), 3, ActivateFn);
            let mut client_raw: *mut c_void = ptr::null_mut();
            // SAFETY: live device, valid interface ID.
            let hr = unsafe {
                activate(
                    device.as_ptr(),
                    &IID_IAUDIO_CLIENT,
                    CLSCTX_ALL,
                    ptr::null_mut(),
                    &mut client_raw,
                )
            };
            if hr < 0 {
                push_error(
                    &thread_shared,
                    format!("IMMDevice::Activate(IAudioClient) failed: hr=0x{:08X}", hr as u32),
                );
                return;
            }
            let Some(client) = ComPtr::new(client_raw) else {
                push_error(&thread_shared, "IAudioClient is null".into());
                return;
            };
            let (params, _format_keepalive) =
                match open_audio_format(&client, loopback, &requested) {
                    Ok(value) => value,
                    Err(error) => {
                        push_error(&thread_shared, error);
                        return;
                    }
                };
            liucast_log::info!(
                "capture::wasapi",
                "format negotiated rate={} channels={} encoding={:?} block_align={}",
                params.sample_rate,
                params.channels,
                params.encoding,
                params.block_align
            );
            let get_service: GetServiceFn = com_method!(client.as_ptr(), 14, GetServiceFn);
            let mut capture_raw: *mut c_void = ptr::null_mut();
            // SAFETY: live client, valid interface ID.
            let hr = unsafe {
                get_service(
                    client.as_ptr(),
                    &IID_IAUDIO_CAPTURE_CLIENT,
                    &mut capture_raw,
                )
            };
            if hr < 0 {
                push_error(
                    &thread_shared,
                    format!("IAudioClient::GetService(capture) failed: hr=0x{:08X}", hr as u32),
                );
                return;
            }
            let Some(capture) = ComPtr::new(capture_raw) else {
                push_error(&thread_shared, "IAudioCaptureClient is null".into());
                return;
            };
            let start: StartFn = com_method!(client.as_ptr(), 10, StartFn);
            // SAFETY: client initialized above.
            let hr = unsafe { start(client.as_ptr()) };
            if hr < 0 {
                push_error(
                    &thread_shared,
                    format!("IAudioClient::Start failed: hr=0x{:08X}", hr as u32),
                );
                return;
            }
            let get_next_packet: GetNextPacketSizeFn =
                com_method!(capture.as_ptr(), 5, GetNextPacketSizeFn);
            let get_buffer: GetBufferFn = com_method!(capture.as_ptr(), 3, GetBufferFn);
            let release_buffer: ReleaseBufferFn = com_method!(capture.as_ptr(), 4, ReleaseBufferFn);
            let stop_client: StopFn = com_method!(client.as_ptr(), 11, StopFn);

            let mut total_frames = 0_u64;
            let mut buffer_count = 0_u64;
            let mut scratch: Vec<u8> = Vec::new();
            while !thread_stop.load(Ordering::Acquire) {
                let mut packet_frames = 0_u32;
                // SAFETY: live capture client, writable out pointer.
                let hr = unsafe { get_next_packet(capture.as_ptr(), &mut packet_frames) };
                if hr < 0 {
                    push_error(
                        &thread_shared,
                        format!("IAudioCaptureClient::GetNextPacketSize failed: hr=0x{:08X}", hr as u32),
                    );
                    break;
                }
                if packet_frames == 0 {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                let mut data_pointer: *mut u8 = ptr::null_mut();
                let mut frames = 0_u32;
                let mut flags = 0_u32;
                let mut device_position = 0_u64;
                let mut qpc_position = 0_u64;
                // SAFETY: live capture client; all out pointers are local.
                let hr = unsafe {
                    get_buffer(
                        capture.as_ptr(),
                        &mut data_pointer,
                        &mut frames,
                        &mut flags,
                        &mut device_position,
                        &mut qpc_position,
                    )
                };
                if hr < 0 {
                    push_error(
                        &thread_shared,
                        format!("IAudioCaptureClient::GetBuffer failed: hr=0x{:08X}", hr as u32),
                    );
                    break;
                }
                let _ = (device_position, qpc_position);
                let frames_usize = frames as usize;
                if frames_usize > 0 {
                    let channels = params.channels;
                    let mut chunk = Vec::with_capacity(frames_usize * usize::from(channels) * 2);
                    let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT != 0;
                    if silent || data_pointer.is_null() {
                        chunk.resize(frames_usize * usize::from(channels) * 2, 0);
                    } else {
                        let source_bytes = frames_usize * params.block_align;
                        // SAFETY: GetBuffer guarantees `frames * block_align`
                        // readable bytes until ReleaseBuffer.
                        let source =
                            unsafe { std::slice::from_raw_parts(data_pointer, source_bytes) };
                        match params.encoding {
                            MixEncoding::S16 => {
                                chunk.extend_from_slice(source);
                            }
                            MixEncoding::F32 => {
                                scratch.clear();
                                convert_f32le_to_s16le(source, frames_usize, channels, &mut scratch);
                                chunk.extend_from_slice(&scratch);
                            }
                        }
                    }
                    // SAFETY: releases the packet acquired by GetBuffer.
                    let hr = unsafe { release_buffer(capture.as_ptr(), frames) };
                    if hr < 0 {
                        push_error(
                            &thread_shared,
                            format!(
                                "IAudioCaptureClient::ReleaseBuffer failed: hr=0x{:08X}",
                                hr as u32
                            ),
                        );
                        break;
                    }
                    if buffer_count == 0 {
                        liucast_log::info!(
                            "capture::wasapi",
                            "first packet frames={frames_usize} bytes={} encoding={:?} loopback={loopback}",
                            chunk.len(),
                            params.encoding
                        );
                    }
                    let done = Instant::now();
                    let elapsed_ns = (frames_usize as u128 * 1_000_000_000
                        / u128::from(params.sample_rate.max(1))) as u64;
                    let start_instant = done
                        .checked_sub(Duration::from_nanos(elapsed_ns))
                        .unwrap_or(done);
                    let buffer = RawAudioBuffer {
                        sample_rate: params.sample_rate,
                        channels: params.channels,
                        format: AudioSampleFormat::PcmS16Le,
                        pts: total_frames as i64,
                        timebase_num: 1,
                        timebase_den: params.sample_rate.max(1),
                        data: chunk,
                    };
                    total_frames = total_frames.saturating_add(frames as u64);
                    buffer_count += 1;
                    if let Ok(mut state) = thread_shared.state.lock() {
                        if state.closed {
                            break;
                        }
                        if state.buffers.len() >= AUDIO_QUEUE_CAPACITY {
                            state.buffers.pop_front();
                            state.dropped += 1;
                            if state.dropped == 1 || state.dropped % 120 == 0 {
                                liucast_log::warn!(
                                    "capture::wasapi",
                                    "audio queue full: dropped oldest buffer (dropped_total={})",
                                    state.dropped
                                );
                            }
                        }
                        state.buffers.push_back(QueuedAudio {
                            buffer,
                            start_instant,
                        });
                        thread_shared.ready.notify_one();
                    }
                } else {
                    // SAFETY: empty packet still needs release.
                    let _ = unsafe { release_buffer(capture.as_ptr(), frames) };
                }
            }
            // SAFETY: client was started above.
            let _ = unsafe { stop_client(client.as_ptr()) };
            liucast_log::debug!(
                "capture::wasapi",
                "capture thread exiting after {total_frames} frames"
            );
            drop(capture);
            drop(client);
            drop(device);
            drop(enumerator);
            drop(com);
        })
        .map_err(|error| CaptureError::Backend(format!("spawn WASAPI thread: {error}")))?;

    // Wait for the thread to report either the first buffer or an error.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut state = shared
            .state
            .lock()
            .map_err(|_| CaptureError::Backend("WASAPI queue mutex poisoned".into()))?;
        if let Some(error) = state.error.take() {
            return Err(CaptureError::Backend(error));
        }
        if !state.buffers.is_empty() {
            drop(state);
            return Ok(Box::new(WasapiAudioSource {
                backend: WasapiCaptureState {
                    shared,
                    stop,
                    thread: Some(thread),
                },
                last_start_instant: None,
            }));
        }
        if Instant::now() >= deadline {
            return Err(CaptureError::Timeout);
        }
        let (guard, _) = shared
            .ready
            .wait_timeout(state, Duration::from_millis(100))
            .map_err(|_| CaptureError::Backend("WASAPI queue condvar poisoned".into()))?;
        drop(guard);
    }
}
