//! Real Linux local recording: Wayland portal/PipeWire video + ALSA audio,
//! VA-API H.264 + PCM through `liucast-stream` into a local MKV.

use std::collections::{BTreeMap, HashMap};
use std::ffi::c_int;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use liucast_audio::{reusable_audio_buffer, AudioPipeline, AudioPipelineConfig, DspSettings};
use liucast_capture::{
    AudioCaptureSettings, AudioCaptureSource, CaptureBackendInfo, CaptureBackendKind, CaptureError,
    CaptureRegistry, VideoCaptureSettings, VideoCaptureSource,
};
use liucast_codec::{
    AudioCodec, AudioParameters, Codec, CodecConfig, EncodedPacket, FrameRate, PixelFormat,
    RawAudioBuffer, RawVideoFrame, VideoCodec, VideoParameters,
};
use liucast_container::TrackSpec;
use liucast_encoder::{
    Availability, EncoderBackend as _, EncoderSession, EncoderSettings, RateControl,
    SoftwareBackend, VaapiBackend,
};
use liucast_graph::{
    BranchPlan, DegradeReason, Graph, NodeAvailability, NodeThumbnail, THUMBNAIL_HEIGHT,
    THUMBNAIL_WIDTH,
};
use liucast_media::{EncodedRecordingConfig, PacketRecorder, RecordingContainer};
use liucast_mkv::parse_mkv;
use liucast_stream::{
    Canvas, DropPolicy, MultiStream, OutputConfig, PacketSink, SinkError, TransportKind,
};
use liucast_ui_core::{RecordingMetrics, CANVAS_LANDSCAPE, CANVAS_PORTRAIT};
use liucast_video::{ColorSpace, CompositeConfig, Compositor};

const TIMELINE_TIMEBASE_NUM: u32 = 1;
const TIMELINE_TIMEBASE_DEN: u32 = 1_000_000_000;

/// Output nodes of the `local-mkv-1min` preset that this pipeline maps to
/// concrete lanes: node 4 is the 16:9 MKV recording and node 6 is the 9:16
/// portrait canvas (modelled as the TikTok output node, recorded locally).
const GRAPH_RECORD_NODE: u64 = 4;
const GRAPH_PORTRAIT_NODE: u64 = 6;

#[derive(Clone, Debug)]
struct RecordLiveOptions {
    output: Option<PathBuf>,
    duration: Duration,
    fps: u32,
    bitrate_kbps: u32,
    keyframe_interval: u32,
    sample_rate: u32,
    channels: u16,
    audio_codec: AudioCodec,
    audio_bitrate_bps: u32,
    width: u32,
    height: u32,
    video_source: String,
    pipewire_target: Option<String>,
    audio_device: Option<String>,
    device: Option<PathBuf>,
    queue_capacity: usize,
    dual_output: Option<PathBuf>,
    dual_width: u32,
    dual_height: u32,
    dual_bitrate_kbps: u32,
    audio_capture: String,
    bypass_nodes: Vec<u64>,
    mute_nodes: Vec<u64>,
    solo_nodes: Vec<u64>,
    graph: Option<PathBuf>,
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
            audio_codec: AudioCodec::AacLc,
            audio_bitrate_bps: 160_000,
            width: 0,
            height: 0,
            video_source: "auto".into(),
            pipewire_target: None,
            audio_device: None,
            device: None,
            queue_capacity: 2_048,
            dual_output: None,
            dual_width: 1_080,
            dual_height: 1_920,
            dual_bitrate_kbps: 6_000,
            audio_capture: "alsa".into(),
            bypass_nodes: Vec::new(),
            mute_nodes: Vec::new(),
            solo_nodes: Vec::new(),
            graph: None,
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
            "--audio-codec" => {
                options.audio_codec = match value.as_str() {
                    "aac" | "aac-lc" => AudioCodec::AacLc,
                    "pcm" | "pcm-s16le" => AudioCodec::PcmS16Le,
                    "opus" | "flac" => {
                        return Err(format!(
                            "record-live --audio-codec {value} is not live yet (contract only)"
                        ))
                    }
                    _ => return Err("--audio-codec must be aac, pcm, opus or flac".into()),
                }
            }
            "--audio-bitrate" => options.audio_bitrate_bps = parse_number(value, option)?,
            "--width" => options.width = parse_number(value, option)?,
            "--height" => options.height = parse_number(value, option)?,
            "--video-source" => {
                if !matches!(
                    value.as_str(),
                    "auto" | "portal" | "pipewire" | "drm" | "synthetic"
                ) {
                    return Err(
                        "--video-source must be auto, portal, pipewire, drm or synthetic".into(),
                    );
                }
                options.video_source = value.clone();
            }
            "--audio-capture" => {
                if !matches!(value.as_str(), "alsa" | "synthetic") {
                    return Err("--audio-capture must be alsa or synthetic".into());
                }
                options.audio_capture = value.clone();
            }
            "--dual-output" => options.dual_output = Some(PathBuf::from(value)),
            "--dual-width" => options.dual_width = parse_number(value, option)?,
            "--dual-height" => options.dual_height = parse_number(value, option)?,
            "--dual-bitrate" => options.dual_bitrate_kbps = parse_number(value, option)?,
            "--bypass-node" => options.bypass_nodes.push(parse_number(value, option)?),
            "--mute-node" => options.mute_nodes.push(parse_number(value, option)?),
            "--solo-node" => options.solo_nodes.push(parse_number(value, option)?),
            "--graph" => options.graph = Some(PathBuf::from(value)),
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
    if options.audio_codec == AudioCodec::AacLc {
        if !matches!(options.sample_rate, 44_100 | 48_000) {
            return Err("record-live AAC-LC requires --sample-rate 44100 or 48000".into());
        }
        if !(1..=2).contains(&options.channels) {
            return Err("record-live AAC-LC requires --channels 1 or 2".into());
        }
        if !(liucast_codec::aac::AAC_LC_MIN_BITRATE_BPS
            ..=liucast_codec::aac::AAC_LC_MAX_BITRATE_BPS)
            .contains(&options.audio_bitrate_bps)
        {
            return Err("record-live --audio-bitrate must be between 16000 and 320000".into());
        }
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
    if options.video_source == "synthetic" && (options.width == 0 || options.height == 0) {
        return Err("record-live --video-source synthetic requires --width and --height".into());
    }
    if options.dual_width == 0 || options.dual_height == 0 {
        return Err("--dual-width and --dual-height must be non-zero".into());
    }
    if options.dual_width % 2 != 0 || options.dual_height % 2 != 0 {
        return Err("--dual-width and --dual-height must be even for 4:2:0".into());
    }
    if options.dual_bitrate_kbps == 0 {
        return Err("--dual-bitrate must be non-zero".into());
    }
    if let Some(dual_output) = &options.dual_output {
        if dual_output.extension().and_then(|value| value.to_str()) != Some("mkv") {
            return Err("record-live --dual-output must use the .mkv extension".into());
        }
        if options.output.as_ref() == Some(dual_output) {
            return Err("record-live --dual-output must differ from --output".into());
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
    let result = match requested {
        "synthetic" => Ok(CaptureBackendKind::Synthetic),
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
                "no live Linux video capture backend (Wayland portal, DRM/KMS or PipeWire target; use --video-source synthetic for an offline test pattern)"
                    .into(),
            )
        }
    };
    match &result {
        Ok(kind) => liucast_log::debug!(
            "app::record_live",
            "capture backend selection: requested={requested} selected={:?}",
            kind
        ),
        Err(error) => liucast_log::warn!(
            "app::record_live",
            "capture backend selection failed: requested={requested}: {error}"
        ),
    }
    result
}

/// Paces the untimed synthetic video source to the requested frame cadence so
/// the recording pipeline sees realistic wall-clock instants without burning
/// CPU in a busy loop.
struct PacedVideoSource {
    inner: Box<dyn VideoCaptureSource>,
    period: Duration,
    next_due: Instant,
    last_instant: Option<Instant>,
}

impl PacedVideoSource {
    fn new(inner: Box<dyn VideoCaptureSource>, fps: u32) -> Self {
        let period_ns = (1_000_000_000_u64 / u64::from(fps.max(1))).max(1);
        Self {
            inner,
            period: Duration::from_nanos(period_ns),
            next_due: Instant::now(),
            last_instant: None,
        }
    }
}

impl VideoCaptureSource for PacedVideoSource {
    fn info(&self) -> CaptureBackendInfo {
        self.inner.info()
    }

    fn next_frame(&mut self) -> Result<RawVideoFrame, CaptureError> {
        let now = Instant::now();
        if now < self.next_due {
            thread::sleep(self.next_due - now);
        }
        let frame = self.inner.next_frame()?;
        let now = Instant::now();
        self.last_instant = Some(now);
        let next = self.next_due + self.period;
        self.next_due = if next > now { next } else { now + self.period };
        Ok(frame)
    }

    fn last_frame_instant(&self) -> Option<Instant> {
        self.last_instant
    }
}

/// Paces the synthetic audio source to 20 ms blocks with real wall-clock start
/// instants so the audio pipeline can track the monotonic clock.
struct PacedAudioSource {
    inner: Box<dyn AudioCaptureSource>,
    period: Duration,
    next_due: Instant,
    last_start: Option<Instant>,
}

impl PacedAudioSource {
    fn new(inner: Box<dyn AudioCaptureSource>, period: Duration) -> Self {
        Self {
            inner,
            period,
            next_due: Instant::now(),
            last_start: None,
        }
    }
}

impl AudioCaptureSource for PacedAudioSource {
    fn info(&self) -> CaptureBackendInfo {
        self.inner.info()
    }

    fn next_buffer(&mut self) -> Result<RawAudioBuffer, CaptureError> {
        let now = Instant::now();
        if now < self.next_due {
            thread::sleep(self.next_due - now);
        }
        let start = Instant::now();
        let buffer = self.inner.next_buffer()?;
        self.last_start = Some(start);
        let next = self.next_due + self.period;
        self.next_due = if next > start {
            next
        } else {
            start + self.period
        };
        Ok(buffer)
    }

    fn last_buffer_start_instant(&self) -> Option<Instant> {
        self.last_start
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
    let message = message.into();
    if let Ok(mut error) = slot.lock() {
        if error.is_none() {
            liucast_log::error!("app::record_live", "pipeline error: {message}");
            *error = Some(message);
        }
    }
    stop.store(true, Ordering::Release);
}

/// Resolution of the downscaled frames published to the UI monitors. Kept
/// small so the snapshot stays cheap; the renderer scales them
/// nearest-neighbour into the monitor rectangle.
const PREVIEW_LANDSCAPE_WIDTH: u32 = 160;
const PREVIEW_LANDSCAPE_HEIGHT: u32 = 90;
const PREVIEW_PORTRAIT_WIDTH: u32 = 90;
const PREVIEW_PORTRAIT_HEIGHT: u32 = 160;
/// Minimum interval between two preview frames per canvas (500 ms).
const PREVIEW_INTERVAL_NS: u64 = 500_000_000;
/// Graph nodes of the `local-mkv-1min` preset whose thumbnails follow the
/// live pipeline: the screen capture (`PANTALLA`) and the microphone
/// (`MIC ALSA`).
const PREVIEW_SCREEN_NODE: u64 = 1;
const PREVIEW_MIC_NODE: u64 = 2;

/// One monitor's downscaled frame buffer, packed `0x00RRGGBB` row-major.
struct PreviewSlot {
    width: u32,
    height: u32,
    seq: u64,
    last_publish_ns: u64,
    has_frame: bool,
    pending: bool,
    pixels: Vec<u32>,
    outgoing: Vec<u32>,
}

impl PreviewSlot {
    fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            seq: 0,
            last_publish_ns: 0,
            has_frame: false,
            pending: false,
            pixels: Vec::new(),
            outgoing: Vec::new(),
        }
    }

    /// Converts `frame` into this monitor's fixed-size RGB buffer, throttled to
    /// [`PREVIEW_INTERVAL_NS`]. Malformed or truncated frames are ignored.
    fn publish(
        &mut self,
        target_width: u32,
        target_height: u32,
        frame: &RawVideoFrame,
        now_ns: u64,
    ) -> bool {
        if self.has_frame
            && now_ns >= self.last_publish_ns
            && now_ns - self.last_publish_ns < PREVIEW_INTERVAL_NS
        {
            return false;
        }
        if !downscale_frame_to_rgb(frame, target_width, target_height, &mut self.pixels) {
            return false;
        }
        self.width = target_width;
        self.height = target_height;
        self.seq = self.seq.wrapping_add(1).max(1);
        self.last_publish_ns = now_ns;
        self.has_frame = true;
        self.pending = true;
        true
    }

    /// Hands the latest published frame to the UI, swapping buffers so the
    /// producer keeps a preallocated destination without cloning pixels.
    fn take(&mut self) -> Option<(u64, u32, u32, Vec<u32>)> {
        if !self.pending {
            return None;
        }
        self.pending = false;
        std::mem::swap(&mut self.pixels, &mut self.outgoing);
        let pixels = std::mem::take(&mut self.outgoing);
        Some((self.seq, self.width, self.height, pixels))
    }
}

/// Latest preview frames, audio peak levels and node thumbnails drained by the
/// UI thread.
pub(crate) struct PreviewUpdate {
    /// `(canvas, seq, width, height, pixels)` per changed monitor.
    pub frames: Vec<(u64, u64, u32, u32, Vec<u32>)>,
    /// `(node, thumbnail)` pairs changed since the previous drain.
    pub thumbnails: Vec<(u64, NodeThumbnail)>,
    /// Latest microphone peak level (0..=1) published by the audio worker.
    pub mic_level: f32,
    /// Latest system-audio peak level (0..=1). Stays `0.0` until a dedicated
    /// system capture source exists; never faked.
    pub system_level: f32,
    /// Live local-recording telemetry sampled by the pipeline (1 Hz).
    pub metrics: RecordingMetrics,
}

/// Live-preview bridge between the recording pipeline and the UI. The video
/// and audio workers publish throttled frames here and the UI thread drains
/// them without touching locks the recording path depends on.
// TODO(opt-hw): the downscale reads the CPU frame through a scalar
// nearest-neighbour loop and converts NV12/YUV420p per pixel; replace with a
// SIMD downscale/color kernel or a DMA-BUF/VA-API surface import so the
// capture thread never touches preview pixels.
pub(crate) struct PreviewSink {
    landscape: Mutex<PreviewSlot>,
    portrait: Mutex<PreviewSlot>,
    thumbnails: Mutex<BTreeMap<u64, NodeThumbnail>>,
    thumb_seq: AtomicU64,
    thumbs_dirty: AtomicBool,
    audio_last_ns: AtomicU64,
    /// Latest microphone peak level encoded as `f32::to_bits`, updated on
    /// every audio buffer so the UI mixer meters stay live even when the
    /// preview thumbnail is throttled.
    mic_peak_bits: AtomicU32,
    /// Latest system-audio peak level encoded as `f32::to_bits`. Stays zero
    /// until a dedicated system-audio capture source is wired.
    // TODO(opt-hw): capture the PipeWire/ALSA monitor sink (or WASAPI loopback)
    // separately and publish its peak here; until a HAL exposes it, the UI
    // reports an honest `0.0`.
    system_peak_bits: AtomicU32,
    /// Frames successfully encoded by the main (16:9) video lane.
    frames_encoded: AtomicU64,
    /// Last sampled live recording metrics (1 Hz). Zeroed until the pipeline
    /// publishes a real sample.
    live_metrics: Mutex<RecordingMetrics>,
    /// Video encoder label (for example `VAAPI`), set once at pipeline start.
    encoder: std::sync::OnceLock<&'static str>,
}

impl PreviewSink {
    pub(crate) fn new() -> Self {
        Self {
            landscape: Mutex::new(PreviewSlot::new()),
            portrait: Mutex::new(PreviewSlot::new()),
            thumbnails: Mutex::new(BTreeMap::new()),
            thumb_seq: AtomicU64::new(0),
            thumbs_dirty: AtomicBool::new(false),
            audio_last_ns: AtomicU64::new(0),
            mic_peak_bits: AtomicU32::new(0),
            system_peak_bits: AtomicU32::new(0),
            frames_encoded: AtomicU64::new(0),
            live_metrics: Mutex::new(RecordingMetrics::default()),
            encoder: std::sync::OnceLock::new(),
        }
    }

    /// Records one successfully encoded main-lane frame for the live FPS
    /// counter.
    pub(crate) fn record_encoded_frame(&self) {
        self.frames_encoded.fetch_add(1, Ordering::Relaxed);
    }

    /// Number of main-lane frames encoded since the pipeline started.
    pub(crate) fn frames_encoded(&self) -> u64 {
        self.frames_encoded.load(Ordering::Relaxed)
    }

    /// Publishes the video encoder label once (`VAAPI`, `SOFTWARE`, ...).
    pub(crate) fn set_encoder(&self, label: &'static str) {
        let _ = self.encoder.set(label);
    }

    /// Stores a freshly sampled local-recording telemetry snapshot. Called at
    /// 1 Hz by the pipeline sampler so the UI never blocks on media locks.
    pub(crate) fn publish_live_metrics(&self, mut metrics: RecordingMetrics) {
        if let Some(label) = self.encoder.get() {
            metrics.encoder = label;
        }
        if let Ok(mut guard) = self.live_metrics.lock() {
            *guard = metrics;
        }
    }

    /// Publishes the last captured/composed frame for `canvas`. Never blocks
    /// the recording workers: a poisoned mutex simply skips the preview.
    pub(crate) fn publish_frame(&self, canvas: u64, frame: &RawVideoFrame, now_ns: u64) {
        let (slot, target_width, target_height) = match canvas {
            CANVAS_LANDSCAPE => (
                &self.landscape,
                PREVIEW_LANDSCAPE_WIDTH,
                PREVIEW_LANDSCAPE_HEIGHT,
            ),
            CANVAS_PORTRAIT => (
                &self.portrait,
                PREVIEW_PORTRAIT_WIDTH,
                PREVIEW_PORTRAIT_HEIGHT,
            ),
            _ => return,
        };
        let published = match slot.lock() {
            Ok(mut guard) => guard.publish(target_width, target_height, frame, now_ns),
            Err(_) => false,
        };
        if published && canvas == CANVAS_LANDSCAPE {
            self.store_thumbnail(PREVIEW_SCREEN_NODE, frame);
        }
    }

    fn store_thumbnail(&self, node: u64, frame: &RawVideoFrame) {
        let mut pixels = Vec::new();
        if !downscale_frame_to_rgb(frame, THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT, &mut pixels) {
            return;
        }
        let seq = self
            .thumb_seq
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1)
            .max(1);
        let Some(thumbnail) = NodeThumbnail::new(seq, THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT, pixels)
        else {
            return;
        };
        if let Ok(mut guard) = self.thumbnails.lock() {
            guard.insert(node, thumbnail);
            self.thumbs_dirty.store(true, Ordering::Release);
        }
    }

    /// Publishes the microphone level as three bit bars (node `MIC ALSA`),
    /// throttled to the preview cadence. The raw peak is always stored so the
    /// UI mixer meters can read it at their own cadence.
    pub(crate) fn publish_audio(&self, peak: f32, now_ns: u64) {
        let peak = if peak.is_finite() {
            peak.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.mic_peak_bits.store(peak.to_bits(), Ordering::Relaxed);
        let previous = self.audio_last_ns.load(Ordering::Relaxed);
        if previous != 0 && now_ns >= previous && now_ns - previous < PREVIEW_INTERVAL_NS {
            return;
        }
        self.audio_last_ns.store(now_ns, Ordering::Relaxed);
        let width = THUMBNAIL_WIDTH;
        let height = THUMBNAIL_HEIGHT;
        let mut pixels = vec![0x0018_2028; (width * height) as usize];
        let scaled = (peak * 8.0).round() as u32;
        for (bar, column) in [1_u32, 5, 9].into_iter().enumerate() {
            let bar_height = scaled
                .saturating_sub(bar as u32)
                .clamp(1, height.saturating_sub(1));
            for row in 0..bar_height {
                let y = height - 1 - row;
                pixels[(y * width + column) as usize] = 0x0000_6000;
            }
        }
        let seq = self
            .thumb_seq
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1)
            .max(1);
        let Some(thumbnail) = NodeThumbnail::new(seq, width, height, pixels) else {
            return;
        };
        if let Ok(mut guard) = self.thumbnails.lock() {
            guard.insert(PREVIEW_MIC_NODE, thumbnail);
            self.thumbs_dirty.store(true, Ordering::Release);
        }
    }

    /// Drains the frames and thumbnails changed since the previous call.
    pub(crate) fn take_latest(&self) -> PreviewUpdate {
        let mut frames = Vec::new();
        for (canvas, slot) in [
            (CANVAS_LANDSCAPE, &self.landscape),
            (CANVAS_PORTRAIT, &self.portrait),
        ] {
            if let Ok(mut guard) = slot.lock() {
                if let Some((seq, width, height, pixels)) = guard.take() {
                    frames.push((canvas, seq, width, height, pixels));
                }
            }
        }
        let mut thumbnails = Vec::new();
        if self.thumbs_dirty.swap(false, Ordering::AcqRel) {
            if let Ok(guard) = self.thumbnails.lock() {
                thumbnails = guard
                    .iter()
                    .map(|(node, thumbnail)| (*node, thumbnail.clone()))
                    .collect();
            }
        }
        let mic_level = f32::from_bits(self.mic_peak_bits.load(Ordering::Relaxed));
        let system_level = f32::from_bits(self.system_peak_bits.load(Ordering::Relaxed));
        let metrics = self
            .live_metrics
            .lock()
            .map(|guard| *guard)
            .unwrap_or_default();
        PreviewUpdate {
            frames,
            thumbnails,
            mic_level,
            system_level,
            metrics,
        }
    }
}

/// Nearest-neighbour downscale into `0x00RRGGBB` pixels. Returns false and
/// leaves `out` untouched when the frame is malformed or its layout is
/// unsupported.
fn downscale_frame_to_rgb(
    frame: &RawVideoFrame,
    target_width: u32,
    target_height: u32,
    out: &mut Vec<u32>,
) -> bool {
    let src_w = frame.width as usize;
    let src_h = frame.height as usize;
    let dst_w = target_width as usize;
    let dst_h = target_height as usize;
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return false;
    }
    let stride = frame.stride;
    match frame.format {
        PixelFormat::Rgba8 | PixelFormat::Bgra8 => {
            let Some(row_bytes) = src_w.checked_mul(4) else {
                return false;
            };
            if stride < row_bytes {
                return false;
            }
            let Some(needed) = (src_h - 1)
                .checked_mul(stride)
                .and_then(|offset| offset.checked_add(row_bytes))
            else {
                return false;
            };
            if frame.data.len() < needed {
                return false;
            }
            let bgra = frame.format == PixelFormat::Bgra8;
            out.clear();
            out.resize(dst_w * dst_h, 0);
            for dy in 0..dst_h {
                let sy = dy * src_h / dst_h;
                let row = sy * stride;
                for dx in 0..dst_w {
                    let sx = dx * src_w / dst_w;
                    let offset = row + sx * 4;
                    let (red, green, blue) = if bgra {
                        (
                            frame.data[offset + 2],
                            frame.data[offset + 1],
                            frame.data[offset],
                        )
                    } else {
                        (
                            frame.data[offset],
                            frame.data[offset + 1],
                            frame.data[offset + 2],
                        )
                    };
                    out[dy * dst_w + dx] =
                        (u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue);
                }
            }
        }
        PixelFormat::Nv12 => {
            if stride < src_w
                || src_w < 2
                || src_h < 2
                || !src_w.is_multiple_of(2)
                || !src_h.is_multiple_of(2)
            {
                return false;
            }
            let Some(y_plane) = stride.checked_mul(src_h) else {
                return false;
            };
            let chroma_height = src_h / 2;
            let Some(needed) = (chroma_height - 1)
                .checked_mul(stride)
                .and_then(|offset| offset.checked_add(src_w))
                .and_then(|offset| offset.checked_add(y_plane))
            else {
                return false;
            };
            if frame.data.len() < needed {
                return false;
            }
            let coefficients = ColorSpace::BT709_LIMITED.coefficients();
            out.clear();
            out.resize(dst_w * dst_h, 0);
            for dy in 0..dst_h {
                let sy = dy * src_h / dst_h;
                let y_row = sy * stride;
                let uv_row = y_plane + (sy / 2) * stride;
                for dx in 0..dst_w {
                    let sx = dx * src_w / dst_w;
                    let luma = frame.data[y_row + sx];
                    let uv = uv_row + (sx / 2) * 2;
                    let [red, green, blue] =
                        coefficients.yuv_to_rgb(luma, frame.data[uv], frame.data[uv + 1]);
                    out[dy * dst_w + dx] =
                        (u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue);
                }
            }
        }
        PixelFormat::Yuv420p => {
            // Canonical compact layout: Y plane `stride * h` followed by U and
            // V planes of `stride / 2` rows.
            if stride < src_w
                || src_w < 2
                || src_h < 2
                || !src_w.is_multiple_of(2)
                || !src_h.is_multiple_of(2)
            {
                return false;
            }
            let chroma_stride = stride / 2;
            let chroma_width = src_w / 2;
            if chroma_stride < chroma_width {
                return false;
            }
            let chroma_height = src_h / 2;
            let Some(y_plane) = stride.checked_mul(src_h) else {
                return false;
            };
            let Some(plane_size) = chroma_stride.checked_mul(chroma_height) else {
                return false;
            };
            let Some(chroma_bytes) = plane_size.checked_mul(2) else {
                return false;
            };
            let Some(needed) = y_plane.checked_add(chroma_bytes) else {
                return false;
            };
            if frame.data.len() < needed {
                return false;
            }
            let coefficients = ColorSpace::BT709_LIMITED.coefficients();
            let u_plane = y_plane;
            let v_plane = y_plane + plane_size;
            out.clear();
            out.resize(dst_w * dst_h, 0);
            for dy in 0..dst_h {
                let sy = dy * src_h / dst_h;
                let y_row = sy * stride;
                let chroma_row = (sy / 2) * chroma_stride;
                for dx in 0..dst_w {
                    let sx = dx * src_w / dst_w;
                    let luma = frame.data[y_row + sx];
                    let chroma_x = sx / 2;
                    let [red, green, blue] = coefficients.yuv_to_rgb(
                        luma,
                        frame.data[u_plane + chroma_row + chroma_x],
                        frame.data[v_plane + chroma_row + chroma_x],
                    );
                    out[dy * dst_w + dx] =
                        (u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue);
                }
            }
        }
    }
    true
}

struct WorkerShared {
    stream: Arc<Mutex<MultiStream>>,
    portrait_stream: Option<Arc<Mutex<MultiStream>>>,
    metrics: Arc<Mutex<PipelineMetrics>>,
    stop: Arc<AtomicBool>,
    error_slot: Arc<Mutex<Option<String>>>,
    portrait_error: Arc<Mutex<Option<String>>>,
    preview: Arc<PreviewSink>,
    origin: Instant,
}

impl WorkerShared {
    fn error(&self, message: impl Into<String>) {
        record_error(&self.error_slot, &self.stop, message);
    }

    /// Records the first 9:16 failure without stopping the pipeline: the
    /// optional portrait lane degrades while the 16:9 MKV recording continues.
    fn portrait_error(&self, message: impl Into<String>) {
        let message = message.into();
        if let Ok(mut slot) = self.portrait_error.lock() {
            if slot.is_none() {
                liucast_log::error!("app::record_live", "9:16 lane degraded: {message}");
                *slot = Some(message);
            }
        }
    }
}

/// Audio packets are shared by both MKV recorders (track 2), so every audio
/// packet is broadcast to the landscape stream and, when enabled, to the
/// portrait stream.
fn broadcast_all(shared: &WorkerShared, packet: &EncodedPacket) -> Result<(), String> {
    broadcast(&shared.stream, packet)?;
    if let Some(stream) = &shared.portrait_stream {
        if let Err(error) = broadcast(stream, packet) {
            // The 9:16 lane is optional: a slow or failed portrait sink must
            // never stop the 16:9 recording.
            shared.portrait_error(format!("portrait audio broadcast: {error}"));
        }
    }
    Ok(())
}

/// Compiles the `local-mkv-1min` preset with the CLI `--bypass-node`,
/// `--mute-node` and `--solo-node` flags applied. Availability is an oracle
/// `Live` because the portrait lane writes a local MKV: the TikTok node models
/// that 9:16 lane even though live TikTok ingest is contract-only.
fn pipeline_graph(options: &RecordLiveOptions) -> Result<Graph, String> {
    let mut graph = match &options.graph {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|error| format!("--graph {}: {error}", path.display()))?;
            Graph::from_lcg(&text)
                .map_err(|error| format!("--graph {}: {error}", path.display()))?
        }
        None => Graph::preset_local_mkv_1min(),
    };
    for id in &options.bypass_nodes {
        graph
            .set_node_bypass(*id, true)
            .map_err(|error| format!("--bypass-node {id}: {error}"))?;
    }
    for id in &options.mute_nodes {
        graph
            .set_node_muted(*id, true)
            .map_err(|error| format!("--mute-node {id}: {error}"))?;
    }
    for id in &options.solo_nodes {
        graph
            .set_node_solo(*id, true)
            .map_err(|error| format!("--solo-node {id}: {error}"))?;
    }
    Ok(graph)
}

#[derive(Debug)]
struct PipelineGraphGate {
    plan: BranchPlan,
    record_active: bool,
    record_reason: Option<DegradeReason>,
    portrait_active: bool,
    portrait_reason: Option<DegradeReason>,
}

/// Compiles the graph and extracts which concrete lanes stay active. The 16:9
/// MKV branch is mandatory; the 9:16 lane is optional and degrades cleanly
/// when the graph mutes, solos or bypasses it away.
fn pipeline_graph_gate(options: &RecordLiveOptions) -> Result<PipelineGraphGate, String> {
    let graph = pipeline_graph(options)?;
    let plan = graph
        .compile_with_availability(|_| NodeAvailability::Live)
        .map_err(|error| format!("grafo: {error}"))?;
    let branch = |node: u64| {
        plan.branches
            .iter()
            .find(|branch| branch.output_node == Some(node))
    };
    let record = branch(GRAPH_RECORD_NODE);
    let portrait = branch(GRAPH_PORTRAIT_NODE);
    Ok(PipelineGraphGate {
        record_active: record.is_some_and(|branch| branch.active),
        record_reason: record.and_then(|branch| branch.reason),
        portrait_active: portrait.is_some_and(|branch| branch.active),
        portrait_reason: portrait.and_then(|branch| branch.reason),
        plan,
    })
}

/// The 9:16 encode lane: a second VA-API session encoding a portrait canvas
/// composed from the same captured frames.
struct PortraitSetup {
    path: PathBuf,
    width: u32,
    height: u32,
    params: VideoParameters,
    session: Box<dyn EncoderSession>,
    compositor: Compositor,
    nv12: Vec<u8>,
}

fn open_portrait_setup(
    options: &RecordLiveOptions,
    vaapi: &VaapiBackend,
    device_label: &str,
) -> Result<PortraitSetup, String> {
    let dual_path = options
        .dual_output
        .as_ref()
        .ok_or_else(|| "dual output not requested".to_string())?;
    let dual_w = options.dual_width;
    let dual_h = options.dual_height;
    if dual_w == 0 || dual_h == 0 || !dual_w.is_multiple_of(2) || !dual_h.is_multiple_of(2) {
        return Err(format!(
            "dual dimensions {dual_w}x{dual_h} are not even/non-zero for H.264 4:2:0"
        ));
    }
    let portrait_config = CompositeConfig {
        width: dual_w,
        height: dual_h,
        ..CompositeConfig::default()
    };
    let compositor = Compositor::new(portrait_config)
        .map_err(|error| format!("portrait compositor: {error}"))?;
    let mut portrait_params = VideoParameters::new(
        VideoCodec::H264,
        dual_w,
        dual_h,
        FrameRate::fps(options.fps),
    );
    portrait_params.bitrate_kbps = options.dual_bitrate_kbps;
    portrait_params.max_b_frames = 0;
    let mut portrait_encoder_settings = EncoderSettings::new(Some(portrait_params.clone()), None);
    portrait_encoder_settings.rate_control = RateControl::Cbr {
        bitrate_kbps: options.dual_bitrate_kbps,
    };
    portrait_encoder_settings.keyframe_interval = options.keyframe_interval;
    portrait_encoder_settings.max_b_frames = 0;
    portrait_encoder_settings.low_latency = true;
    let portrait_session = vaapi.open(&portrait_encoder_settings).map_err(|error| {
        liucast_log::error!(
            "app::record_live",
            "open VA-API portrait session failed: {error}"
        );
        format!("open VA-API portrait session: {error}")
    })?;
    liucast_log::info!(
        "app::record_live",
        "portrait encoder session opened: VA-API device={device_label} {}x{}@{} bitrate={}kbps keyframe={}",
        dual_w,
        dual_h,
        options.fps,
        options.dual_bitrate_kbps,
        options.keyframe_interval
    );
    let nv12 = vec![0_u8; (dual_w as usize) * (dual_h as usize) * 3 / 2];
    Ok(PortraitSetup {
        path: dual_path.clone(),
        width: dual_w,
        height: dual_h,
        params: portrait_params,
        session: portrait_session,
        compositor,
        nv12,
    })
}

fn encode_first_portrait_frame(
    setup: &mut PortraitSetup,
    source: &RawVideoFrame,
    pts_ns: i64,
    preview: &PreviewSink,
) -> Result<Vec<EncodedPacket>, String> {
    setup
        .compositor
        .compose_nv12(source, &[], &mut setup.nv12)
        .map_err(|error| format!("portrait compose first frame: {error}"))?;
    let mut portrait_frame = RawVideoFrame {
        width: setup.width,
        height: setup.height,
        format: PixelFormat::Nv12,
        stride: setup.width as usize,
        pts: pts_ns,
        dts: pts_ns,
        timebase_num: TIMELINE_TIMEBASE_NUM,
        timebase_den: TIMELINE_TIMEBASE_DEN,
        data: std::mem::take(&mut setup.nv12),
    };
    preview.publish_frame(CANVAS_PORTRAIT, &portrait_frame, pts_ns.max(0) as u64);
    let packets = setup
        .session
        .encode_video(&portrait_frame)
        .map_err(|error| format!("VA-API encode first portrait frame: {error}"))?;
    // Hand the composed buffer back to the setup so the worker reuses it.
    setup.nv12 = std::mem::take(&mut portrait_frame.data);
    Ok(packets)
}

/// Independent 9:16 encode lane: composes the captured frame into the portrait
/// canvas, converts it to NV12 and encodes it on its own VA-API session.
///
/// TODO(opt-hw): the portrait crop/scale/bilinear resize and NV12 conversion
/// currently run on the CPU in this thread before every encode; move it to a
/// dedicated worker with a frame pool and a GPU/DMA-BUF zero-copy path so the
/// capture thread shares one upload between both outputs.
struct PortraitVideoLane {
    session: Box<dyn EncoderSession>,
    compositor: Compositor,
    nv12: Vec<u8>,
    metrics: Arc<Mutex<PipelineMetrics>>,
    width: u32,
    height: u32,
}

impl PortraitVideoLane {
    fn encode(
        &mut self,
        source: &RawVideoFrame,
        pts_ns: i64,
        capture_instant: Instant,
        shared: &WorkerShared,
    ) -> Result<(), String> {
        let total = (self.width as usize) * (self.height as usize) * 3 / 2;
        let mut data = std::mem::take(&mut self.nv12);
        data.clear();
        data.resize(total, 0);
        if let Err(error) = self.compositor.compose_nv12(source, &[], &mut data) {
            self.nv12 = data;
            return Err(format!("portrait compose: {error}"));
        }
        let mut portrait_frame = RawVideoFrame {
            width: self.width,
            height: self.height,
            format: PixelFormat::Nv12,
            stride: self.width as usize,
            pts: pts_ns,
            dts: pts_ns,
            timebase_num: TIMELINE_TIMEBASE_NUM,
            timebase_den: TIMELINE_TIMEBASE_DEN,
            data,
        };
        if let Ok(mut metrics) = self.metrics.lock() {
            metrics.register(1, pts_ns, capture_instant);
        }
        let elapsed_ns = capture_instant
            .saturating_duration_since(shared.origin)
            .as_nanos()
            .min(u64::MAX as u128) as u64;
        shared
            .preview
            .publish_frame(CANVAS_PORTRAIT, &portrait_frame, elapsed_ns);
        let result = match self.session.encode_video(&portrait_frame) {
            Ok(packets) => {
                let mut send_error = None;
                match &shared.portrait_stream {
                    Some(stream) => {
                        for packet in &packets {
                            if let Err(error) = broadcast(stream, packet) {
                                send_error = Some(error);
                                break;
                            }
                        }
                    }
                    None => send_error = Some("portrait stream missing".into()),
                }
                match send_error {
                    Some(error) => Err(error),
                    None => Ok(()),
                }
            }
            Err(error) => Err(format!("VA-API portrait encode: {error}")),
        };
        self.nv12 = std::mem::take(&mut portrait_frame.data);
        result
    }

    fn flush(&mut self, shared: &WorkerShared) -> Result<(), String> {
        match self.session.flush() {
            Ok(packets) => {
                if let Some(stream) = &shared.portrait_stream {
                    for packet in &packets {
                        broadcast(stream, packet)?;
                    }
                }
                Ok(())
            }
            Err(error) => Err(format!("VA-API portrait flush: {error}")),
        }
    }
}

fn video_worker(
    mut source: Box<dyn liucast_capture::VideoCaptureSource>,
    mut session: Box<dyn EncoderSession>,
    mut portrait: Option<PortraitVideoLane>,
    initial_due_ns: Option<i64>,
    shared: WorkerShared,
    fps: u32,
) -> Result<(), String> {
    let period_ns = 1_000_000_000_u64 / u64::from(fps.max(1));
    let mut next_due_ns: Option<i64> = initial_due_ns;
    let mut last_pts_ns: Option<i64> = None;
    let mut encoded_frames = 0_u64;
    liucast_log::debug!(
        "app::record_live",
        "video worker started fps={fps} period_ns={period_ns}"
    );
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
        if let Some(last) = last_pts_ns {
            let delta = pts_ns - last;
            if delta <= 0 || delta > 1_000_000_000 {
                liucast_log::warn!(
                    "app::record_live",
                    "video PTS anomaly frame={encoded_frames} prev_pts_ns={last} pts_ns={pts_ns} delta_ns={delta}"
                );
            }
        }
        last_pts_ns = Some(pts_ns);
        if let Ok(mut metrics) = shared.metrics.lock() {
            metrics.register(1, pts_ns, capture_instant);
        }
        let elapsed_ns = capture_instant
            .saturating_duration_since(shared.origin)
            .as_nanos()
            .min(u64::MAX as u128) as u64;
        shared
            .preview
            .publish_frame(CANVAS_LANDSCAPE, &frame, elapsed_ns);
        match session.encode_video(&frame) {
            Ok(packets) => {
                if encoded_frames == 0 {
                    liucast_log::info!(
                        "app::record_live",
                        "first video encode: {}x{} format={:?} pts_ns={} packets={}",
                        frame.width,
                        frame.height,
                        frame.format,
                        pts_ns,
                        packets.len()
                    );
                }
                for packet in packets {
                    broadcast(&shared.stream, &packet)?;
                }
                if let Some(lane) = portrait.as_mut() {
                    if let Err(error) = lane.encode(&frame, pts_ns, capture_instant, &shared) {
                        // Optional 9:16 lane: drop it and keep recording 16:9.
                        shared.portrait_error(error);
                        portrait = None;
                    }
                }
                encoded_frames += 1;
                shared.preview.record_encoded_frame();
            }
            Err(error) => {
                let message = format!("VA-API encode: {error}");
                shared.error(message.clone());
                return Err(message);
            }
        }
    }
    liucast_log::debug!(
        "app::record_live",
        "video worker stopping after {encoded_frames} encoded frame(s)"
    );
    if let Ok(packets) = session.flush() {
        for packet in packets {
            broadcast(&shared.stream, &packet)?;
        }
    }
    if let Some(lane) = portrait.as_mut() {
        if let Err(error) = lane.flush(&shared) {
            shared.portrait_error(error);
        }
    }
    Ok(())
}

fn audio_worker(
    mut source: Box<dyn liucast_capture::AudioCaptureSource>,
    mut pipeline: AudioPipeline,
    mut session: Box<dyn EncoderSession>,
    mut pending_audio: Option<(RawAudioBuffer, Instant)>,
    shared: WorkerShared,
    sample_rate: u32,
    channels: u16,
) -> Result<(), String> {
    // Audio timeline anchor: instant of the first sample of the stream. Output
    // blocks are emitted strictly on the monotonic clock cadence counted from
    // this anchor, while the pipeline resamples the capture clock onto it.
    let mut audio_anchor: Option<Instant> = None;
    let mut cumulative_input_frames = 0_u64;
    let mut emitted_frames = 0_u64;
    let mut last_pts_ns: Option<i64> = None;
    let mut encoded_buffers = 0_u64;
    let mut mixed = reusable_audio_buffer(sample_rate, channels, 0);
    liucast_log::debug!(
        "app::record_live",
        "audio worker started sample_rate={sample_rate} channels={channels} block_frames={}",
        pipeline.block_frames()
    );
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
        let frames = buffer.data.len() / (usize::from(channels) * 2);
        if frames == 0 {
            continue;
        }
        pipeline
            .push_s16le(1, &buffer.data)
            .map_err(|error| format!("audio pipeline push: {error}"))?;
        let anchor = *audio_anchor.get_or_insert(buffer_start);
        let buffer_duration_ns =
            (frames as u128 * 1_000_000_000 / u128::from(sample_rate.max(1))) as u64;
        let buffer_end = buffer_start + Duration::from_nanos(buffer_duration_ns);
        let capture_end_ns = buffer_end
            .saturating_duration_since(anchor)
            .as_nanos()
            .min(i64::MAX as u128) as i64;
        cumulative_input_frames = cumulative_input_frames.saturating_add(frames as u64);
        pipeline.notify_capture_time(capture_end_ns, cumulative_input_frames);
        let due_total = (capture_end_ns as u128 * u128::from(sample_rate) / 1_000_000_000) as u64;
        let due = due_total.saturating_sub(emitted_frames);
        if due == 0 {
            continue;
        }
        let pts_base = anchor
            .saturating_duration_since(shared.origin)
            .as_nanos()
            .min(i64::MAX as u128) as i64;
        let pts_offset =
            (emitted_frames as u128 * 1_000_000_000 / u128::from(sample_rate.max(1))) as i64;
        let pts_ns = pts_base.saturating_add(pts_offset);
        pipeline
            .process_into(due as usize, &mut mixed, pts_ns)
            .map_err(|error| format!("audio pipeline process: {error}"))?;
        if let Some(last) = last_pts_ns {
            let delta = pts_ns - last;
            if delta <= 0 || delta > 1_000_000_000 {
                liucast_log::warn!(
                    "app::record_live",
                    "audio PTS anomaly buffer={encoded_buffers} prev_pts_ns={last} pts_ns={pts_ns} delta_ns={delta}"
                );
            }
        }
        last_pts_ns = Some(pts_ns);
        let capture_instant = anchor
            + Duration::from_nanos(
                (emitted_frames as u128 * 1_000_000_000 / u128::from(sample_rate.max(1))) as u64,
            );
        if let Ok(mut metrics) = shared.metrics.lock() {
            metrics.register(2, pts_ns, capture_instant);
        }
        let elapsed_ns = capture_instant
            .saturating_duration_since(shared.origin)
            .as_nanos()
            .min(u64::MAX as u128) as u64;
        shared
            .preview
            .publish_audio(pipeline.stats().last_peak, elapsed_ns);
        emitted_frames = emitted_frames.saturating_add(due);
        match session.encode_audio(&mixed) {
            Ok(packets) => {
                if encoded_buffers == 0 {
                    liucast_log::info!(
                        "app::record_live",
                        "first audio encode: frames={} pts_ns={} packets={}",
                        due,
                        pts_ns,
                        packets.len()
                    );
                }
                for packet in packets {
                    broadcast_all(&shared, &packet)?;
                }
                encoded_buffers += 1;
            }
            Err(error) => {
                let message = format!("audio encode: {error}");
                shared.error(message.clone());
                return Err(message);
            }
        }
    }
    let stats = pipeline.stats();
    liucast_log::info!(
        "app::record_live",
        "audio pipeline stats: blocks={} frames={} dropped_samples={} underrun={} overrun={} drift_ppm={:.1} measured_ppm={:.1} step={:.6} peak={:.3} rms={:.3}",
        stats.output_blocks,
        stats.output_frames,
        stats.mixer_dropped_samples,
        stats.resampler_underrun_frames,
        stats.resampler_overrun_frames,
        stats.drift_correction_ppm,
        stats.measured_clock_ppm,
        stats.resample_step,
        stats.last_peak,
        stats.last_rms
    );
    liucast_log::debug!(
        "app::record_live",
        "audio worker stopping after {encoded_buffers} encoded buffer(s)"
    );
    match session.flush() {
        Ok(packets) => {
            let count = packets.len();
            for packet in packets {
                broadcast_all(&shared, &packet)?;
            }
            if count > 0 {
                liucast_log::info!("app::record_live", "audio flush emitted {count} packet(s)");
            }
        }
        Err(error) => {
            let message = format!("audio flush: {error}");
            shared.error(message.clone());
            return Err(message);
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

#[cfg(target_os = "linux")]
fn read_rss_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            return rest
                .split_whitespace()
                .next()
                .and_then(|value| value.parse::<u64>().ok());
        }
    }
    None
}

#[cfg(not(target_os = "linux"))]
fn read_rss_kb() -> Option<u64> {
    None
}

#[cfg(target_os = "linux")]
fn read_vram_used_bytes() -> Option<u64> {
    let entries = std::fs::read_dir("/sys/class/drm").ok()?;
    let mut total = 0_u64;
    let mut found = false;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("card") || name[4..].parse::<u32>().is_err() {
            continue;
        }
        let path = entry.path().join("device/mem_info_vram_used");
        if let Ok(raw) = std::fs::read_to_string(path) {
            if let Ok(value) = raw.trim().parse::<u64>() {
                total = total.saturating_add(value);
                found = true;
            }
        }
    }
    found.then_some(total)
}

#[cfg(not(target_os = "linux"))]
fn read_vram_used_bytes() -> Option<u64> {
    None
}

struct ProcessSampler {
    last_wall: Instant,
    last_memory: Instant,
    last_cpu: Option<f64>,
    next_sample: Instant,
    cpu_samples: Vec<f64>,
    gpu_samples: Vec<f64>,
    rss_samples_kb: Vec<u64>,
    vram_samples_bytes: Vec<u64>,
    gpu_count: usize,
}

impl ProcessSampler {
    fn new() -> Self {
        let now = Instant::now();
        let mut sampler = Self {
            last_wall: now,
            last_memory: now,
            last_cpu: process_cpu_seconds(),
            next_sample: now,
            cpu_samples: Vec::new(),
            gpu_samples: Vec::new(),
            rss_samples_kb: Vec::new(),
            vram_samples_bytes: Vec::new(),
            gpu_count: 0,
        };
        sampler.record_memory();
        sampler
    }

    fn record_memory(&mut self) {
        if let Some(rss) = read_rss_kb() {
            if self.rss_samples_kb.last().copied() != Some(rss) || self.rss_samples_kb.is_empty() {
                self.rss_samples_kb.push(rss);
            }
        }
        if let Some(vram) = read_vram_used_bytes() {
            if self.vram_samples_bytes.last().copied() != Some(vram)
                || self.vram_samples_bytes.is_empty()
            {
                self.vram_samples_bytes.push(vram);
            }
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
        // Memory is sampled at 1 Hz rather than on every 100 ms tick to keep
        // the /proc and /sys reads off the steady-state sampling path.
        if now.duration_since(self.last_memory) >= Duration::from_secs(1) {
            self.record_memory();
            self.last_memory = now;
        }
        self.last_wall = now;
        self.last_cpu = process_cpu_seconds();
        self.next_sample = now + Duration::from_millis(100);
    }

    fn memory_summary(&mut self) -> (u64, u64, u64, u64, u64, u64) {
        self.record_memory();
        let rss_summary = |samples: &[u64]| -> (u64, u64, u64) {
            match (samples.first(), samples.last()) {
                (Some(first), Some(last)) => {
                    let peak = samples.iter().copied().max().unwrap_or(*first);
                    (*first, peak, *last)
                }
                _ => (0, 0, 0),
            }
        };
        let (rss_start, rss_peak, rss_end) = rss_summary(&self.rss_samples_kb);
        let (vram_start, vram_peak, vram_end) = rss_summary(&self.vram_samples_bytes);
        (
            rss_start, rss_peak, rss_end, vram_start, vram_peak, vram_end,
        )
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
    preview: Arc<PreviewSink>,
    join: Option<JoinHandle<Result<String, String>>>,
}

impl RecordLiveHandle {
    pub(crate) fn start(arguments: &[String]) -> Result<Self, String> {
        let options = parse_record_live_options(arguments)?;
        let output = options.output.clone().unwrap_or_else(temporary_output_path);
        let cancel = Arc::new(AtomicBool::new(false));
        let preview = Arc::new(PreviewSink::new());
        let thread_cancel = Arc::clone(&cancel);
        let thread_output = output.clone();
        let thread_preview = Arc::clone(&preview);
        let join = thread::Builder::new()
            .name("liucast-record-live".into())
            .spawn(move || {
                liucast_log::info!(
                    "app::record_live",
                    "background pipeline starting output={}",
                    thread_output.display()
                );
                let result = run_pipeline_with_preview(
                    &options,
                    &thread_output,
                    &thread_cancel,
                    thread_preview,
                );
                match result {
                    Err(error) if thread_cancel.load(Ordering::Acquire) => {
                        // A stopped recording can still fail the post-run
                        // validation (for example the A/V drift bound under a
                        // slow debug build). Never hide the reason: log it, and
                        // only blame the cancellation when no usable MKV was
                        // written.
                        let bytes = std::fs::read(&thread_output).unwrap_or_default();
                        let usable = parse_mkv(&bytes)
                            .map(|parsed| parsed.blocks.len() >= 2)
                            .unwrap_or(false);
                        if usable {
                            let size_mb = bytes.len() as f64 / 1_048_576.0;
                            liucast_log::warn!(
                                "app::record_live",
                                "background pipeline stopped with a usable MKV ({} bytes); validation note: {error}",
                                bytes.len()
                            );
                            Ok(format!(
                                "grabacion guardada: {} ({size_mb:.1} MB) | aviso: {error}",
                                thread_output.display()
                            ))
                        } else {
                            liucast_log::error!(
                                "app::record_live",
                                "background pipeline cancelled without a usable output: {error}"
                            );
                            Err(error)
                        }
                    }
                    other => {
                        match &other {
                            Ok(message) => liucast_log::info!(
                                "app::record_live",
                                "background pipeline finished ok: {message}"
                            ),
                            Err(error) => liucast_log::error!(
                                "app::record_live",
                                "background pipeline failed: {error}"
                            ),
                        }
                        other
                    }
                }
            })
            .map_err(|error| format!("spawn recorder thread: {error}"))?;
        Ok(Self {
            cancel,
            output,
            preview,
            join: Some(join),
        })
    }

    pub(crate) fn output(&self) -> &std::path::Path {
        &self.output
    }

    /// Shared live-preview bridge drained by the UI while recording.
    pub(crate) fn preview(&self) -> Arc<PreviewSink> {
        Arc::clone(&self.preview)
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

struct MkvValidation {
    bytes_len: usize,
    blocks: usize,
    video_blocks: usize,
    audio_blocks: usize,
    keyframes: usize,
    first_video_ms: u64,
    first_audio_ms: u64,
    last_video_ms: u64,
    last_audio_ms: u64,
}

impl MkvValidation {
    fn av_first_offset_ms(&self) -> i64 {
        self.first_video_ms as i64 - self.first_audio_ms as i64
    }

    fn av_last_offset_ms(&self) -> i64 {
        self.last_video_ms as i64 - self.last_audio_ms as i64
    }

    /// Drift between the first and last video/audio offsets. A value above
    /// 100 ms (~3 frames at 30 fps) means the two clocks are walking apart.
    fn av_drift_ms(&self) -> i64 {
        self.av_last_offset_ms() - self.av_first_offset_ms()
    }
}

/// Validates one recorded MKV: track layout, codec private data, monotonic
/// timestamps, packet accounting and accumulated A/V drift.
fn validate_recorded_mkv(
    path: &Path,
    expected_video_private: &[u8],
    audio_codec: AudioCodec,
    expected_audio_private: &[u8],
    expected_packets_sent: u64,
) -> Result<MkvValidation, String> {
    let bytes =
        std::fs::read(path).map_err(|error| format!("read output {}: {error}", path.display()))?;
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
        || video_track.codec_private != expected_video_private
    {
        return Err("record-live MKV video track does not match H.264 avcC".into());
    }
    if audio_codec == AudioCodec::PcmS16Le {
        if audio_track.codec_id != "A_PCM/INT/LIT" || audio_track.codec_private != Vec::<u8>::new()
        {
            return Err("record-live MKV audio track is not PCM S16_LE".into());
        }
    } else if audio_track.codec_id != "A_AAC" || audio_track.codec_private != expected_audio_private
    {
        return Err(format!(
            "record-live MKV audio track does not match {} codec private data",
            Codec::Audio(audio_codec).name()
        ));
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
    if parsed.blocks.len() as u64 != expected_packets_sent {
        return Err(format!(
            "liucast-stream sent {expected_packets_sent} packets but MKV contains {} blocks",
            parsed.blocks.len()
        ));
    }
    let validation = MkvValidation {
        bytes_len: bytes.len(),
        blocks: parsed.blocks.len(),
        video_blocks: video_blocks.len(),
        audio_blocks: audio_blocks.len(),
        keyframes,
        first_video_ms: video_blocks[0].timestamp_ms,
        first_audio_ms: audio_blocks[0].timestamp_ms,
        last_video_ms: video_blocks[video_blocks.len() - 1].timestamp_ms,
        last_audio_ms: audio_blocks[audio_blocks.len() - 1].timestamp_ms,
    };
    if validation.av_first_offset_ms().unsigned_abs() > 2_000 {
        return Err(format!(
            "video/audio start offset {} ms exceeds sync bound",
            validation.av_first_offset_ms()
        ));
    }
    if validation.av_drift_ms().unsigned_abs() > 100 {
        return Err(format!(
            "video/audio drift {} ms exceeds 100 ms bound (first_offset={} ms last_offset={} ms)",
            validation.av_drift_ms(),
            validation.av_first_offset_ms(),
            validation.av_last_offset_ms()
        ));
    }
    Ok(validation)
}

fn run_pipeline(
    options: &RecordLiveOptions,
    output: &Path,
    cancel: &Arc<AtomicBool>,
) -> Result<String, String> {
    run_pipeline_with_preview(options, output, cancel, Arc::new(PreviewSink::new()))
}

fn run_pipeline_with_preview(
    options: &RecordLiveOptions,
    output: &Path,
    cancel: &Arc<AtomicBool>,
    preview: Arc<PreviewSink>,
) -> Result<String, String> {
    let started = Instant::now();
    let expected_output = output.to_path_buf();
    let graph_gate = pipeline_graph_gate(options)?;
    if !graph_gate.record_active {
        let reason = graph_gate
            .record_reason
            .map(DegradeReason::label_es)
            .unwrap_or("SIN RAMA");
        return Err(format!(
            "grafo: la rama de grabacion 16:9 (nodo {GRAPH_RECORD_NODE}) no esta activa: {reason}"
        ));
    }
    let mut portrait_enabled = options.dual_output.is_some();
    if portrait_enabled && !graph_gate.portrait_active {
        let reason = graph_gate
            .portrait_reason
            .map(DegradeReason::label_es)
            .unwrap_or("SIN RAMA");
        liucast_log::warn!(
            "app::record_live",
            "grafo: rama 9:16 (nodo {GRAPH_PORTRAIT_NODE}) inactiva: {reason}; se graba solo 16:9"
        );
        portrait_enabled = false;
    }
    liucast_log::info!(
        "app::record_live",
        "grafo compilado: ramas_activas={} ramas={} nodos_inactivos={}",
        graph_gate.plan.active_order.len(),
        graph_gate.plan.branches.len(),
        graph_gate.plan.inactive.len()
    );

    let capture_registry = CaptureRegistry::platform();
    let video_kind = choose_video_backend(&capture_registry, &options.video_source)?;
    let audio_kind = if options.audio_capture == "synthetic" {
        CaptureBackendKind::Synthetic
    } else {
        CaptureBackendKind::Alsa
    };
    liucast_log::info!(
        "app::record_live",
        "pipeline start output={} capture={:?} audio_capture={:?} dual_output={:?} requested_size={}x{}@{} bitrate={}kbps keyframe={} audio={}Hz/{}ch duration_ms={}",
        output.display(),
        video_kind,
        audio_kind,
        options.dual_output.as_ref().map(|path| path.display().to_string()),
        options.width,
        options.height,
        options.fps,
        options.bitrate_kbps,
        options.keyframe_interval,
        options.sample_rate,
        options.channels,
        options.duration.as_millis()
    );
    let mut video_settings = VideoCaptureSettings::new(options.width, options.height, options.fps);
    if let Some(target) = &options.pipewire_target {
        video_settings.source = Some(target.clone());
    }
    let opened_video = capture_registry
        .open_video(video_kind, &video_settings)
        .map_err(|error| {
            liucast_log::error!(
                "app::record_live",
                "open {video_kind:?} video capture failed: {error}"
            );
            format!("open {video_kind:?} video capture: {error}")
        })?;
    let mut video_source: Box<dyn VideoCaptureSource> =
        if video_kind == CaptureBackendKind::Synthetic {
            Box::new(PacedVideoSource::new(opened_video, options.fps))
        } else {
            opened_video
        };
    liucast_log::info!(
        "app::record_live",
        "video capture opened: backend={} kind={:?}",
        video_source.info().name,
        video_kind
    );

    let mut audio_settings = AudioCaptureSettings::new(options.sample_rate, options.channels);
    if let Some(device) = &options.audio_device {
        audio_settings.device = Some(device.clone());
    }
    let opened_audio = capture_registry
        .open_audio(audio_kind, &audio_settings)
        .map_err(|error| {
            liucast_log::error!(
                "app::record_live",
                "open {audio_kind:?} audio capture failed: {error}"
            );
            format!("open {audio_kind:?} audio capture: {error}")
        })?;
    let mut audio_source: Box<dyn AudioCaptureSource> =
        if audio_kind == CaptureBackendKind::Synthetic {
            Box::new(PacedAudioSource::new(
                opened_audio,
                Duration::from_millis(20),
            ))
        } else {
            opened_audio
        };
    liucast_log::debug!(
        "app::record_live",
        "audio capture opened: backend={} kind={:?}",
        audio_source.info().name,
        audio_kind
    );

    // Fetch the first real frame to learn negotiated dimensions/format.
    let first_deadline = Instant::now() + Duration::from_secs(10);
    let first_frame = loop {
        if Instant::now() >= first_deadline {
            liucast_log::error!(
                "app::record_live",
                "video capture startup timed out after 10 s"
            );
            return Err("video capture startup timed out".into());
        }
        if cancel.load(Ordering::Acquire) {
            liucast_log::info!(
                "app::record_live",
                "cancelled while waiting for first video frame"
            );
            return Err("cancelled before first video frame".into());
        }
        match video_source.next_frame() {
            Ok(frame) => break frame,
            Err(CaptureError::Timeout) => continue,
            Err(error) => {
                liucast_log::error!("app::record_live", "first video frame failed: {error}");
                return Err(format!("first video frame failed: {error}"));
            }
        }
    };
    let first_instant = video_source
        .last_frame_instant()
        .unwrap_or_else(Instant::now);
    liucast_log::info!(
        "app::record_live",
        "first video frame {}x{} format={:?} stride={} bytes={}",
        first_frame.width,
        first_frame.height,
        first_frame.format,
        first_frame.stride,
        first_frame.data.len()
    );
    let first_audio_deadline = Instant::now() + Duration::from_secs(10);
    let first_audio = loop {
        if Instant::now() >= first_audio_deadline {
            liucast_log::error!(
                "app::record_live",
                "audio capture startup timed out after 10 s"
            );
            return Err("audio capture startup timed out".into());
        }
        if cancel.load(Ordering::Acquire) {
            liucast_log::info!(
                "app::record_live",
                "cancelled while waiting for first audio buffer"
            );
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
            Err(error) => {
                liucast_log::error!("app::record_live", "first audio buffer failed: {error}");
                return Err(format!("first audio buffer failed: {error}"));
            }
        }
    };
    liucast_log::info!(
        "app::record_live",
        "first audio buffer bytes={} rate={} channels={} format={:?}",
        first_audio.0.data.len(),
        first_audio.0.sample_rate,
        first_audio.0.channels,
        first_audio.0.format
    );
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
        liucast_log::error!(
            "app::record_live",
            "VA-API encoder is not live: {}",
            vaapi.info().reason
        );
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
    let mut video_session = vaapi.open(&video_encoder_settings).map_err(|error| {
        liucast_log::error!(
            "app::record_live",
            "open VA-API H.264 session failed: {error}"
        );
        format!("open VA-API H.264 session: {error}")
    })?;
    liucast_log::info!(
        "app::record_live",
        "video encoder session opened: VA-API device={device_label} {}x{}@{} bitrate={}kbps keyframe={}",
        width,
        height,
        options.fps,
        options.bitrate_kbps,
        options.keyframe_interval
    );
    preview.set_encoder("VAAPI");

    // Optional 9:16 lane: a second VA-API session encodes a portrait canvas
    // composed from the same captured frames. Both outputs write to independent
    // `MultiStream` queues and MKV recorders, so a stall in one never blocks
    // the other. Any failure opening this lane degrades to 16:9-only instead of
    // aborting the recording.
    //
    // TODO(opt-hw): the portrait crop/scale/NV12 path is CPU-only today; share
    // one GPU/DMA-BUF upload between the 16:9 and 9:16 encoders.
    let mut portrait_setup = if portrait_enabled {
        match open_portrait_setup(options, &vaapi, &device_label) {
            Ok(setup) => Some(setup),
            Err(error) => {
                liucast_log::warn!(
                    "app::record_live",
                    "9:16 lane disabled after setup failure: {error}"
                );
                None
            }
        }
    } else {
        None
    };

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
    preview.publish_frame(
        CANVAS_LANDSCAPE,
        &first_frame,
        first_video_pts_ns.max(0) as u64,
    );

    let first_portrait_packets = match portrait_setup.as_mut() {
        Some(setup) => {
            match encode_first_portrait_frame(setup, &first_frame, first_video_pts_ns, &preview) {
                Ok(packets) => packets,
                Err(error) => {
                    liucast_log::warn!(
                        "app::record_live",
                        "9:16 lane disabled after first-frame failure: {error}"
                    );
                    portrait_setup = None;
                    Vec::new()
                }
            }
        }
        None => Vec::new(),
    };

    let mut audio_params =
        AudioParameters::new(options.audio_codec, options.sample_rate, options.channels);
    audio_params.bitrate_bps = options.audio_bitrate_bps;
    let audio_encoder_settings = EncoderSettings::new(None, Some(audio_params.clone()));
    let audio_session = SoftwareBackend
        .open(&audio_encoder_settings)
        .map_err(|error| {
            format!(
                "open {} audio session: {error}",
                Codec::Audio(options.audio_codec).name()
            )
        })?;

    let mut video_config = CodecConfig::video(video_params.clone()).map_err(|e| e.to_string())?;
    if let Some(keyframe) = first_packets.iter().find(|packet| packet.keyframe) {
        video_config =
            liucast_codec::video::h264_config_from_keyframe(video_params.clone(), &keyframe.data)
                .map_err(|error| error.to_string())?;
    }
    let audio_config = CodecConfig::audio(audio_params.clone()).map_err(|e| e.to_string())?;
    let portrait_config = match portrait_setup.as_ref() {
        Some(setup) => {
            let mut config = CodecConfig::video(setup.params.clone()).map_err(|e| e.to_string())?;
            if let Some(keyframe) = first_portrait_packets.iter().find(|packet| packet.keyframe) {
                config = liucast_codec::video::h264_config_from_keyframe(
                    setup.params.clone(),
                    &keyframe.data,
                )
                .map_err(|error| error.to_string())?;
            }
            Some(config)
        }
        None => None,
    };
    let mut recorder = PacketRecorder::new(EncodedRecordingConfig {
        output_path: output.to_path_buf(),
        container: RecordingContainer::Mkv,
        tracks: vec![
            TrackSpec::new(1, video_config.clone()).named("video"),
            TrackSpec::new(2, audio_config.clone()).named("audio"),
        ],
    });
    recorder.start().map_err(|error| {
        liucast_log::error!(
            "app::record_live",
            "start MKV recorder {} failed: {error}",
            output.display()
        );
        format!("start MKV recorder {}: {error}", output.display())
    })?;
    liucast_log::info!(
        "app::record_live",
        "MKV recorder started path={} tracks=2 (video H.264 avcC={} bytes, audio {} {}Hz/{}ch private={} bytes)",
        output.display(),
        video_config.codec_private.len(),
        Codec::Audio(options.audio_codec).name(),
        options.sample_rate,
        options.channels,
        audio_config.codec_private.len()
    );
    let recorder = Arc::new(Mutex::new(recorder));
    let metrics = Arc::new(Mutex::new(PipelineMetrics::default()));

    // Independent recorder for the optional 9:16 canvas. Its own queue means
    // a slow portrait write never stalls the landscape MKV and vice versa.
    let portrait_path = portrait_setup.as_ref().map(|setup| setup.path.clone());
    let (portrait_recorder, portrait_metrics) = match (&portrait_path, &portrait_config) {
        (Some(dual_path), Some(dual_config)) => {
            let mut dual_recorder = PacketRecorder::new(EncodedRecordingConfig {
                output_path: dual_path.clone(),
                container: RecordingContainer::Mkv,
                tracks: vec![
                    TrackSpec::new(1, dual_config.clone()).named("video"),
                    TrackSpec::new(2, audio_config.clone()).named("audio"),
                ],
            });
            match dual_recorder.start() {
                Ok(()) => {
                    liucast_log::info!(
                        "app::record_live",
                        "portrait MKV recorder started path={} tracks=2 (video H.264 avcC={} bytes, audio private={} bytes)",
                        dual_path.display(),
                        dual_config.codec_private.len(),
                        audio_config.codec_private.len()
                    );
                    (
                        Some(Arc::new(Mutex::new(dual_recorder))),
                        Some(Arc::new(Mutex::new(PipelineMetrics::default()))),
                    )
                }
                Err(error) => {
                    liucast_log::warn!(
                        "app::record_live",
                        "9:16 lane disabled: start portrait MKV recorder {} failed: {error}",
                        dual_path.display()
                    );
                    portrait_setup = None;
                    (None, None)
                }
            }
        }
        _ => (None, None),
    };

    let audio_output_bitrate = if options.audio_codec == AudioCodec::PcmS16Le {
        options.sample_rate * u32::from(options.channels) * 16
    } else {
        options.audio_bitrate_bps
    };
    let mut output_config =
        OutputConfig::new(1, "local-mkv", Canvas::new(width, height, options.fps));
    output_config.destination = output.display().to_string();
    output_config.transport = TransportKind::File;
    output_config.video_codec = Codec::Video(VideoCodec::H264);
    output_config.audio_codec = Codec::Audio(options.audio_codec);
    output_config.video_bitrate_kbps = options.bitrate_kbps;
    output_config.audio_bitrate_bps = audio_output_bitrate;
    output_config.queue_capacity = options.queue_capacity;
    // Local MKV recordings use DropNewest: the file sink must never diverge
    // from the recorded block count (`validate_recorded_mkv` asserts it). The
    // bounded DropOldest + keyframe/IDR resync policy is reserved for external
    // outputs (`BranchDropPolicy::DropOldestResyncKeyframe` in liucast-graph).
    output_config.drop_policy = DropPolicy::DropNewest;
    let stream = MultiStream::start(vec![(
        output_config,
        Box::new(FilePacketSink {
            recorder: Arc::clone(&recorder),
            metrics: Arc::clone(&metrics),
        }),
    )])
    .map_err(|error| {
        liucast_log::error!("app::record_live", "start liucast-stream failed: {error}");
        format!("start liucast-stream: {error}")
    })?;
    let stream = Arc::new(Mutex::new(stream));
    if let Ok(mut guard) = metrics.lock() {
        guard.register(1, first_video_pts_ns, first_instant);
    }
    for packet in &first_packets {
        broadcast(&stream, packet)?;
    }

    let portrait_stream = match (
        &portrait_path,
        &portrait_recorder,
        &portrait_metrics,
        portrait_setup
            .as_ref()
            .map(|setup| (setup.width, setup.height)),
    ) {
        (Some(dual_path), Some(dual_recorder), Some(dual_metrics), Some((dual_w, dual_h))) => {
            let mut dual_config = OutputConfig::new(
                2,
                "local-mkv-portrait",
                Canvas::new(dual_w, dual_h, options.fps),
            );
            dual_config.destination = dual_path.display().to_string();
            dual_config.transport = TransportKind::File;
            dual_config.video_codec = Codec::Video(VideoCodec::H264);
            dual_config.audio_codec = Codec::Audio(options.audio_codec);
            dual_config.video_bitrate_kbps = options.dual_bitrate_kbps;
            dual_config.audio_bitrate_bps = audio_output_bitrate;
            dual_config.queue_capacity = options.queue_capacity;
            // Same local-recording policy as the 16:9 lane: keep the file
            // sink in lockstep with the recorded blocks (DropNewest).
            dual_config.drop_policy = DropPolicy::DropNewest;
            match MultiStream::start(vec![(
                dual_config,
                Box::new(FilePacketSink {
                    recorder: Arc::clone(dual_recorder),
                    metrics: Arc::clone(dual_metrics),
                }),
            )]) {
                Ok(dual_stream) => {
                    let dual_stream = Arc::new(Mutex::new(dual_stream));
                    if let Ok(mut guard) = dual_metrics.lock() {
                        guard.register(1, first_video_pts_ns, first_instant);
                    }
                    let mut degraded = false;
                    for packet in &first_portrait_packets {
                        if let Err(error) = broadcast(&dual_stream, packet) {
                            liucast_log::warn!(
                                "app::record_live",
                                "9:16 lane disabled: portrait broadcast failed: {error}"
                            );
                            degraded = true;
                            break;
                        }
                    }
                    if degraded {
                        portrait_setup = None;
                        None
                    } else {
                        Some(dual_stream)
                    }
                }
                Err(error) => {
                    liucast_log::warn!(
                        "app::record_live",
                        "9:16 lane disabled: start portrait liucast-stream failed: {error}"
                    );
                    portrait_setup = None;
                    None
                }
            }
        }
        _ => None,
    };
    liucast_log::info!(
        "app::record_live",
        "pipeline threads starting: first_video_packets={} first_portrait_packets={} dual_output={:?} origin_offset_video_us={} origin_offset_audio_us={}",
        first_packets.len(),
        first_portrait_packets.len(),
        portrait_path.as_ref().map(|path| path.display().to_string()),
        first_instant.saturating_duration_since(origin).as_micros(),
        first_audio.1.saturating_duration_since(origin).as_micros()
    );

    let stop = Arc::new(AtomicBool::new(false));
    let error_slot = Arc::new(Mutex::new(None));
    let portrait_error_slot = Arc::new(Mutex::new(None));
    let first_audio_frames = first_audio.0.data.len() / (usize::from(options.channels) * 2);
    let block_frames = first_audio_frames.max(16);
    let mut pipeline = AudioPipeline::new(AudioPipelineConfig {
        sample_rate: options.sample_rate,
        channels: options.channels,
        block_frames,
        ring_capacity_frames: block_frames.saturating_mul(8).max(4_800),
        max_drift_ppm: 1_500.0,
        dsp: DspSettings::default(),
        sidechain_source: None,
        clock_source: Some(1),
    })
    .map_err(|error| format!("audio pipeline: {error}"))?;
    pipeline
        .add_source(1, 1.0, false)
        .map_err(|error| format!("audio pipeline source: {error}"))?;

    let video_handle = {
        let stop = Arc::clone(&stop);
        let error_slot = Arc::clone(&error_slot);
        let portrait_error = Arc::clone(&portrait_error_slot);
        let shared = WorkerShared {
            stream: Arc::clone(&stream),
            portrait_stream: portrait_stream.clone(),
            metrics: Arc::clone(&metrics),
            stop: Arc::clone(&stop),
            error_slot: Arc::clone(&error_slot),
            portrait_error: Arc::clone(&portrait_error),
            preview: Arc::clone(&preview),
            origin,
        };
        let portrait_lane = match (portrait_setup.take(), &portrait_stream, &portrait_metrics) {
            (Some(setup), Some(_), Some(dual_metrics)) => Some(PortraitVideoLane {
                session: setup.session,
                compositor: setup.compositor,
                nv12: setup.nv12,
                metrics: Arc::clone(dual_metrics),
                width: setup.width,
                height: setup.height,
            }),
            _ => None,
        };
        let fps = options.fps;
        let period_ns = 1_000_000_000_u64 / u64::from(fps.max(1));
        let initial_due_ns = Some(first_video_pts_ns + period_ns as i64);
        thread::Builder::new()
            .name("liucast-record-video".into())
            .spawn(move || {
                let result = video_worker(
                    video_source,
                    video_session,
                    portrait_lane,
                    initial_due_ns,
                    shared,
                    fps,
                );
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
        let portrait_error = Arc::clone(&portrait_error_slot);
        let shared = WorkerShared {
            stream: Arc::clone(&stream),
            portrait_stream: portrait_stream.clone(),
            metrics: Arc::clone(&metrics),
            stop: Arc::clone(&stop),
            error_slot: Arc::clone(&error_slot),
            portrait_error: Arc::clone(&portrait_error),
            preview: Arc::clone(&preview),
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
                    pipeline,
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
    let mut last_metrics_sample = Instant::now();
    let mut last_metrics_frames = 0_u64;
    let mut last_metrics_bytes = 0_u64;
    while Instant::now() < deadline
        && !stop.load(Ordering::Acquire)
        && !cancel.load(Ordering::Acquire)
    {
        thread::sleep(Duration::from_millis(10));
        sampler.sample();
        // 1 Hz live telemetry for the UI: frames encoded per second, bytes
        // committed to the local container, instantaneous bitrate and drops
        // reported by the output queue. All measured, never synthesized.
        if last_metrics_sample.elapsed() >= Duration::from_secs(1) {
            let elapsed = last_metrics_sample.elapsed().as_secs_f64().max(0.001);
            last_metrics_sample = Instant::now();
            let frames = preview.frames_encoded();
            let fps = (frames.saturating_sub(last_metrics_frames) as f64 / elapsed) as f32;
            last_metrics_frames = frames;
            let bytes = recorder
                .lock()
                .ok()
                .and_then(|recorder| recorder.bytes_written())
                .unwrap_or(0);
            let bitrate_bps = if bytes > last_metrics_bytes {
                ((bytes - last_metrics_bytes) as f64 * 8.0 / elapsed) as u64
            } else {
                0
            };
            last_metrics_bytes = bytes;
            let packets_dropped = stream
                .lock()
                .ok()
                .and_then(|stream| stream.output_stats(1))
                .map(|stats| stats.packets_dropped)
                .unwrap_or(0);
            preview.publish_live_metrics(RecordingMetrics {
                fps,
                bytes_written: bytes,
                packets_dropped,
                bitrate_bps,
                encoder: "",
            });
        }
    }
    if cancel.load(Ordering::Acquire) {
        liucast_log::info!("app::record_live", "pipeline stop requested: cancel");
    } else if stop.load(Ordering::Acquire) {
        liucast_log::warn!("app::record_live", "pipeline stop requested: worker error");
    } else {
        liucast_log::info!(
            "app::record_live",
            "pipeline stop requested: duration elapsed"
        );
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
    let portrait_stats = match portrait_stream {
        Some(portrait_stream) => {
            let stopped = Arc::try_unwrap(portrait_stream)
                .map_err(|_| "portrait stream still has worker references".to_string())?
                .into_inner()
                .map_err(|_| "portrait stream mutex poisoned".to_string())?;
            Some(stopped.stop())
        }
        None => None,
    };
    liucast_log::info!(
        "app::record_live",
        "workers joined: video/audio stopped, stream stopped (recorders pending flush)"
    );
    let summary = recorder
        .lock()
        .map_err(|_| "recorder mutex poisoned".to_string())?
        .finish()
        .map_err(|error| format!("finish MKV: {error}"))?;
    liucast_log::info!(
        "app::record_live",
        "recorder finished: bytes={} duration={:?}",
        summary.bytes_written,
        summary.duration
    );
    let portrait_summary = match &portrait_recorder {
        Some(recorder) => match recorder.lock() {
            Ok(mut recorder) => match recorder.finish() {
                Ok(summary) => {
                    liucast_log::info!(
                        "app::record_live",
                        "portrait recorder finished: bytes={} duration={:?}",
                        summary.bytes_written,
                        summary.duration
                    );
                    Some(summary)
                }
                Err(error) => {
                    liucast_log::warn!(
                        "app::record_live",
                        "9:16 lane degraded: finish portrait MKV failed: {error}"
                    );
                    None
                }
            },
            Err(_) => {
                liucast_log::warn!(
                    "app::record_live",
                    "9:16 lane degraded: portrait recorder mutex poisoned"
                );
                None
            }
        },
        None => None,
    };
    if let Some(output_stats) = stats.first() {
        liucast_log::info!(
            "app::record_live",
            "stream stats: packets_sent={} bytes_sent={} packets_dropped={} drop_reasons={{queue_full={},awaiting_keyframe={},sink_failed={},output_closed={},synthetic_blocked={}}} resyncs={} reconnects={} awaiting_keyframe={} bitrate_bps={}",
            output_stats.packets_sent,
            output_stats.bytes_sent,
            output_stats.packets_dropped,
            output_stats.drop_reasons.queue_full,
            output_stats.drop_reasons.awaiting_keyframe,
            output_stats.drop_reasons.sink_failed,
            output_stats.drop_reasons.output_closed,
            output_stats.drop_reasons.synthetic_blocked,
            output_stats.resyncs,
            output_stats.reconnects,
            output_stats.awaiting_keyframe,
            output_stats.bitrate_bps
        );
    }
    if let Some(portrait_stats) = portrait_stats.as_ref().and_then(|stats| stats.first()) {
        liucast_log::info!(
            "app::record_live",
            "portrait stream stats: packets_sent={} bytes_sent={} packets_dropped={} drop_reasons={{queue_full={},awaiting_keyframe={},sink_failed={},output_closed={},synthetic_blocked={}}} resyncs={} reconnects={}",
            portrait_stats.packets_sent,
            portrait_stats.bytes_sent,
            portrait_stats.packets_dropped,
            portrait_stats.drop_reasons.queue_full,
            portrait_stats.drop_reasons.awaiting_keyframe,
            portrait_stats.drop_reasons.sink_failed,
            portrait_stats.drop_reasons.output_closed,
            portrait_stats.drop_reasons.synthetic_blocked,
            portrait_stats.resyncs,
            portrait_stats.reconnects
        );
    }
    if let Some(error) = worker_errors.first() {
        return Err(format!("recording worker failed: {error}"));
    }

    let output_stats = stats
        .first()
        .ok_or_else(|| "liucast-stream returned no output stats".to_string())?;
    let validation = validate_recorded_mkv(
        &expected_output,
        &video_config.codec_private,
        options.audio_codec,
        &audio_config.codec_private,
        output_stats.packets_sent,
    )?;
    let av_offset_ms = validation.av_first_offset_ms();
    let av_last_offset_ms = validation.av_last_offset_ms();
    let av_drift_ms = validation.av_drift_ms();
    let bytes_len = validation.bytes_len;
    let video_blocks = validation.video_blocks;
    let audio_blocks = validation.audio_blocks;
    let keyframes = validation.keyframes;
    let mut portrait_validation = None;
    if let (Some(dual_path), Some(dual_config), Some(dual_stats)) = (
        portrait_path.as_ref(),
        portrait_config.as_ref(),
        portrait_stats.as_ref().and_then(|stats| stats.first()),
    ) {
        match validate_recorded_mkv(
            dual_path,
            &dual_config.codec_private,
            options.audio_codec,
            &audio_config.codec_private,
            dual_stats.packets_sent,
        ) {
            Ok(dual) => portrait_validation = Some(dual),
            Err(error) => {
                liucast_log::warn!(
                    "app::record_live",
                    "9:16 lane degraded: portrait MKV {} validation failed: {error}",
                    dual_path.display()
                );
            }
        }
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
    let (rss_start_kb, rss_peak_kb, rss_end_kb, vram_start_bytes, vram_peak_bytes, vram_end_bytes) =
        sampler.memory_summary();
    let elapsed_ms = started.elapsed().as_millis();
    let duration_secs = (validation.last_video_ms.max(validation.last_audio_ms) as f64) / 1_000.0;
    let fps_effective = if duration_secs > 0.0 {
        video_blocks as f64 / duration_secs
    } else {
        0.0
    };
    liucast_log::info!(
        "app::record_live",
        "validation ok: mkv_bytes={} mkv_blocks={} (video={} audio={}) keyframes={} capture_skipped={} av_first_offset_ms={} av_last_offset_ms={} av_drift_ms={} latency_ms video_p95={:.2} audio_p95={:.2} sink_p95={:.2} cpu_avg={:.1}% gpu_max={:.1}% rss_kb={{start={},peak={},end={}}} vram_bytes={{start={},peak={},end={}}} elapsed_ms={} fps_effective={:.2}",
        bytes_len,
        validation.blocks,
        video_blocks,
        audio_blocks,
        keyframes,
        capture_skipped,
        av_offset_ms,
        av_last_offset_ms,
        av_drift_ms,
        video_p95_ms,
        audio_p95_ms,
        sink_p95_ms,
        cpu_avg,
        gpu_max,
        rss_start_kb,
        rss_peak_kb,
        rss_end_kb,
        vram_start_bytes,
        vram_peak_bytes,
        vram_end_bytes,
        elapsed_ms,
        fps_effective
    );
    let drop_reasons = &output_stats.drop_reasons;
    println!(
        "record-live: ok (capture={} device={} {}x{}@{} bitrate={}kbps keyframe={} format={:?} audio={} {}Hz/{}ch {} mkv_bytes={} bytes duration={:?} video_packets={} audio_packets={} keyframes={} capture_skipped={} packets_sent={} stream_bytes={} av_first_offset_ms={} av_last_offset_ms={} av_drift_ms={} latency_ms video_avg={:.2} video_p95={:.2} video_max={:.2} audio_avg={:.2} audio_p95={:.2} audio_max={:.2} sink_p95={:.2} sink_max={:.2} cpu_avg={:.1}% cpu_max={:.1}% gpu_avg={:.1}% gpu_max={:.1}% gpus={} drop_reasons={{queue_full={},awaiting_keyframe={},sink_failed={},output_closed={},total={}}} resyncs={} reconnects={} rss_kb={{start={},peak={},end={}}} vram_bytes={{start={},peak={},end={}}} elapsed_ms={} fps_effective={:.2})",
        video_kind.name(),
        device_label,
        width,
        height,
        options.fps,
        options.bitrate_kbps,
        options.keyframe_interval,
        capture_format,
        audio_kind.name(),
        options.sample_rate,
        options.channels,
        Codec::Audio(options.audio_codec).name(),
        summary.bytes_written,
        summary.duration,
        video_blocks,
        audio_blocks,
        keyframes,
        capture_skipped,
        output_stats.packets_sent,
        output_stats.bytes_sent,
        av_offset_ms,
        av_last_offset_ms,
        av_drift_ms,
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
        output_stats.reconnects,
        rss_start_kb,
        rss_peak_kb,
        rss_end_kb,
        vram_start_bytes,
        vram_peak_bytes,
        vram_end_bytes,
        elapsed_ms,
        fps_effective
    );
    println!("mkv: {}", expected_output.display());
    let mut message = format!(
        "grabacion guardada: {} ({:.1} MB, {:?})",
        expected_output.display(),
        summary.bytes_written as f64 / 1_048_576.0,
        summary.duration
    );
    if let (Some(dual_path), Some(dual), Some(dual_summary), Some(dual_stats)) = (
        portrait_path.as_ref(),
        portrait_validation.as_ref(),
        portrait_summary.as_ref(),
        portrait_stats.as_ref().and_then(|stats| stats.first()),
    ) {
        let dual_drop = &dual_stats.drop_reasons;
        println!(
            "dual-live: ok (output={} {}x{}@{} bitrate={}kbps mkv_bytes={} duration={:?} video_packets={} audio_packets={} keyframes={} av_first_offset_ms={} av_last_offset_ms={} av_drift_ms={} packets_sent={} drop_reasons={{queue_full={},awaiting_keyframe={},sink_failed={},output_closed={},total={}}} resyncs={} reconnects={})",
            dual_path.display(),
            options.dual_width,
            options.dual_height,
            options.fps,
            options.dual_bitrate_kbps,
            dual_summary.bytes_written,
            dual_summary.duration,
            dual.video_blocks,
            dual.audio_blocks,
            dual.keyframes,
            dual.av_first_offset_ms(),
            dual.av_last_offset_ms(),
            dual.av_drift_ms(),
            dual_stats.packets_sent,
            dual_drop.queue_full,
            dual_drop.awaiting_keyframe,
            dual_drop.sink_failed,
            dual_drop.output_closed,
            dual_drop.total(),
            dual_stats.resyncs,
            dual_stats.reconnects
        );
        println!("dual-mkv: {}", dual_path.display());
        message.push_str(&format!(
            "; dual: {} ({:.1} MB, {:?})",
            dual_path.display(),
            dual_summary.bytes_written as f64 / 1_048_576.0,
            dual_summary.duration
        ));
    } else if options.dual_output.is_some() {
        let detail = portrait_error_slot
            .lock()
            .ok()
            .and_then(|slot| slot.clone());
        match detail {
            Some(error) => {
                liucast_log::warn!("app::record_live", "9:16 lane omitted: {error}");
                message.push_str(&format!("; 9:16 fallo: {error}"));
            }
            None => {
                liucast_log::warn!(
                    "app::record_live",
                    "9:16 lane omitted by graph plan or setup failure"
                );
                message.push_str("; 9:16 omitido");
            }
        }
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_capture::CaptureAvailability;
    use liucast_encoder::{
        AudioBuffer as EncoderAudioBuffer, EncoderBackendKind, EncoderError,
        VideoFrame as EncoderVideoFrame,
    };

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
        // Audio codec defaults to AAC-LC at 160 kbps and can be overridden.
        let defaults = parse_record_live_options(&[]).unwrap();
        assert_eq!(defaults.audio_codec, AudioCodec::AacLc);
        assert_eq!(defaults.audio_bitrate_bps, 160_000);
        let aac = parse_record_live_options(&[
            "--audio-codec".into(),
            "aac".into(),
            "--audio-bitrate".into(),
            "128000".into(),
        ])
        .unwrap();
        assert_eq!(aac.audio_codec, AudioCodec::AacLc);
        assert_eq!(aac.audio_bitrate_bps, 128_000);
        let pcm = parse_record_live_options(&[
            "--audio-codec".into(),
            "pcm".into(),
            "--sample-rate".into(),
            "22050".into(),
            "--channels".into(),
            "6".into(),
        ])
        .unwrap();
        assert_eq!(pcm.audio_codec, AudioCodec::PcmS16Le);
        assert_eq!(pcm.sample_rate, 22_050);
        assert_eq!(pcm.channels, 6);
        // AAC-LC validates its live range and rejects contract-only codecs.
        assert!(parse_record_live_options(&[
            "--audio-codec".into(),
            "aac".into(),
            "--sample-rate".into(),
            "22050".into(),
        ])
        .is_err());
        assert!(parse_record_live_options(&[
            "--audio-codec".into(),
            "aac".into(),
            "--channels".into(),
            "6".into(),
        ])
        .is_err());
        assert!(parse_record_live_options(&[
            "--audio-codec".into(),
            "aac".into(),
            "--audio-bitrate".into(),
            "1000".into(),
        ])
        .is_err());
        assert!(parse_record_live_options(&["--audio-codec".into(), "opus".into(),]).is_err());
        assert!(parse_record_live_options(&["--audio-codec".into(), "flac".into(),]).is_err());
        // Synthetic capture requires explicit dimensions; audio capture is
        // selectable and the dual 9:16 output is validated independently.
        assert!(
            parse_record_live_options(&["--video-source".into(), "synthetic".into(),]).is_err()
        );
        let synthetic = parse_record_live_options(&[
            "--video-source".into(),
            "synthetic".into(),
            "--width".into(),
            "640".into(),
            "--height".into(),
            "360".into(),
            "--audio-capture".into(),
            "synthetic".into(),
        ])
        .unwrap();
        assert_eq!(synthetic.video_source, "synthetic");
        assert_eq!(synthetic.audio_capture, "synthetic");
        assert!(parse_record_live_options(&["--audio-capture".into(), "pulse".into(),]).is_err());
        let dual = parse_record_live_options(&[
            "--output".into(),
            "landscape.mkv".into(),
            "--dual-output".into(),
            "portrait.mkv".into(),
            "--dual-width".into(),
            "720".into(),
            "--dual-height".into(),
            "1280".into(),
            "--dual-bitrate".into(),
            "4000".into(),
        ])
        .unwrap();
        assert_eq!(
            dual.dual_output.as_deref(),
            Some(std::path::Path::new("portrait.mkv"))
        );
        assert_eq!(dual.dual_width, 720);
        assert_eq!(dual.dual_height, 1280);
        assert_eq!(dual.dual_bitrate_kbps, 4000);
        assert!(
            parse_record_live_options(&["--dual-output".into(), "portrait.mp4".into()]).is_err()
        );
        assert!(parse_record_live_options(&[
            "--output".into(),
            "same.mkv".into(),
            "--dual-output".into(),
            "same.mkv".into(),
        ])
        .is_err());
        assert!(parse_record_live_options(&["--dual-width".into(), "3".into()]).is_err());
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

    struct CollectAudioSink(Arc<Mutex<Vec<EncodedPacket>>>);

    impl PacketSink for CollectAudioSink {
        fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
            if let Ok(mut packets) = self.0.lock() {
                packets.push(packet.clone());
            }
            Ok(())
        }
    }

    #[test]
    fn audio_worker_aac_lc_with_flush_produces_valid_mkv() {
        let sample_rate = 48_000;
        let channels = 2;
        let audio_params = AudioParameters {
            codec: AudioCodec::AacLc,
            sample_rate,
            channels,
            bitrate_bps: 128_000,
        };
        let settings = EncoderSettings::new(None, Some(audio_params.clone()));
        let session = SoftwareBackend.open(&settings).unwrap();
        let capture = CaptureRegistry::platform();
        let source = capture
            .open_audio(
                CaptureBackendKind::Synthetic,
                &AudioCaptureSettings::new(sample_rate, channels),
            )
            .unwrap();
        let mut pipeline = AudioPipeline::new(AudioPipelineConfig {
            sample_rate,
            channels,
            block_frames: (sample_rate / 50) as usize,
            ring_capacity_frames: 4_800,
            max_drift_ppm: 1_500.0,
            dsp: DspSettings::default(),
            sidechain_source: None,
            clock_source: Some(1),
        })
        .unwrap();
        pipeline.add_source(1, 1.0, false).unwrap();
        let output = temporary_output_path();
        let audio_config = CodecConfig::audio(audio_params).unwrap();
        let mut recorder = PacketRecorder::new(EncodedRecordingConfig {
            output_path: output.clone(),
            container: RecordingContainer::Mkv,
            tracks: vec![TrackSpec::new(2, audio_config).named("audio")],
        });
        recorder.start().unwrap();
        let recorder = Arc::new(Mutex::new(recorder));
        let metrics = Arc::new(Mutex::new(PipelineMetrics::default()));
        let packets = Arc::new(Mutex::new(Vec::new()));
        let mut output_config = OutputConfig::new(2, "audio-mkv", Canvas::new(64, 36, 30));
        output_config.destination = output.display().to_string();
        output_config.transport = TransportKind::File;
        output_config.video_codec = Codec::Video(VideoCodec::RawRgba);
        output_config.audio_codec = Codec::Audio(AudioCodec::AacLc);
        output_config.audio_bitrate_bps = 128_000;
        output_config.queue_capacity = 64;
        output_config.drop_policy = DropPolicy::DropNewest;
        let stream = MultiStream::start(vec![(
            output_config,
            Box::new(CollectAudioSink(Arc::clone(&packets))),
        )])
        .unwrap();
        let stream = Arc::new(Mutex::new(stream));
        let stop = Arc::new(AtomicBool::new(false));
        let error_slot = Arc::new(Mutex::new(None));
        let origin = Instant::now();
        let shared = WorkerShared {
            stream: Arc::clone(&stream),
            portrait_stream: None,
            metrics: Arc::clone(&metrics),
            stop: Arc::clone(&stop),
            error_slot: Arc::clone(&error_slot),
            portrait_error: Arc::new(Mutex::new(None)),
            preview: Arc::new(PreviewSink::new()),
            origin,
        };
        // Feed the synthetic source through the real audio_worker on its own thread.
        let worker = thread::spawn(move || {
            audio_worker(
                source,
                pipeline,
                session,
                None,
                shared,
                sample_rate,
                channels,
            )
        });
        thread::sleep(Duration::from_millis(1_050));
        stop.store(true, Ordering::Release);
        let worker_result = worker.join().unwrap();
        assert!(worker_result.is_ok(), "{worker_result:?}");
        let stats = match Arc::try_unwrap(stream) {
            Ok(stream) => stream.into_inner().unwrap().stop(),
            Err(_) => panic!("stream still shared"),
        };
        assert!(packets.lock().unwrap().len() >= 2);
        assert!(stats[0].packets_sent >= 2);
        // The flush packet must be broadcast before the stream stops.
        let last = packets.lock().unwrap().last().cloned().unwrap();
        assert_eq!(last.codec, Codec::Audio(AudioCodec::AacLc));
        assert_eq!(last.format, liucast_codec::BitstreamFormat::AacAdts);
        assert_eq!(&last.data[..2], &[0xff, 0xf1]);
        // Replay the collected packets into an MKV to validate the container path.
        {
            let mut guard = recorder.lock().unwrap();
            for packet in packets.lock().unwrap().iter() {
                guard.write_packet(packet).unwrap();
            }
        }
        let mut recorder = match Arc::try_unwrap(recorder) {
            Ok(recorder) => recorder.into_inner().unwrap(),
            Err(_) => panic!("recorder still shared"),
        };
        let summary = recorder.finish().unwrap();
        assert!(summary.bytes_written > 0);
        let bytes = std::fs::read(&output).unwrap();
        let parsed = parse_mkv(&bytes).unwrap();
        assert_eq!(parsed.tracks.len(), 1);
        assert_eq!(parsed.tracks[0].codec_id, "A_AAC");
        assert_eq!(parsed.tracks[0].codec_private, vec![0x11, 0x90]);
        assert_eq!(parsed.blocks.len(), packets.lock().unwrap().len());
        let _ = std::fs::remove_file(output);
        assert!(error_slot.lock().unwrap().is_none());
    }

    #[test]
    fn parser_accepts_graph_node_flags_and_rejects_bad_values() {
        let options = parse_record_live_options(&[
            "--bypass-node".into(),
            "3".into(),
            "--mute-node".into(),
            "6".into(),
            "--solo-node".into(),
            "4".into(),
            "--bypass-node".into(),
            "5".into(),
        ])
        .unwrap();
        assert_eq!(options.bypass_nodes, vec![3, 5]);
        assert_eq!(options.mute_nodes, vec![6]);
        assert_eq!(options.solo_nodes, vec![4]);
        assert!(parse_record_live_options(&["--bypass-node".into(), "abc".into()]).is_err());
        assert!(parse_record_live_options(&["--mute-node".into(), "-1".into()]).is_err());
        let missing = parse_record_live_options(&["--solo-node".into()]).unwrap_err();
        assert!(missing.contains("missing value"), "{missing}");
    }

    fn gate_for(arguments: &[&str]) -> Result<PipelineGraphGate, String> {
        let owned: Vec<String> = arguments.iter().map(|value| (*value).to_string()).collect();
        let options = parse_record_live_options(&owned)?;
        pipeline_graph_gate(&options)
    }

    #[test]
    fn pipeline_graph_gate_maps_node_flags_to_concrete_lanes() {
        let base = gate_for(&[]).unwrap();
        assert!(base.record_active);
        assert!(base.portrait_active);
        assert_eq!(base.record_reason, None);
        assert_eq!(base.portrait_reason, None);
        assert_eq!(base.plan.branches.len(), 2);

        // Muting the 9:16 output (node 6) keeps the 16:9 recording alive.
        let muted = gate_for(&["--mute-node", "6"]).unwrap();
        assert!(muted.record_active);
        assert!(!muted.portrait_active);
        assert_eq!(muted.portrait_reason, Some(DegradeReason::Muted(6)));

        // Soloing node 4 restricts the plan to the 16:9 lane.
        let solo = gate_for(&["--solo-node", "4"]).unwrap();
        assert!(solo.record_active);
        assert!(!solo.portrait_active);
        assert_eq!(solo.portrait_reason, Some(DegradeReason::NotSolo(6)));

        // Muting node 4 disables the mandatory recording lane.
        let muted_record = gate_for(&["--mute-node", "4"]).unwrap();
        assert!(!muted_record.record_active);
        assert_eq!(muted_record.record_reason, Some(DegradeReason::Muted(4)));

        // Bypassing the color filter (node 3) rewires both outputs to the
        // capture source without degrading either lane.
        let bypassed = gate_for(&["--bypass-node", "3"]).unwrap();
        assert!(bypassed.record_active);
        assert!(bypassed.portrait_active);
        assert_eq!(bypassed.portrait_reason, None);

        // Unknown node ids surface the flag name and the graph error.
        let error = gate_for(&["--bypass-node", "99"]).unwrap_err();
        assert!(error.contains("--bypass-node 99"), "{error}");
        assert!(error.contains("nodo 99"), "{error}");
    }

    #[test]
    fn graph_option_loads_lcg_preset_for_the_gate() {
        let path = temporary_output_path().with_extension("lcg");
        let archive = Graph::preset_local_mkv_1min().to_lcg().unwrap();
        std::fs::write(&path, archive).unwrap();
        let path_string = path.to_string_lossy().into_owned();
        let options = parse_record_live_options(&["--graph".into(), path_string.clone()]).unwrap();
        assert_eq!(options.graph.as_deref(), Some(path.as_path()));
        let gate = pipeline_graph_gate(&options).unwrap();
        assert!(gate.record_active);
        assert!(gate.portrait_active);
        assert_eq!(gate.plan.branches.len(), 2);
        // Node flags still apply on top of a loaded graph.
        let gate = gate_for(&["--graph", &path_string, "--mute-node", "6"]).unwrap();
        assert!(gate.record_active);
        assert!(!gate.portrait_active);
        let _ = std::fs::remove_file(&path);

        // Missing or malformed archives fail with the flag name.
        let missing = path.to_string_lossy().into_owned();
        let error = gate_for(&["--graph", &missing]).unwrap_err();
        assert!(error.contains("--graph"), "{error}");
        let broken = temporary_output_path().with_extension("lcg");
        std::fs::write(&broken, "LIUCAST-GRAPH 99\n{}").unwrap();
        let broken_string = broken.to_string_lossy().into_owned();
        let error = gate_for(&["--graph", &broken_string]).unwrap_err();
        assert!(error.contains("--graph"), "{error}");
        assert!(error.contains("version de esquema 99"), "{error}");
        let _ = std::fs::remove_file(&broken);
    }

    struct FailingPortraitSession;

    impl EncoderSession for FailingPortraitSession {
        fn backend(&self) -> EncoderBackendKind {
            EncoderBackendKind::Vaapi
        }

        fn encode_video(
            &mut self,
            _frame: &EncoderVideoFrame,
        ) -> Result<Vec<EncodedPacket>, EncoderError> {
            Err(EncoderError::Backend("forced portrait failure".into()))
        }

        fn encode_audio(
            &mut self,
            _audio: &EncoderAudioBuffer,
        ) -> Result<Vec<EncodedPacket>, EncoderError> {
            Err(EncoderError::Backend("portrait audio unused".into()))
        }

        fn flush(&mut self) -> Result<Vec<EncodedPacket>, EncoderError> {
            Err(EncoderError::Backend(
                "forced portrait flush failure".into(),
            ))
        }
    }

    struct StubVideo {
        origin: Instant,
        frames: u64,
    }

    impl VideoCaptureSource for StubVideo {
        fn info(&self) -> CaptureBackendInfo {
            CaptureBackendInfo {
                kind: CaptureBackendKind::Synthetic,
                name: "stub-video".into(),
                video: true,
                audio: false,
                availability: CaptureAvailability::Live,
                reason: "test stub".into(),
            }
        }

        fn next_frame(&mut self) -> Result<RawVideoFrame, CaptureError> {
            thread::sleep(Duration::from_millis(4));
            self.frames += 1;
            Ok(RawVideoFrame {
                width: 64,
                height: 36,
                format: PixelFormat::Rgba8,
                stride: 64 * 4,
                pts: 0,
                dts: 0,
                timebase_num: 1,
                timebase_den: 1,
                data: vec![128; 64 * 36 * 4],
            })
        }

        fn last_frame_instant(&self) -> Option<Instant> {
            Some(self.origin + Duration::from_millis(self.frames * 33))
        }
    }

    #[test]
    fn video_worker_degrades_portrait_lane_and_keeps_16x9_recording() {
        let (width, height, fps) = (64_u32, 36_u32, 30_u32);
        let mut output_config = OutputConfig::new(1, "local-mkv", Canvas::new(width, height, fps));
        output_config.destination = "collect".into();
        output_config.transport = TransportKind::File;
        output_config.video_codec = Codec::Video(VideoCodec::RawRgba);
        output_config.audio_codec = Codec::Audio(AudioCodec::PcmS16Le);
        output_config.queue_capacity = 256;
        output_config.drop_policy = DropPolicy::DropNewest;
        let packets = Arc::new(Mutex::new(Vec::new()));
        let stream = MultiStream::start(vec![(
            output_config,
            Box::new(CollectAudioSink(Arc::clone(&packets))),
        )])
        .unwrap();
        let stream = Arc::new(Mutex::new(stream));

        let portrait = PortraitVideoLane {
            session: Box::new(FailingPortraitSession),
            compositor: Compositor::new(CompositeConfig {
                width,
                height,
                ..CompositeConfig::default()
            })
            .unwrap(),
            nv12: vec![0_u8; (width as usize) * (height as usize) * 3 / 2],
            metrics: Arc::new(Mutex::new(PipelineMetrics::default())),
            width,
            height,
        };

        let video_params =
            VideoParameters::new(VideoCodec::RawRgba, width, height, FrameRate::fps(fps));
        let settings = EncoderSettings::new(Some(video_params), None);
        let session = SoftwareBackend.open(&settings).unwrap();

        let origin = Instant::now();
        let source = Box::new(StubVideo { origin, frames: 0 });
        let stop = Arc::new(AtomicBool::new(false));
        let error_slot = Arc::new(Mutex::new(None));
        let portrait_error = Arc::new(Mutex::new(None));
        let shared = WorkerShared {
            stream: Arc::clone(&stream),
            portrait_stream: None,
            metrics: Arc::new(Mutex::new(PipelineMetrics::default())),
            stop: Arc::clone(&stop),
            error_slot: Arc::clone(&error_slot),
            portrait_error: Arc::clone(&portrait_error),
            preview: Arc::new(PreviewSink::new()),
            origin,
        };

        let worker =
            thread::spawn(move || video_worker(source, session, Some(portrait), None, shared, fps));
        thread::sleep(Duration::from_millis(200));
        stop.store(true, Ordering::Release);
        let result = worker.join().unwrap();
        assert!(result.is_ok(), "16:9 lane must survive: {result:?}");
        assert!(error_slot.lock().unwrap().is_none());
        let portrait_message = portrait_error.lock().unwrap().clone();
        assert!(
            portrait_message
                .as_deref()
                .is_some_and(|message| message.contains("VA-API portrait encode")),
            "portrait error not recorded: {portrait_message:?}"
        );
        let stats = match Arc::try_unwrap(stream) {
            Ok(stream) => stream.into_inner().unwrap().stop(),
            Err(_) => panic!("stream still shared"),
        };
        let video_packets = packets
            .lock()
            .unwrap()
            .iter()
            .filter(|packet| packet.track_id == 1)
            .count();
        assert!(video_packets >= 1, "no 16:9 video packets reached the sink");
        assert!(stats[0].packets_sent >= 1);
    }

    fn preview_frame(
        width: u32,
        height: u32,
        format: PixelFormat,
        color: [u8; 4],
    ) -> RawVideoFrame {
        let bytes = match format {
            PixelFormat::Rgba8 | PixelFormat::Bgra8 => (width * height * 4) as usize,
            PixelFormat::Nv12 | PixelFormat::Yuv420p => (width * height * 3 / 2) as usize,
        };
        let mut data = vec![0_u8; bytes];
        match format {
            PixelFormat::Rgba8 | PixelFormat::Bgra8 => {
                for pixel in data.as_chunks_mut::<4>().0 {
                    *pixel = color;
                }
            }
            PixelFormat::Nv12 => {
                data[..(width * height) as usize].fill(color[0]);
                for pair in data[(width * height) as usize..].as_chunks_mut::<2>().0 {
                    pair[0] = color[1];
                    pair[1] = color[2];
                }
            }
            PixelFormat::Yuv420p => {
                let y_plane = (width * height) as usize;
                let chroma = (width * height / 4) as usize;
                data[..y_plane].fill(color[0]);
                data[y_plane..y_plane + chroma].fill(color[1]);
                data[y_plane + chroma..].fill(color[2]);
            }
        }
        RawVideoFrame {
            width,
            height,
            format,
            stride: match format {
                PixelFormat::Rgba8 | PixelFormat::Bgra8 => (width * 4) as usize,
                PixelFormat::Nv12 | PixelFormat::Yuv420p => width as usize,
            },
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 1_000_000_000,
            data,
        }
    }

    #[test]
    fn preview_sink_downscales_all_pixel_formats_and_swaps_buffers() {
        let sink = PreviewSink::new();
        // RGBA red -> 0x00ff0000 after nearest downscale.
        let rgba = preview_frame(4, 4, PixelFormat::Rgba8, [255, 0, 0, 255]);
        sink.publish_frame(CANVAS_LANDSCAPE, &rgba, 1);
        let update = sink.take_latest();
        let (canvas, seq, width, height, pixels) = &update.frames[0];
        assert_eq!(*canvas, CANVAS_LANDSCAPE);
        assert_eq!(*seq, 1);
        assert_eq!(
            (*width, *height),
            (PREVIEW_LANDSCAPE_WIDTH, PREVIEW_LANDSCAPE_HEIGHT)
        );
        assert_eq!(
            pixels.len(),
            (PREVIEW_LANDSCAPE_WIDTH * PREVIEW_LANDSCAPE_HEIGHT) as usize
        );
        assert!(pixels.iter().all(|pixel| *pixel == 0x00ff_0000));
        // Thumbnail of the screen node was published as well.
        assert_eq!(update.thumbnails.len(), 1);
        assert_eq!(update.thumbnails[0].0, PREVIEW_SCREEN_NODE);
        assert_eq!(
            (update.thumbnails[0].1.width, update.thumbnails[0].1.height),
            (THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT)
        );
        // Second drain without a new frame yields nothing.
        assert!(sink.take_latest().frames.is_empty());
        assert!(sink.take_latest().thumbnails.is_empty());
        // Throttle: a frame published 100 ms later is skipped, 600 ms is accepted.
        sink.publish_frame(CANVAS_LANDSCAPE, &rgba, 100_000_000);
        assert!(sink.take_latest().frames.is_empty());
        sink.publish_frame(CANVAS_LANDSCAPE, &rgba, 600_000_000);
        let update = sink.take_latest();
        assert_eq!(update.frames[0].1, 2, "sequence did not advance");
        assert_eq!(update.frames[0].4.len(), pixels.len());

        // BGRA green and NV12 blue map to the expected RGB packing.
        let bgra = preview_frame(4, 4, PixelFormat::Bgra8, [0, 255, 0, 255]);
        sink.publish_frame(CANVAS_PORTRAIT, &bgra, 1_200_000_000);
        let update = sink.take_latest();
        let portrait = update
            .frames
            .iter()
            .find(|frame| frame.0 == CANVAS_PORTRAIT)
            .expect("portrait frame");
        assert_eq!(
            (portrait.2, portrait.3),
            (PREVIEW_PORTRAIT_WIDTH, PREVIEW_PORTRAIT_HEIGHT)
        );
        assert_eq!(portrait.4[0], 0x0000_ff00);

        // NV12: luma 16 and neutral chroma is RGB(0,0,0) in limited range.
        let nv12 = preview_frame(4, 4, PixelFormat::Nv12, [16, 128, 128, 0]);
        sink.publish_frame(CANVAS_PORTRAIT, &nv12, 1_800_000_000);
        let update = sink.take_latest();
        let portrait = update
            .frames
            .iter()
            .find(|frame| frame.0 == CANVAS_PORTRAIT)
            .expect("portrait nv12 frame");
        assert_eq!(portrait.4[0], 0x0000_0000);

        // YUV420p with white luma maps to light grey.
        let yuv = preview_frame(4, 4, PixelFormat::Yuv420p, [235, 128, 128, 0]);
        sink.publish_frame(CANVAS_PORTRAIT, &yuv, 2_400_000_000);
        let update = sink.take_latest();
        let portrait = update
            .frames
            .iter()
            .find(|frame| frame.0 == CANVAS_PORTRAIT)
            .expect("portrait yuv420p frame");
        assert_eq!(portrait.4[0], 0x00ff_ffff);

        // Malformed frames never panic nor publish.
        let mut truncated = preview_frame(4, 4, PixelFormat::Rgba8, [0, 0, 0, 255]);
        truncated.data.truncate(4);
        sink.publish_frame(CANVAS_LANDSCAPE, &truncated, 3_000_000_000);
        assert!(sink.take_latest().frames.is_empty());
        let empty = RawVideoFrame {
            width: 0,
            height: 0,
            format: PixelFormat::Rgba8,
            stride: 0,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 1,
            data: Vec::new(),
        };
        sink.publish_frame(CANVAS_LANDSCAPE, &empty, 3_600_000_000);
        assert!(sink.take_latest().frames.is_empty());
    }

    #[test]
    fn preview_sink_publishes_audio_bars_for_the_microphone_node() {
        let sink = PreviewSink::new();
        sink.publish_audio(0.9, 0);
        let update = sink.take_latest();
        let (node, thumbnail) = update
            .thumbnails
            .iter()
            .find(|(node, _)| *node == PREVIEW_MIC_NODE)
            .expect("mic thumbnail");
        assert_eq!(*node, PREVIEW_MIC_NODE);
        assert_eq!(
            (thumbnail.width, thumbnail.height),
            (THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT)
        );
        // Peak 0.9 draws 7+6+5 = 18 green bar pixels (one column per bar).
        let green = thumbnail
            .pixels
            .iter()
            .filter(|pixel| **pixel == 0x0000_6000)
            .count();
        assert_eq!(green, 18, "audio bars not drawn ({green})");
        // Zero peak draws one-pixel minimum bars.
        sink.publish_audio(0.0, 1_000_000_000);
        let update = sink.take_latest();
        let thumbnail = &update
            .thumbnails
            .iter()
            .find(|(node, _)| *node == PREVIEW_MIC_NODE)
            .expect("mic thumbnail")
            .1;
        let green_floor = thumbnail
            .pixels
            .iter()
            .filter(|pixel| **pixel == 0x0000_6000)
            .count();
        assert_eq!(green_floor, 3);
    }

    #[test]
    fn preview_sink_exposes_mic_peak_even_when_thumbnail_is_throttled() {
        let sink = PreviewSink::new();
        sink.publish_audio(0.9, 1_000_000_000);
        let update = sink.take_latest();
        assert!(
            (update.mic_level - 0.9).abs() < 1e-6,
            "{}",
            update.mic_level
        );
        assert_eq!(update.system_level, 0.0);
        // A peak inside the throttle window still reaches the UI meter.
        sink.publish_audio(0.25, 1_010_000_000);
        let update = sink.take_latest();
        assert!(
            (update.mic_level - 0.25).abs() < 1e-6,
            "{}",
            update.mic_level
        );
        assert!(
            update.thumbnails.is_empty(),
            "thumbnail should be throttled"
        );
        // Non-finite peaks are clamped to zero instead of poisoning the meter.
        sink.publish_audio(f32::NAN, 2_000_000_000);
        assert_eq!(sink.take_latest().mic_level, 0.0);
    }

    #[test]
    fn preview_sink_publishes_live_recording_metrics_with_encoder_label() {
        let sink = PreviewSink::new();
        // Before the pipeline publishes anything the metrics are honest zeros.
        let idle = sink.take_latest().metrics;
        assert!(!idle.is_active());
        assert!(idle.encoder.is_empty());
        sink.set_encoder("VAAPI");
        sink.record_encoded_frame();
        sink.record_encoded_frame();
        assert_eq!(sink.frames_encoded(), 2);
        sink.publish_live_metrics(RecordingMetrics {
            fps: 29.5,
            bytes_written: 4_000_000,
            packets_dropped: 1,
            bitrate_bps: 5_900_000,
            encoder: "",
        });
        let metrics = sink.take_latest().metrics;
        assert!((metrics.fps - 29.5).abs() < 1e-3);
        assert_eq!(metrics.bytes_written, 4_000_000);
        assert_eq!(metrics.packets_dropped, 1);
        assert_eq!(metrics.bitrate_bps, 5_900_000);
        assert_eq!(metrics.encoder, "VAAPI");
        assert!(metrics.is_active());
    }
}
