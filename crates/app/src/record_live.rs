//! Real Linux local recording: Wayland portal/PipeWire video + ALSA audio,
//! VA-API H.264 + PCM through `liucast-stream` into a local MKV.

use std::collections::HashMap;
use std::ffi::c_int;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use liucast_capture::{
    AudioCaptureSettings, AudioMixer, CaptureBackendKind, CaptureError, CaptureRegistry,
    VideoCaptureSettings,
};
use liucast_codec::{
    AudioCodec, AudioParameters, Codec, CodecConfig, EncodedPacket, FrameRate, RawAudioBuffer,
    VideoCodec, VideoParameters,
};
use liucast_container::TrackSpec;
use liucast_encoder::{
    Availability, EncoderBackend as _, EncoderSession, EncoderSettings, RateControl,
    SoftwareBackend, VaapiBackend,
};
use liucast_media::{EncodedRecordingConfig, PacketRecorder, RecordingContainer};
use liucast_mkv::parse_mkv;
use liucast_stream::{
    Canvas, DropPolicy, MultiStream, OutputConfig, PacketSink, SinkError, TransportKind,
};

const TIMELINE_TIMEBASE_NUM: u32 = 1;
const TIMELINE_TIMEBASE_DEN: u32 = 1_000_000_000;

#[derive(Clone, Debug)]
struct RecordLiveOptions {
    output: Option<PathBuf>,
    duration: Duration,
    fps: u32,
    bitrate_kbps: u32,
    keyframe_interval: u32,
    sample_rate: u32,
    channels: u16,
    width: u32,
    height: u32,
    video_source: String,
    pipewire_target: Option<String>,
    audio_device: Option<String>,
    device: Option<PathBuf>,
    queue_capacity: usize,
}

impl Default for RecordLiveOptions {
    fn default() -> Self {
        Self {
            output: None,
            duration: Duration::from_secs(10),
            fps: 30,
            bitrate_kbps: 6_000,
            keyframe_interval: 30,
            sample_rate: 48_000,
            channels: 2,
            width: 0,
            height: 0,
            video_source: "auto".into(),
            pipewire_target: None,
            audio_device: None,
            device: None,
            queue_capacity: 2_048,
        }
    }
}

fn parse_record_live_options(arguments: &[String]) -> Result<RecordLiveOptions, String> {
    let mut options = RecordLiveOptions::default();
    let mut index = 0;
    while index < arguments.len() {
        let option = arguments[index].as_str();
        let value = arguments
            .get(index + 1)
            .ok_or_else(|| format!("missing value for {option}"))?;
        match option {
            "--output" => options.output = Some(PathBuf::from(value)),
            "--duration-ms" => {
                options.duration = Duration::from_millis(parse_number(value, option)?)
            }
            "--fps" => options.fps = parse_number(value, option)?,
            "--bitrate" => options.bitrate_kbps = parse_number(value, option)?,
            "--keyframe-interval" => options.keyframe_interval = parse_number(value, option)?,
            "--sample-rate" => options.sample_rate = parse_number(value, option)?,
            "--channels" => options.channels = parse_number(value, option)?,
            "--width" => options.width = parse_number(value, option)?,
            "--height" => options.height = parse_number(value, option)?,
            "--video-source" => {
                if !matches!(value.as_str(), "auto" | "portal" | "pipewire" | "drm") {
                    return Err("--video-source must be auto, portal, pipewire or drm".into());
                }
                options.video_source = value.clone();
            }
            "--pipewire-target" => options.pipewire_target = Some(value.clone()),
            "--audio-device" => options.audio_device = Some(value.clone()),
            "--device" => options.device = Some(PathBuf::from(value)),
            "--queue-capacity" => options.queue_capacity = parse_number(value, option)?,
            _ => return Err(format!("unknown record-live option `{option}`")),
        }
        index += 2;
    }
    if options.duration.is_zero() {
        return Err("--duration-ms must be greater than zero".into());
    }
    if options.fps == 0 {
        return Err("--fps must be greater than zero".into());
    }
    if options.bitrate_kbps == 0 {
        return Err("--bitrate must be non-zero".into());
    }
    if options.keyframe_interval == 0 {
        return Err("--keyframe-interval must be non-zero".into());
    }
    if options.sample_rate == 0 || options.channels == 0 || options.channels > 8 {
        return Err("--sample-rate must be non-zero and --channels must be 1..=8".into());
    }
    if (options.width == 0) != (options.height == 0) {
        return Err("--width and --height must be specified together".into());
    }
    if options.width % 2 != 0 || options.height % 2 != 0 {
        return Err("--width and --height must be even for 4:2:0".into());
    }
    if options.queue_capacity < 2 {
        return Err("--queue-capacity must be at least 2".into());
    }
    if let Some(output) = &options.output {
        if output.extension().and_then(|value| value.to_str()) != Some("mkv") {
            return Err("record-live --output must use the .mkv extension".into());
        }
    }
    Ok(options)
}

fn parse_number<T: std::str::FromStr>(value: &str, option: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("invalid numeric value for {option}: {value}"))
}

fn temporary_output_path() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("liucast-live-{}-{nanos}.mkv", std::process::id()))
}

fn choose_video_backend(
    registry: &CaptureRegistry,
    requested: &str,
) -> Result<CaptureBackendKind, String> {
    let infos = registry.backends();
    let find_live = |kind: CaptureBackendKind| {
        infos
            .iter()
            .find(|info| info.kind == kind)
            .filter(|info| info.availability == liucast_capture::CaptureAvailability::Live)
            .cloned()
    };
    match requested {
        "portal" => find_live(CaptureBackendKind::WaylandPortal)
            .map(|info| info.kind)
            .ok_or_else(|| "Wayland portal capture is not live".into()),
        "pipewire" => find_live(CaptureBackendKind::PipeWire)
            .map(|info| info.kind)
            .ok_or_else(|| "PipeWire capture is not live".into()),
        "drm" => find_live(CaptureBackendKind::DrmKms)
            .map(|info| info.kind)
            .ok_or_else(|| "DRM/KMS capture is not live".into()),
        _ => {
            for kind in [
                CaptureBackendKind::WaylandPortal,
                CaptureBackendKind::DrmKms,
                CaptureBackendKind::PipeWire,
            ] {
                if let Some(info) = find_live(kind) {
                    return Ok(info.kind);
                }
            }
            Err(
                "no live Linux video capture backend (Wayland portal, DRM/KMS or PipeWire target)"
                    .into(),
            )
        }
    }
}

#[derive(Default)]
struct PipelineMetrics {
    pending: HashMap<(u64, i64), Instant>,
    video_latency_us: Vec<u64>,
    audio_latency_us: Vec<u64>,
    sink_write_us: Vec<u64>,
    capture_skipped: u64,
}

impl PipelineMetrics {
    fn register(&mut self, track_id: u64, pts: i64, capture_instant: Instant) {
        self.pending.insert((track_id, pts), capture_instant);
    }
}

struct FilePacketSink {
    recorder: Arc<Mutex<PacketRecorder>>,
    metrics: Arc<Mutex<PipelineMetrics>>,
}

impl PacketSink for FilePacketSink {
    fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
        let now = Instant::now();
        if let Ok(mut metrics) = self.metrics.lock() {
            if let Some(start) = metrics.pending.remove(&(packet.track_id, packet.pts)) {
                let latency_us = now
                    .saturating_duration_since(start)
                    .as_micros()
                    .min(u64::MAX as u128) as u64;
                if packet.track_id == 1 {
                    metrics.video_latency_us.push(latency_us);
                } else {
                    metrics.audio_latency_us.push(latency_us);
                }
            }
        }
        let write_start = Instant::now();
        let result = self
            .recorder
            .lock()
            .map_err(|_| SinkError::fatal("recorder mutex poisoned"))?
            .write_packet(packet)
            .map_err(|error| SinkError::fatal(error.to_string()));
        let write_us = write_start.elapsed().as_micros().min(u64::MAX as u128) as u64;
        if let Ok(mut metrics) = self.metrics.lock() {
            metrics.sink_write_us.push(write_us);
        }
        result
    }
}

fn broadcast(stream: &Arc<Mutex<MultiStream>>, packet: &EncodedPacket) -> Result<(), String> {
    let mut stream = stream
        .lock()
        .map_err(|_| "stream mutex poisoned".to_string())?;
    let _ = stream.broadcast(packet);
    Ok(())
}

fn record_error(
    slot: &Arc<Mutex<Option<String>>>,
    stop: &Arc<AtomicBool>,
    message: impl Into<String>,
) {
    if let Ok(mut error) = slot.lock() {
        if error.is_none() {
            *error = Some(message.into());
        }
    }
    stop.store(true, Ordering::Release);
}

struct WorkerShared {
    stream: Arc<Mutex<MultiStream>>,
    metrics: Arc<Mutex<PipelineMetrics>>,
    stop: Arc<AtomicBool>,
    error_slot: Arc<Mutex<Option<String>>>,
    origin: Instant,
}

impl WorkerShared {
    fn error(&self, message: impl Into<String>) {
        record_error(&self.error_slot, &self.stop, message);
    }
}

fn video_worker(
    mut source: Box<dyn liucast_capture::VideoCaptureSource>,
    mut session: Box<dyn EncoderSession>,
    initial_due_ns: Option<i64>,
    shared: WorkerShared,
    fps: u32,
) -> Result<(), String> {
    let period_ns = 1_000_000_000_u64 / u64::from(fps.max(1));
    let mut next_due_ns: Option<i64> = initial_due_ns;
    loop {
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        let (mut frame, capture_instant) = match source.next_frame() {
            Ok(frame) => {
                let instant = source.last_frame_instant().unwrap_or_else(Instant::now);
                (frame, instant)
            }
            Err(CaptureError::Timeout) => continue,
            Err(error) => {
                let message = format!("video capture: {error}");
                shared.error(message.clone());
                return Err(message);
            }
        };
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        let pts_ns = capture_instant
            .saturating_duration_since(shared.origin)
            .as_nanos()
            .min(i64::MAX as u128) as i64;
        // The portal screencast source may deliver at monitor refresh (60/144 Hz)
        // even when the encoder is configured for 24-60 fps. Subsample to the
        // requested cadence while keeping real wall-clock PTS.
        if let Some(due) = next_due_ns {
            let early_margin = (period_ns / 8) as i64;
            if pts_ns + early_margin < due {
                if let Ok(mut metrics) = shared.metrics.lock() {
                    metrics.capture_skipped += 1;
                }
                continue;
            }
            let mut next = due + period_ns as i64;
            while next <= pts_ns + (period_ns / 2) as i64 {
                next += period_ns as i64;
            }
            next_due_ns = Some(next);
        } else {
            next_due_ns = Some(pts_ns + period_ns as i64);
        }
        frame.pts = pts_ns;
        frame.dts = pts_ns;
        frame.timebase_num = TIMELINE_TIMEBASE_NUM;
        frame.timebase_den = TIMELINE_TIMEBASE_DEN;
        if let Ok(mut metrics) = shared.metrics.lock() {
            metrics.register(1, pts_ns, capture_instant);
        }
        match session.encode_video(&frame) {
            Ok(packets) => {
                for packet in packets {
                    broadcast(&shared.stream, &packet)?;
                }
            }
            Err(error) => {
                let message = format!("VA-API encode: {error}");
                shared.error(message.clone());
                return Err(message);
            }
        }
    }
    if let Ok(packets) = session.flush() {
        for packet in packets {
            broadcast(&shared.stream, &packet)?;
        }
    }
    Ok(())
}

fn audio_worker(
    mut source: Box<dyn liucast_capture::AudioCaptureSource>,
    mut mixer: AudioMixer,
    mut session: Box<dyn EncoderSession>,
    mut pending_audio: Option<(RawAudioBuffer, Instant)>,
    shared: WorkerShared,
    sample_rate: u32,
    channels: u16,
) -> Result<(), String> {
    let mut anchor_instant: Option<Instant> = pending_audio.as_ref().map(|(_, start)| *start);
    loop {
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        let (buffer, buffer_start) = match pending_audio.take() {
            Some(pair) => pair,
            None => {
                let buffer = match source.next_buffer() {
                    Ok(buffer) => buffer,
                    Err(CaptureError::Timeout) => continue,
                    Err(error) => {
                        let message = format!("audio capture: {error}");
                        shared.error(message.clone());
                        return Err(message);
                    }
                };
                let start = source
                    .last_buffer_start_instant()
                    .unwrap_or_else(Instant::now);
                (buffer, start)
            }
        };
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        if buffer.sample_rate != sample_rate
            || buffer.channels != channels
            || buffer.format != liucast_codec::AudioSampleFormat::PcmS16Le
        {
            let message = "ALSA capture format changed from requested PCM S16_LE".to_string();
            shared.error(message.clone());
            return Err(message);
        }
        if anchor_instant.is_none() {
            anchor_instant = Some(buffer_start);
        }
        let frames = buffer.data.len() / (usize::from(channels) * 2);
        if frames == 0 {
            continue;
        }
        mixer
            .push_s16le(1, &buffer.data)
            .map_err(|error| format!("audio mixer push: {error}"))?;
        let mut mixed = mixer
            .mix(frames)
            .map_err(|error| format!("audio mixer mix: {error}"))?;
        let anchor = anchor_instant.unwrap_or(buffer_start);
        let buffer_pts_samples = mixed.pts.max(0) as u128;
        let offset_ns =
            buffer_pts_samples.saturating_mul(1_000_000_000) / u128::from(sample_rate.max(1));
        let instant = anchor + Duration::from_nanos(offset_ns as u64);
        let pts_ns = instant
            .saturating_duration_since(shared.origin)
            .as_nanos()
            .min(i64::MAX as u128) as i64;
        mixed.pts = pts_ns;
        mixed.timebase_num = TIMELINE_TIMEBASE_NUM;
        mixed.timebase_den = TIMELINE_TIMEBASE_DEN;
        if let Ok(mut metrics) = shared.metrics.lock() {
            metrics.register(2, pts_ns, instant);
        }
        match session.encode_audio(&mixed) {
            Ok(packets) => {
                for packet in packets {
                    broadcast(&shared.stream, &packet)?;
                }
            }
            Err(error) => {
                let message = format!("audio encode: {error}");
                shared.error(message.clone());
                return Err(message);
            }
        }
    }
    Ok(())
}

fn summarize_latency(samples: &[u64]) -> (f64, f64, f64) {
    if samples.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let average = sorted.iter().map(|sample| *sample as f64).sum::<f64>() / sorted.len() as f64;
    let p95_index = ((sorted.len() - 1) * 95) / 100;
    let p95 = sorted[p95_index] as f64;
    let max = *sorted.last().unwrap_or(&0) as f64;
    (average / 1_000.0, p95 / 1_000.0, max / 1_000.0)
}

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

unsafe extern "C" {
    fn clock_gettime(clock_id: c_int, tp: *mut Timespec) -> c_int;
}

const CLOCK_PROCESS_CPUTIME_ID: c_int = 2;

fn process_cpu_seconds() -> Option<f64> {
    let mut timespec = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: timespec is writable and clock id is a Linux constant.
    let result = unsafe { clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &mut timespec) };
    if result == 0 {
        Some(timespec.tv_sec as f64 + timespec.tv_nsec as f64 / 1_000_000_000.0)
    } else {
        None
    }
}

fn gpu_busy_percent_max() -> Option<(f64, usize)> {
    let entries = std::fs::read_dir("/sys/class/drm").ok()?;
    let mut samples = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("card") || name[4..].parse::<u32>().is_err() {
            continue;
        }
        let path = entry.path().join("device/gpu_busy_percent");
        if let Ok(raw) = std::fs::read_to_string(path) {
            if let Ok(value) = raw.trim().parse::<u32>() {
                samples.push(value);
            }
        }
    }
    if samples.is_empty() {
        None
    } else {
        let max = samples.iter().copied().max().unwrap_or(0) as f64;
        Some((max, samples.len()))
    }
}

struct ProcessSampler {
    last_wall: Instant,
    last_cpu: Option<f64>,
    next_sample: Instant,
    cpu_samples: Vec<f64>,
    gpu_samples: Vec<f64>,
    gpu_count: usize,
}

impl ProcessSampler {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            last_wall: now,
            last_cpu: process_cpu_seconds(),
            next_sample: now,
            cpu_samples: Vec::new(),
            gpu_samples: Vec::new(),
            gpu_count: 0,
        }
    }

    fn sample(&mut self) {
        let now = Instant::now();
        if now < self.next_sample {
            return;
        }
        let wall = now.duration_since(self.last_wall).as_secs_f64();
        if wall > 0.0 {
            if let (Some(previous), Some(current)) = (self.last_cpu, process_cpu_seconds()) {
                let cpu_percent = (current - previous) / wall * 100.0;
                if cpu_percent.is_finite() && cpu_percent >= 0.0 {
                    self.cpu_samples.push(cpu_percent);
                }
            }
        }
        if let Some((gpu_percent, cards)) = gpu_busy_percent_max() {
            self.gpu_samples.push(gpu_percent);
            self.gpu_count = cards;
        }
        self.last_wall = now;
        self.last_cpu = process_cpu_seconds();
        self.next_sample = now + Duration::from_millis(100);
    }

    fn cpu_summary(&self) -> (f64, f64) {
        if self.cpu_samples.is_empty() {
            return (0.0, 0.0);
        }
        let avg = self.cpu_samples.iter().sum::<f64>() / self.cpu_samples.len() as f64;
        let max = self.cpu_samples.iter().copied().fold(0.0, f64::max);
        (avg, max)
    }

    fn gpu_summary(&self) -> (f64, f64) {
        if self.gpu_samples.is_empty() {
            return (0.0, 0.0);
        }
        let avg = self.gpu_samples.iter().sum::<f64>() / self.gpu_samples.len() as f64;
        let max = self.gpu_samples.iter().copied().fold(0.0, f64::max);
        (avg, max)
    }
}

pub(crate) fn run(arguments: &[String]) -> Result<(), String> {
    let options = parse_record_live_options(arguments)?;
    let output = options.output.clone().unwrap_or_else(temporary_output_path);
    let cancel = Arc::new(AtomicBool::new(false));
    run_pipeline(&options, &output, &cancel).map(|_| ())
}

/// Background recording session started from the native UI. `start` validates
/// the CLI-style options and spawns the capture/encode pipeline; the UI keeps
/// polling `try_finish` until the session ends or calls `stop` to finalize the
/// MKV early.
pub(crate) struct RecordLiveHandle {
    cancel: Arc<AtomicBool>,
    output: PathBuf,
    join: Option<JoinHandle<Result<String, String>>>,
}

impl RecordLiveHandle {
    pub(crate) fn start(arguments: &[String]) -> Result<Self, String> {
        let options = parse_record_live_options(arguments)?;
        let output = options.output.clone().unwrap_or_else(temporary_output_path);
        let cancel = Arc::new(AtomicBool::new(false));
        let thread_cancel = Arc::clone(&cancel);
        let thread_output = output.clone();
        let join = thread::Builder::new()
            .name("liucast-record-live".into())
            .spawn(move || {
                let result = run_pipeline(&options, &thread_output, &thread_cancel);
                match result {
                    Err(_) if thread_cancel.load(Ordering::Acquire) => Ok(format!(
                        "grabacion cancelada antes de completar: {}",
                        thread_output.display()
                    )),
                    other => other,
                }
            })
            .map_err(|error| format!("spawn recorder thread: {error}"))?;
        Ok(Self {
            cancel,
            output,
            join: Some(join),
        })
    }

    pub(crate) fn output(&self) -> &std::path::Path {
        &self.output
    }

    /// Requests an early stop. The pipeline finalizes the MKV on its own
    /// thread; poll `try_finish` (or call `stop`) to collect the result.
    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    /// Returns `Some(result)` once the pipeline thread has finished.
    pub(crate) fn try_finish(&mut self) -> Option<Result<String, String>> {
        if !self.join.as_ref()?.is_finished() {
            return None;
        }
        let join = self.join.take()?;
        Some(
            join.join()
                .unwrap_or_else(|_| Err("recorder thread panicked".into())),
        )
    }
}

fn run_pipeline(
    options: &RecordLiveOptions,
    output: &PathBuf,
    cancel: &Arc<AtomicBool>,
) -> Result<String, String> {
    let expected_output = output.clone();

    let capture_registry = CaptureRegistry::platform();
    let video_kind = choose_video_backend(&capture_registry, &options.video_source)?;
    let mut video_settings = VideoCaptureSettings::new(options.width, options.height, options.fps);
    if let Some(target) = &options.pipewire_target {
        video_settings.source = Some(target.clone());
    }
    let mut video_source = capture_registry
        .open_video(video_kind, &video_settings)
        .map_err(|error| format!("open {video_kind:?} video capture: {error}"))?;

    let audio_kind = CaptureBackendKind::Alsa;
    let mut audio_settings = AudioCaptureSettings::new(options.sample_rate, options.channels);
    if let Some(device) = &options.audio_device {
        audio_settings.device = Some(device.clone());
    }
    let mut audio_source = capture_registry
        .open_audio(audio_kind, &audio_settings)
        .map_err(|error| format!("open ALSA audio capture: {error}"))?;

    // Fetch the first real frame to learn negotiated dimensions/format.
    let first_deadline = Instant::now() + Duration::from_secs(10);
    let first_frame = loop {
        if Instant::now() >= first_deadline {
            return Err("video capture startup timed out".into());
        }
        if cancel.load(Ordering::Acquire) {
            return Err("cancelled before first video frame".into());
        }
        match video_source.next_frame() {
            Ok(frame) => break frame,
            Err(CaptureError::Timeout) => continue,
            Err(error) => return Err(format!("first video frame failed: {error}")),
        }
    };
    let first_instant = video_source
        .last_frame_instant()
        .unwrap_or_else(Instant::now);
    let first_audio_deadline = Instant::now() + Duration::from_secs(10);
    let first_audio = loop {
        if Instant::now() >= first_audio_deadline {
            return Err("audio capture startup timed out".into());
        }
        if cancel.load(Ordering::Acquire) {
            return Err("cancelled before first audio buffer".into());
        }
        match audio_source.next_buffer() {
            Ok(buffer) => {
                let start = audio_source
                    .last_buffer_start_instant()
                    .unwrap_or_else(Instant::now);
                break (buffer, start);
            }
            Err(CaptureError::Timeout) => continue,
            Err(error) => return Err(format!("first audio buffer failed: {error}")),
        }
    };
    // Anchor the shared timeline at the earliest captured media instant so the
    // segment starts near 0 ms instead of the portal permission setup delay.
    let origin = first_instant.min(first_audio.1);
    let capture_format = first_frame.format;
    let width = first_frame.width;
    let height = first_frame.height;
    if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return Err(format!(
            "captured dimensions {width}x{height} are not even/non-zero for H.264 4:2:0"
        ));
    }

    let mut video_params =
        VideoParameters::new(VideoCodec::H264, width, height, FrameRate::fps(options.fps));
    video_params.bitrate_kbps = options.bitrate_kbps;
    video_params.max_b_frames = 0;
    let mut video_encoder_settings = EncoderSettings::new(Some(video_params.clone()), None);
    video_encoder_settings.rate_control = RateControl::Cbr {
        bitrate_kbps: options.bitrate_kbps,
    };
    video_encoder_settings.keyframe_interval = options.keyframe_interval;
    video_encoder_settings.max_b_frames = 0;
    video_encoder_settings.low_latency = true;
    let vaapi = match &options.device {
        Some(path) => VaapiBackend::with_device(path),
        None => VaapiBackend::new(),
    };
    if vaapi.info().availability != Availability::Live {
        return Err(format!(
            "VA-API encoder is not live: {}",
            vaapi.info().reason
        ));
    }
    let device_label = options
        .device
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "auto".into());
    let mut video_session = vaapi
        .open(&video_encoder_settings)
        .map_err(|error| format!("open VA-API H.264 session: {error}"))?;

    let first_video_pts_ns = first_instant
        .saturating_duration_since(origin)
        .as_nanos()
        .min(i64::MAX as u128) as i64;
    let mut first_frame = first_frame;
    first_frame.pts = first_video_pts_ns;
    first_frame.dts = first_video_pts_ns;
    first_frame.timebase_num = TIMELINE_TIMEBASE_NUM;
    first_frame.timebase_den = TIMELINE_TIMEBASE_DEN;
    let first_packets = video_session
        .encode_video(&first_frame)
        .map_err(|error| format!("VA-API encode first frame: {error}"))?;

    let audio_params =
        AudioParameters::new(AudioCodec::PcmS16Le, options.sample_rate, options.channels);
    let audio_encoder_settings = EncoderSettings::new(None, Some(audio_params.clone()));
    let audio_session = SoftwareBackend
        .open(&audio_encoder_settings)
        .map_err(|error| format!("open PCM audio session: {error}"))?;

    let mut video_config = CodecConfig::video(video_params.clone()).map_err(|e| e.to_string())?;
    if let Some(keyframe) = first_packets.iter().find(|packet| packet.keyframe) {
        video_config =
            liucast_codec::video::h264_config_from_keyframe(video_params.clone(), &keyframe.data)
                .map_err(|error| error.to_string())?;
    }
    let audio_config = CodecConfig::audio(audio_params.clone()).map_err(|e| e.to_string())?;
    let mut recorder = PacketRecorder::new(EncodedRecordingConfig {
        output_path: output.clone(),
        container: RecordingContainer::Mkv,
        tracks: vec![
            TrackSpec::new(1, video_config.clone()).named("video"),
            TrackSpec::new(2, audio_config).named("audio"),
        ],
    });
    recorder
        .start()
        .map_err(|error| format!("start MKV recorder {}: {error}", output.display()))?;
    let recorder = Arc::new(Mutex::new(recorder));
    let metrics = Arc::new(Mutex::new(PipelineMetrics::default()));

    let mut output_config =
        OutputConfig::new(1, "local-mkv", Canvas::new(width, height, options.fps));
    output_config.destination = output.display().to_string();
    output_config.transport = TransportKind::File;
    output_config.video_codec = Codec::Video(VideoCodec::H264);
    output_config.audio_codec = Codec::Audio(AudioCodec::PcmS16Le);
    output_config.video_bitrate_kbps = options.bitrate_kbps;
    output_config.audio_bitrate_bps = options.sample_rate * u32::from(options.channels) * 16;
    output_config.queue_capacity = options.queue_capacity;
    output_config.drop_policy = DropPolicy::DropNewest;
    let stream = MultiStream::start(vec![(
        output_config,
        Box::new(FilePacketSink {
            recorder: Arc::clone(&recorder),
            metrics: Arc::clone(&metrics),
        }),
    )])
    .map_err(|error| format!("start liucast-stream: {error}"))?;
    let stream = Arc::new(Mutex::new(stream));

    if let Ok(mut guard) = metrics.lock() {
        guard.register(1, first_video_pts_ns, first_instant);
    }
    for packet in &first_packets {
        broadcast(&stream, packet)?;
    }

    let stop = Arc::new(AtomicBool::new(false));
    let error_slot = Arc::new(Mutex::new(None));
    let mut mixer = AudioMixer::new(options.sample_rate, options.channels)
        .map_err(|error| format!("audio mixer: {error}"))?;
    mixer
        .add_source(1, 1.0, false)
        .map_err(|error| format!("audio mixer source: {error}"))?;

    let video_handle = {
        let stop = Arc::clone(&stop);
        let error_slot = Arc::clone(&error_slot);
        let shared = WorkerShared {
            stream: Arc::clone(&stream),
            metrics: Arc::clone(&metrics),
            stop: Arc::clone(&stop),
            error_slot: Arc::clone(&error_slot),
            origin,
        };
        let fps = options.fps;
        let period_ns = 1_000_000_000_u64 / u64::from(fps.max(1));
        let initial_due_ns = Some(first_video_pts_ns + period_ns as i64);
        thread::Builder::new()
            .name("liucast-record-video".into())
            .spawn(move || {
                let result = video_worker(video_source, video_session, initial_due_ns, shared, fps);
                if let Err(error) = &result {
                    record_error(&error_slot, &stop, error.clone());
                }
                result
            })
            .map_err(|error| format!("spawn video worker: {error}"))?
    };
    let audio_handle = {
        let stop = Arc::clone(&stop);
        let error_slot = Arc::clone(&error_slot);
        let shared = WorkerShared {
            stream: Arc::clone(&stream),
            metrics: Arc::clone(&metrics),
            stop: Arc::clone(&stop),
            error_slot: Arc::clone(&error_slot),
            origin,
        };
        let sample_rate = options.sample_rate;
        let channels = options.channels;
        let pending_audio = Some(first_audio);
        thread::Builder::new()
            .name("liucast-record-audio".into())
            .spawn(move || {
                let result = audio_worker(
                    audio_source,
                    mixer,
                    audio_session,
                    pending_audio,
                    shared,
                    sample_rate,
                    channels,
                );
                if let Err(error) = &result {
                    record_error(&error_slot, &stop, error.clone());
                }
                result
            })
            .map_err(|error| format!("spawn audio worker: {error}"))?
    };

    let mut sampler = ProcessSampler::new();
    let deadline = Instant::now() + options.duration;
    while Instant::now() < deadline
        && !stop.load(Ordering::Acquire)
        && !cancel.load(Ordering::Acquire)
    {
        thread::sleep(Duration::from_millis(10));
        sampler.sample();
    }
    stop.store(true, Ordering::Release);

    let join_result = |handle: JoinHandle<Result<(), String>>, name: &str| -> Result<(), String> {
        match handle.join() {
            Ok(result) => result.map_err(|error| format!("{name}: {error}")),
            Err(_) => Err(format!("{name} worker panicked")),
        }
    };
    let mut worker_errors = Vec::new();
    if let Err(error) = join_result(video_handle, "video") {
        worker_errors.push(error);
    }
    if let Err(error) = join_result(audio_handle, "audio") {
        worker_errors.push(error);
    }
    if let Ok(error) = error_slot.lock() {
        if let Some(message) = error.as_ref() {
            if !worker_errors.iter().any(|item| item.contains(message)) {
                worker_errors.push(message.clone());
            }
        }
    }

    let stream = Arc::try_unwrap(stream)
        .map_err(|_| "liucast-stream still has worker references".to_string())?
        .into_inner()
        .map_err(|_| "liucast-stream mutex poisoned".to_string())?;
    let stats = stream.stop();
    let summary = recorder
        .lock()
        .map_err(|_| "recorder mutex poisoned".to_string())?
        .finish()
        .map_err(|error| format!("finish MKV: {error}"))?;
    if let Some(error) = worker_errors.first() {
        return Err(format!("recording worker failed: {error}"));
    }

    let bytes = std::fs::read(output)
        .map_err(|error| format!("read output {}: {error}", output.display()))?;
    let parsed = parse_mkv(&bytes).map_err(|error| format!("parse output MKV: {error}"))?;
    if parsed.tracks.len() != 2 {
        return Err(format!(
            "record-live expected 2 MKV tracks, got {}",
            parsed.tracks.len()
        ));
    }
    let video_track = parsed
        .tracks
        .iter()
        .find(|track| track.id == 1)
        .ok_or_else(|| "record-live MKV is missing video track 1".to_string())?;
    let audio_track = parsed
        .tracks
        .iter()
        .find(|track| track.id == 2)
        .ok_or_else(|| "record-live MKV is missing audio track 2".to_string())?;
    if video_track.codec_id != "V_MPEG4/ISO/AVC"
        || video_track.codec_private != video_config.codec_private
    {
        return Err("record-live MKV video track does not match H.264 avcC".into());
    }
    if audio_track.codec_id != "A_PCM/INT/LIT" || audio_track.codec_private != Vec::<u8>::new() {
        return Err("record-live MKV audio track is not PCM S16_LE".into());
    }
    let video_blocks: Vec<_> = parsed.blocks.iter().filter(|b| b.track_id == 1).collect();
    let audio_blocks: Vec<_> = parsed.blocks.iter().filter(|b| b.track_id == 2).collect();
    if video_blocks.is_empty() || audio_blocks.is_empty() {
        return Err(format!(
            "record-live MKV has no media blocks (video={}, audio={})",
            video_blocks.len(),
            audio_blocks.len()
        ));
    }
    let keyframes = video_blocks.iter().filter(|block| block.keyframe).count();
    if keyframes == 0 {
        return Err("record-live MKV has no H.264 keyframes".into());
    }
    for blocks in [&video_blocks, &audio_blocks] {
        for pair in blocks.windows(2) {
            if pair[1].timestamp_ms < pair[0].timestamp_ms {
                return Err("record-live MKV timestamps are not monotonic".into());
            }
        }
    }
    let output_stats = stats
        .first()
        .ok_or_else(|| "liucast-stream returned no output stats".to_string())?;
    if parsed.blocks.len() as u64 != output_stats.packets_sent {
        return Err(format!(
            "liucast-stream sent {} packets but MKV contains {} blocks",
            output_stats.packets_sent,
            parsed.blocks.len()
        ));
    }
    let first_video_ms = video_blocks[0].timestamp_ms;
    let first_audio_ms = audio_blocks[0].timestamp_ms;
    let av_offset_ms = first_video_ms as i64 - first_audio_ms as i64;
    if av_offset_ms.unsigned_abs() > 2_000 {
        return Err(format!(
            "video/audio start offset {av_offset_ms} ms exceeds sync bound"
        ));
    }

    let (video_avg_ms, video_p95_ms, video_max_ms) =
        summarize_latency(&metrics.lock().unwrap().video_latency_us);
    let (audio_avg_ms, audio_p95_ms, audio_max_ms) =
        summarize_latency(&metrics.lock().unwrap().audio_latency_us);
    let (_, sink_p95_ms, sink_max_ms) = summarize_latency(&metrics.lock().unwrap().sink_write_us);
    let (cpu_avg, cpu_max) = sampler.cpu_summary();
    let (gpu_avg, gpu_max) = sampler.gpu_summary();
    let gpu_count = sampler.gpu_count;
    let capture_skipped = metrics
        .lock()
        .map(|metrics| metrics.capture_skipped)
        .unwrap_or(0);
    let drop_reasons = &output_stats.drop_reasons;
    println!(
        "record-live: ok (capture={} device={} {}x{}@{} bitrate={}kbps keyframe={} format={:?} audio=alsa {}Hz/{}ch pcm mkv_bytes={} bytes duration={:?} video_packets={} audio_packets={} keyframes={} capture_skipped={} packets_sent={} stream_bytes={} av_first_offset_ms={} latency_ms video_avg={:.2} video_p95={:.2} video_max={:.2} audio_avg={:.2} audio_p95={:.2} audio_max={:.2} sink_p95={:.2} sink_max={:.2} cpu_avg={:.1}% cpu_max={:.1}% gpu_avg={:.1}% gpu_max={:.1}% gpus={} drop_reasons={{queue_full={},awaiting_keyframe={},sink_failed={},output_closed={},total={}}} resyncs={} reconnects={})",
        video_kind.name(),
        device_label,
        width,
        height,
        options.fps,
        options.bitrate_kbps,
        options.keyframe_interval,
        capture_format,
        options.sample_rate,
        options.channels,
        summary.bytes_written,
        summary.duration,
        video_blocks.len(),
        audio_blocks.len(),
        keyframes,
        capture_skipped,
        output_stats.packets_sent,
        output_stats.bytes_sent,
        av_offset_ms,
        video_avg_ms,
        video_p95_ms,
        video_max_ms,
        audio_avg_ms,
        audio_p95_ms,
        audio_max_ms,
        sink_p95_ms,
        sink_max_ms,
        cpu_avg,
        cpu_max,
        gpu_avg,
        gpu_max,
        gpu_count,
        drop_reasons.queue_full,
        drop_reasons.awaiting_keyframe,
        drop_reasons.sink_failed,
        drop_reasons.output_closed,
        drop_reasons.total(),
        output_stats.resyncs,
        output_stats.reconnects
    );
    println!("mkv: {}", expected_output.display());
    Ok(format!(
        "grabacion guardada: {} ({:.1} MB, {:?})",
        expected_output.display(),
        summary.bytes_written as f64 / 1_048_576.0,
        summary.duration
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_defaults_and_validation() {
        let options = parse_record_live_options(&[]).unwrap();
        assert_eq!(options.duration, Duration::from_secs(10));
        assert_eq!(options.fps, 30);
        assert_eq!(options.video_source, "auto");
        let options = parse_record_live_options(&[
            "--output".into(),
            "clip.mkv".into(),
            "--duration-ms".into(),
            "10000".into(),
            "--video-source".into(),
            "portal".into(),
            "--audio-device".into(),
            "default".into(),
        ])
        .unwrap();
        assert_eq!(options.duration, Duration::from_secs(10));
        assert_eq!(options.video_source, "portal");
        assert!(parse_record_live_options(&["--duration-ms".into(), "0".into()]).is_err());
        assert!(parse_record_live_options(&["--width".into(), "640".into()]).is_err());
        assert!(parse_record_live_options(&["--output".into(), "clip.mp4".into()]).is_err());
    }

    #[test]
    fn background_handle_rejects_invalid_options_without_spawning() {
        assert!(RecordLiveHandle::start(&["--duration-ms".into(), "0".into()]).is_err());
        assert!(RecordLiveHandle::start(&["--unknown".into(), "1".into()]).is_err());
    }

    #[test]
    fn latency_summary_quantiles() {
        let samples: Vec<u64> = (1..=100).map(|value| value * 1_000).collect();
        let (avg, p95, max) = summarize_latency(&samples);
        assert!((avg - 50.5).abs() < 0.01);
        assert!((p95 - 95.0).abs() < 0.01);
        assert!((max - 100.0).abs() < 0.01);
        assert_eq!(summarize_latency(&[]), (0.0, 0.0, 0.0));
    }
}
