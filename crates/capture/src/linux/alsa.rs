//! ALSA PCM capture through the system `libasound.so.2`.
//!
//! A dedicated capture thread reads interleaved S16_LE frames and publishes
//! them through a bounded queue. Samples are later pushed into the internal
//! `AudioMixer` and stamped onto the shared monotonic A/V timeline.

use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use liucast_codec::{AudioSampleFormat, RawAudioBuffer};

use super::dl::Library;
use crate::{AudioCaptureSettings, AudioCaptureSource, CaptureError};

const SND_PCM_STREAM_CAPTURE: c_int = 1;
const SND_PCM_FORMAT_S16_LE: c_int = 2;
const SND_PCM_ACCESS_RW_INTERLEAVED: c_int = 3;
const ALSA_LATENCY_US: u32 = 100_000;
const AUDIO_QUEUE_CAPACITY: usize = 64;

type SndPcmOpen = unsafe extern "C" fn(
    pcm: *mut *mut c_void,
    name: *const c_char,
    stream: c_int,
    mode: c_int,
) -> c_int;
type SndPcmSetParams = unsafe extern "C" fn(
    pcm: *mut c_void,
    format: c_int,
    access: c_int,
    channels: u32,
    rate: u32,
    soft_resample: c_int,
    latency: u32,
) -> c_int;
type SndPcmReadi =
    unsafe extern "C" fn(pcm: *mut c_void, buffer: *mut c_void, frames: u64) -> isize;
type SndPcmRecover = unsafe extern "C" fn(pcm: *mut c_void, err: c_int, silent: c_int) -> c_int;
type SndPcmClose = unsafe extern "C" fn(pcm: *mut c_void) -> c_int;
type SndStrerror = unsafe extern "C" fn(errnum: c_int) -> *const c_char;

struct AlsaApi {
    _library: Library,
    open: SndPcmOpen,
    set_params: SndPcmSetParams,
    readi: SndPcmReadi,
    recover: SndPcmRecover,
    close: SndPcmClose,
    strerror: SndStrerror,
}

impl AlsaApi {
    fn load() -> Result<Self, String> {
        let library = Library::open("libasound.so.2")?;
        // SAFETY: symbols come from the live libasound handle and mirror
        // alsa/pcm.h and alsa/error.h.
        Ok(Self {
            open: unsafe { library.symbol("snd_pcm_open")? },
            set_params: unsafe { library.symbol("snd_pcm_set_params")? },
            readi: unsafe { library.symbol("snd_pcm_readi")? },
            recover: unsafe { library.symbol("snd_pcm_recover")? },
            close: unsafe { library.symbol("snd_pcm_close")? },
            strerror: unsafe { library.symbol("snd_strerror")? },
            _library: library,
        })
    }

    fn error_text(&self, error: c_int) -> String {
        // SAFETY: snd_strerror returns a static NUL-terminated string.
        let raw = unsafe { (self.strerror)(error) };
        if raw.is_null() {
            format!("ALSA error {error}")
        } else {
            // SAFETY: checked non-null above.
            unsafe { CStr::from_ptr(raw) }
                .to_string_lossy()
                .into_owned()
        }
    }
}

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

struct AlsaAudioSource {
    _api: AlsaApi,
    shared: Arc<AudioShared>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    last_start_instant: Option<Instant>,
}

// SAFETY: the PCM handle is owned and used exclusively by the capture thread;
// the public object only shares the mutex-protected queue/stop flag.
unsafe impl Send for AlsaAudioSource {}

impl AudioCaptureSource for AlsaAudioSource {
    fn info(&self) -> crate::CaptureBackendInfo {
        crate::CaptureBackendInfo {
            kind: crate::CaptureBackendKind::Alsa,
            name: "ALSA PCM capture".into(),
            video: false,
            audio: true,
            availability: crate::CaptureAvailability::Live,
            reason: "snd_pcm_readi S16_LE capture".into(),
        }
    }

    fn next_buffer(&mut self) -> Result<RawAudioBuffer, CaptureError> {
        let deadline = Instant::now() + Duration::from_millis(250);
        let mut state = self
            .shared
            .state
            .lock()
            .map_err(|_| CaptureError::Backend("ALSA queue mutex poisoned".into()))?;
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
                    "ALSA capture stream is closed".into(),
                ));
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(CaptureError::Timeout);
            }
            let wait = deadline.duration_since(now).min(Duration::from_millis(100));
            let (guard, _) = self
                .shared
                .ready
                .wait_timeout(state, wait)
                .map_err(|_| CaptureError::Backend("ALSA queue condvar poisoned".into()))?;
            state = guard;
        }
    }

    fn last_buffer_start_instant(&self) -> Option<Instant> {
        self.last_start_instant
    }
}

impl Drop for AlsaAudioSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(mut state) = self.shared.state.lock() {
            state.closed = true;
            self.shared.ready.notify_all();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(crate) fn open_alsa_audio(
    settings: &AudioCaptureSettings,
) -> Result<Box<dyn AudioCaptureSource>, CaptureError> {
    let api = AlsaApi::load().map_err(|error| {
        liucast_log::error!("capture::alsa", "libasound load failed: {error}");
        CaptureError::Backend(error)
    })?;
    let device = settings
        .device
        .clone()
        .or_else(|| std::env::var("LIOCAST_ALSA_DEVICE").ok())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "default".into());
    liucast_log::info!(
        "capture::alsa",
        "open device={device} rate={} channels={} format=s16le",
        settings.sample_rate,
        settings.channels
    );
    let device_c = CString::new(device.as_str())
        .map_err(|_| CaptureError::InvalidConfig("ALSA device contains NUL".into()))?;
    let mut pcm: *mut c_void = ptr::null_mut();
    // SAFETY: device is NUL-terminated, pcm is writable, blocking capture mode.
    let status = unsafe { (api.open)(&mut pcm, device_c.as_ptr(), SND_PCM_STREAM_CAPTURE, 0) };
    if status < 0 || pcm.is_null() {
        let message = api.error_text(status);
        liucast_log::error!(
            "capture::alsa",
            "snd_pcm_open({device}) failed: {message} status={status}"
        );
        return Err(CaptureError::NotLive {
            backend: crate::CaptureBackendKind::Alsa,
            reason: format!("snd_pcm_open({device}) failed: {message}"),
        });
    }
    // SAFETY: pcm handle is live; params match S16_LE interleaved capture.
    let status = unsafe {
        (api.set_params)(
            pcm,
            SND_PCM_FORMAT_S16_LE,
            SND_PCM_ACCESS_RW_INTERLEAVED,
            settings.channels as u32,
            settings.sample_rate,
            1,
            ALSA_LATENCY_US,
        )
    };
    if status < 0 {
        let message = api.error_text(status);
        liucast_log::error!(
            "capture::alsa",
            "snd_pcm_set_params({device}) failed: {message} status={status}"
        );
        // SAFETY: pcm handle is live and not shared yet.
        unsafe {
            (api.close)(pcm);
        }
        return Err(CaptureError::Backend(format!(
            "snd_pcm_set_params({device}) failed: {message}"
        )));
    }
    liucast_log::debug!(
        "capture::alsa",
        "snd_pcm_set_params ok latency_us={ALSA_LATENCY_US}"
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
    let sample_rate = settings.sample_rate;
    let channels = settings.channels;
    let readi = api.readi;
    let recover = api.recover;
    let close_pcm = api.close;
    let error_text = {
        let strerror = api.strerror;
        move |error: c_int| -> String {
            // SAFETY: snd_strerror returns static NUL-terminated or null.
            let raw = unsafe { (strerror)(error) };
            if raw.is_null() {
                format!("ALSA error {error}")
            } else {
                // SAFETY: checked non-null.
                unsafe { CStr::from_ptr(raw) }
                    .to_string_lossy()
                    .into_owned()
            }
        }
    };
    let pcm_addr = pcm as usize;
    let thread = thread::Builder::new()
        .name("liucast-alsa".into())
        .spawn(move || {
            liucast_log::debug!("capture::alsa", "capture thread started");
            let pcm = pcm_addr as *mut c_void;
            let bytes_per_frame = usize::from(channels) * 2;
            let frames_per_chunk = ((sample_rate / 100).max(128) as usize).max(1);
            let byte_len = frames_per_chunk * bytes_per_frame;
            let mut sample_index = 0_u64;
            let mut data = vec![0_u8; byte_len];
            while !thread_stop.load(Ordering::Acquire) {
                // SAFETY: pcm handle is live; data buffer has `frames_per_chunk`
                // interleaved frames of S16_LE capacity.
                let read = unsafe {
                    (readi)(
                        pcm,
                        data.as_mut_ptr().cast::<c_void>(),
                        frames_per_chunk as u64,
                    )
                };
                if read < 0 {
                    let error = read as c_int;
                    // SAFETY: pcm handle live; recover handles EPIPE/EAGAIN.
                    let recovered = unsafe { (recover)(pcm, error, 1) };
                    if recovered < 0 {
                        let message = error_text(recovered);
                        liucast_log::error!(
                            "capture::alsa",
                            "snd_pcm_readi failed: {message} status={recovered}"
                        );
                        if let Ok(mut state) = thread_shared.state.lock() {
                            state.error =
                                Some(format!("snd_pcm_readi failed: {message}"));
                            state.closed = true;
                            thread_shared.ready.notify_all();
                        }
                        break;
                    }
                    liucast_log::warn!(
                        "capture::alsa",
                        "snd_pcm_recover ok for read error {error} (xrun)"
                    );
                    continue;
                }
                let read = read as usize;
                if read == 0 {
                    continue;
                }
                if sample_index == 0 {
                    liucast_log::info!(
                        "capture::alsa",
                        "first buffer frames={read} bytes={} rate={sample_rate} channels={channels}",
                        read * bytes_per_frame
                    );
                }
                let mut chunk = data.clone();
                chunk.truncate(read * bytes_per_frame);
                // Stamp the buffer start with the real monotonic clock instead
                // of the sample counter: `readi` returned when the block filled,
                // so the first sample was captured one block-duration ago. This
                // is what lets the drift tracker observe the capture crystal
                // running fast/slow against `Instant`.
                let done = Instant::now();
                let elapsed_ns =
                    (read as u128 * 1_000_000_000 / u128::from(sample_rate.max(1))) as u64;
                let start_instant = done.checked_sub(Duration::from_nanos(elapsed_ns)).unwrap_or(done);
                let buffer = RawAudioBuffer {
                    sample_rate,
                    channels,
                    format: AudioSampleFormat::PcmS16Le,
                    pts: sample_index as i64,
                    timebase_num: 1,
                    timebase_den: sample_rate.max(1),
                    data: chunk,
                };
                sample_index += read as u64;
                if let Ok(mut state) = thread_shared.state.lock() {
                    if state.closed {
                        break;
                    }
                    if state.buffers.len() >= AUDIO_QUEUE_CAPACITY {
                        state.buffers.pop_front();
                        state.dropped += 1;
                        // First loss and every 120 afterwards so a slow
                        // consumer cannot flood the trace.
                        if state.dropped == 1 || state.dropped % 120 == 0 {
                            liucast_log::warn!(
                                "capture::alsa",
                                "audio queue full (capacity={AUDIO_QUEUE_CAPACITY}): dropped oldest buffer (dropped_total={})",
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
            }
            // SAFETY: the capture thread owns the PCM handle until here.
            unsafe {
                (close_pcm)(pcm);
            }
            liucast_log::debug!(
                "capture::alsa",
                "capture thread exiting after {sample_index} frames"
            );
        })
        .map_err(|error| CaptureError::Backend(format!("spawn ALSA thread: {error}")))?;
    Ok(Box::new(AlsaAudioSource {
        _api: api,
        shared,
        stop,
        thread: Some(thread),
        last_start_instant: None,
    }))
}

/// Opens the default capture PCM, applies 48 kHz / stereo / 100 ms latency,
/// then closes it. This records device, rate, channels, recover availability
/// and open/set_params failures without starting the capture thread.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AlsaInspect {
    pub library: bool,
    pub device: String,
    pub rate: u32,
    pub channels: u16,
    pub latency_us: u32,
    pub recover: bool,
    pub error: String,
}

pub(crate) fn inspect_default() -> AlsaInspect {
    let device = std::env::var("LIOCAST_ALSA_DEVICE")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "default".into());
    let mut report = AlsaInspect {
        library: false,
        device: device.clone(),
        rate: 0,
        channels: 0,
        latency_us: ALSA_LATENCY_US,
        recover: false,
        error: String::new(),
    };
    let api = match AlsaApi::load() {
        Ok(api) => api,
        Err(error) => {
            report.error = error;
            return report;
        }
    };
    report.library = true;
    report.recover = true;
    if !std::path::Path::new("/dev/snd").is_dir() {
        report.error = "/dev/snd not found".into();
        return report;
    }
    let device_c = match CString::new(device.as_str()) {
        Ok(name) => name,
        Err(_) => {
            report.error = "ALSA device contains NUL".into();
            return report;
        }
    };
    let mut pcm: *mut c_void = ptr::null_mut();
    let status = unsafe { (api.open)(&mut pcm, device_c.as_ptr(), SND_PCM_STREAM_CAPTURE, 0) };
    if status < 0 || pcm.is_null() {
        report.error = format!("snd_pcm_open({device}) failed: {}", api.error_text(status));
        return report;
    }
    let status = unsafe {
        (api.set_params)(
            pcm,
            SND_PCM_FORMAT_S16_LE,
            SND_PCM_ACCESS_RW_INTERLEAVED,
            2,
            48_000,
            1,
            ALSA_LATENCY_US,
        )
    };
    if status < 0 {
        report.error = format!(
            "snd_pcm_set_params({device}) failed: {}",
            api.error_text(status)
        );
        unsafe {
            (api.close)(pcm);
        }
        return report;
    }
    unsafe {
        (api.close)(pcm);
    }
    report.rate = 48_000;
    report.channels = 2;
    report
}
