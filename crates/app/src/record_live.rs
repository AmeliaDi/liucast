//! Real Linux local recording: Wayland portal/PipeWire video + ALSA audio,
//! VA-API H.264 + PCM through `liucast-stream` into a local MKV.

use crate::outln;
use crate::widget_runtime::{widget_for_output, widget_sources, OverlayWorker};

use std::collections::{BTreeMap, HashMap};
use std::ffi::c_int;
use std::num::NonZeroU8;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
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
use liucast_graph::realtime::{
    frame_exchange, Backend, FrameControl, FrameState, Kernel, NodeId, NodeStatus, Plan, Prepared,
    Step, TickError, Wire,
};
use liucast_graph::{
    BranchPlan, DegradeReason, FilterKind, Graph, GraphNode, NodeAvailability, NodeKind,
    NodeThumbnail, THUMBNAIL_HEIGHT, THUMBNAIL_WIDTH,
};
use liucast_media::{EncodedRecordingConfig, PacketRecorder, RecordingContainer};
use liucast_mkv::parse_mkv;
use liucast_stream::{
    Canvas, DropPolicy, MultiStream, OutputConfig, OutputStats, PacketSink, SinkError,
    TransportKind,
};
use liucast_ui_core::{RecordingMetrics, CANVAS_LANDSCAPE, CANVAS_PORTRAIT};
use liucast_video::{
    apply_chroma_key, apply_lut_frame, apply_lut_frame_with_effects, flatten_keyed_frame,
    BayerSize, ChromaKeyConfig, ColorInfo, ColorSpace, CompositeConfig, Compositor, LumaKeyConfig,
    Lut, LutSpace, NoiseConfig, PixelEffects, TransferFunction,
};

const TIMELINE_TIMEBASE_NUM: u32 = 1;
const TIMELINE_TIMEBASE_DEN: u32 = 1_000_000_000;

/// Output nodes of the `local-mkv-1min` preset that this pipeline maps to
/// concrete lanes: node 4 is the 16:9 MKV recording and node 6 is the 9:16
/// portrait canvas (modelled as the TikTok output node, recorded locally).
const GRAPH_RECORD_NODE: u64 = 4;
const GRAPH_PORTRAIT_NODE: u64 = 6;
const SIMULCAST_TWITCH_ID: u64 = 10;
const SIMULCAST_YOUTUBE_ID: u64 = 11;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum RecoveryProbe {
    #[default]
    Disabled,
    Injected,
    ObserveDeviceError,
}

impl RecoveryProbe {
    fn verify(self, switch_frame: Option<usize>, encoded_frames: usize) -> Result<(), String> {
        if self == Self::Disabled {
            return Ok(());
        }
        match switch_frame {
            None => {
                Err("GPU recovery harness did not observe a switch to the spare encoder".into())
            }
            Some(frame) if encoded_frames.saturating_sub(frame) < 2 => {
                Err("GPU recovery harness did not emit another frame after the fallback IDR".into())
            }
            Some(_) => Ok(()),
        }
    }
}

#[derive(Clone, Debug)]
struct RecordLiveOptions {
    recovery_probe: RecoveryProbe,
    simulcast: bool,
    require_simulcast_delivery: bool,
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
    v4l2_device: Option<String>,
    audio_device: Option<String>,
    device: Option<PathBuf>,
    fallback_device: Option<PathBuf>,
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
    /// Owned PROGRAM graph supplied by the UI, without an intermediate file.
    program_graph: Option<Graph>,
    /// Extra RTMPS destinations supplied by `[EMITIR]`, independent of `--simulcast`.
    emit_destinations: Vec<EmitDestination>,
    /// Isolated loopback TLS roots for the local emit proof. Production stays
    /// on system trust and never reads this field.
    #[cfg(test)]
    loopback_tls: Option<(u16, Vec<Vec<u8>>)>,
    widget_profile: Option<PathBuf>,
    widget_events: Option<PathBuf>,
    // --- Video filters (LUT / chroma-luma key / color-dither-noise) -------
    /// `--lut PATH`: `.cube` LUT applied to 4-byte frames (validated at parse).
    lut: Option<PathBuf>,
    /// `--lut-intensity N` (`0..=100`).
    lut_intensity: Option<u8>,
    /// `--lut-space-in log|rec709` (`0=LOG`, `1=REC709`).
    lut_space_in: Option<u8>,
    /// `--lut-space-out log|rec709` (`0=LOG`, `1=REC709`).
    lut_space_out: Option<u8>,
    /// `--lut-order antes|despues` (`false` = ANTES de TRAMA/RUIDO).
    lut_order_after: Option<bool>,
    /// `--lut-tetra si|no`: tetrahedral (true) vs. trilinear interpolation.
    lut_tetrahedral: Option<bool>,
    /// `--chroma-key green|blue|#RRGGBB`: enables the chroma key stage.
    chroma_key: Option<ChromaKeyConfig>,
    key_similarity: Option<u8>,
    key_smoothness: Option<u8>,
    key_spill: Option<u8>,
    key_luma_preserve: Option<u8>,
    key_clip_black: Option<u8>,
    key_clip_white: Option<u8>,
    key_mask_view: Option<bool>,
    /// `--luma-key si|no`: adds the luma key stage to the chroma key.
    luma_key: Option<bool>,
    luma_threshold: Option<u8>,
    // --- Color / dither / noise --------------------------------------------
    /// `--transfer sdr|pq|hlg`.
    transfer: Option<TransferFunction>,
    /// `--colorspace bt709|bt2020` (`0=BT.709`, `1=BT.2020`).
    colorspace: Option<u8>,
    /// `--range limitado|completo` (`0=limitado`, `1=completo`).
    range: Option<u8>,
    /// `--dither si|no`: ordered Bayer dither in the RGB->NV12 conversion.
    dither: Option<bool>,
    /// `--noise si|no`: subtle noise in the RGB->NV12 conversion.
    noise: Option<bool>,
    /// `--bayer 4x4|8x8` (`0=4x4`, `1=8x8`).
    bayer: Option<u8>,
}

impl Default for RecordLiveOptions {
    fn default() -> Self {
        Self {
            recovery_probe: RecoveryProbe::Disabled,
            simulcast: false,
            require_simulcast_delivery: false,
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
            v4l2_device: None,
            audio_device: None,
            device: None,
            fallback_device: None,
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
            program_graph: None,
            emit_destinations: Vec::new(),
            #[cfg(test)]
            loopback_tls: None,
            widget_profile: None,
            widget_events: None,
            lut: None,
            lut_intensity: None,
            lut_space_in: None,
            lut_space_out: None,
            lut_order_after: None,
            lut_tetrahedral: None,
            chroma_key: None,
            key_similarity: None,
            key_smoothness: None,
            key_spill: None,
            key_luma_preserve: None,
            key_clip_black: None,
            key_clip_white: None,
            key_mask_view: None,
            luma_key: None,
            luma_threshold: None,
            transfer: None,
            colorspace: None,
            range: None,
            dither: None,
            noise: None,
            bayer: None,
        }
    }
}

fn parse_record_live_options(arguments: &[String]) -> Result<RecordLiveOptions, String> {
    let mut options = RecordLiveOptions::default();
    let mut index = 0;
    while index < arguments.len() {
        let option = arguments[index].as_str();
        if option == "--simulcast" {
            options.simulcast = true;
            index += 1;
            continue;
        }
        if option == "--require-simulcast-delivery" {
            options.require_simulcast_delivery = true;
            index += 1;
            continue;
        }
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
                    "auto" | "portal" | "pipewire" | "drm" | "synthetic" | "v4l2"
                ) {
                    return Err(
                        "--video-source must be auto, portal, pipewire, drm, synthetic or v4l2"
                            .into(),
                    );
                }
                options.video_source = value.clone();
            }
            "--v4l2-device" => options.v4l2_device = Some(value.clone()),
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
            "--fallback-device" => options.fallback_device = Some(PathBuf::from(value)),
            "--widgets" => options.widget_profile = Some(PathBuf::from(value)),
            "--widget-events" => options.widget_events = Some(PathBuf::from(value)),
            "--lut" => {
                let path = PathBuf::from(value);
                liucast_video::lut::read_cube(&path)
                    .map_err(|error| format!("--lut {}: {error}", path.display()))?;
                options.lut = Some(path);
            }
            "--lut-intensity" => {
                let intensity: u8 = parse_number(value, option)?;
                if intensity > 100 {
                    return Err("--lut-intensity must be between 0 and 100".into());
                }
                options.lut_intensity = Some(intensity);
            }
            "--lut-space-in" => options.lut_space_in = Some(parse_lut_space(value, option)?),
            "--lut-space-out" => options.lut_space_out = Some(parse_lut_space(value, option)?),
            "--lut-order" => {
                options.lut_order_after = Some(match value.as_str() {
                    "antes" => false,
                    "despues" | "después" => true,
                    _ => return Err("--lut-order must be antes or despues".into()),
                });
            }
            "--lut-tetra" => options.lut_tetrahedral = Some(parse_si_no(value, option)?),
            "--chroma-key" => {
                let config = match value.as_str() {
                    "green" | "verde" => ChromaKeyConfig::green(),
                    "blue" | "azul" => ChromaKeyConfig::blue(),
                    other => {
                        let color = ChromaKeyConfig::parse_hex_color(other).ok_or_else(|| {
                            "--chroma-key must be green, blue or #RRGGBB".to_string()
                        })?;
                        ChromaKeyConfig {
                            key_color: color,
                            ..Default::default()
                        }
                    }
                };
                options.chroma_key = Some(config);
            }
            "--key-similarity" => options.key_similarity = Some(parse_percent(value, option)?),
            "--key-smoothness" => options.key_smoothness = Some(parse_percent(value, option)?),
            "--key-spill" => options.key_spill = Some(parse_percent(value, option)?),
            "--key-luma-preserve" => {
                options.key_luma_preserve = Some(parse_percent(value, option)?)
            }
            "--key-clip-black" => options.key_clip_black = Some(parse_number(value, option)?),
            "--key-clip-white" => options.key_clip_white = Some(parse_number(value, option)?),
            "--key-mask-view" => options.key_mask_view = Some(parse_si_no(value, option)?),
            "--luma-key" => options.luma_key = Some(parse_si_no(value, option)?),
            "--luma-threshold" => options.luma_threshold = Some(parse_percent(value, option)?),
            "--transfer" => {
                options.transfer = Some(match value.as_str() {
                    "sdr" | "SDR" => TransferFunction::Sdr,
                    "pq" | "PQ" => TransferFunction::Pq,
                    "hlg" | "HLG" => TransferFunction::Hlg,
                    _ => return Err("--transfer must be sdr, pq or hlg".into()),
                });
            }
            "--colorspace" => {
                options.colorspace = Some(match value.as_str() {
                    "bt709" | "BT709" | "BT.709" => 0,
                    "bt2020" | "BT2020" | "BT.2020" => 1,
                    _ => return Err("--colorspace must be bt709 or bt2020".into()),
                });
            }
            "--range" => {
                options.range = Some(match value.as_str() {
                    "limitado" | "limited" => 0,
                    "completo" | "full" => 1,
                    _ => return Err("--range must be limitado or completo".into()),
                });
            }
            "--dither" => options.dither = Some(parse_si_no(value, option)?),
            "--noise" => options.noise = Some(parse_si_no(value, option)?),
            "--bayer" => {
                options.bayer = Some(match value.as_str() {
                    "4x4" => 0,
                    "8x8" => 1,
                    _ => return Err("--bayer must be 4x4 or 8x8".into()),
                });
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
    if options.require_simulcast_delivery && !options.simulcast {
        return Err("--require-simulcast-delivery requires --simulcast".into());
    }
    if options.simulcast
        && (options.audio_codec != AudioCodec::AacLc || options.video_source == "synthetic")
    {
        return Err("--simulcast requires real video capture and AAC-LC audio".into());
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
    if let (Some(black), Some(white)) = (options.key_clip_black, options.key_clip_white) {
        if white <= black {
            return Err("--key-clip-white must be greater than --key-clip-black".into());
        }
    }
    Ok(options)
}

fn parse_si_no(value: &str, option: &str) -> Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "si" | "sí" | "1" | "true" | "on" => Ok(true),
        "no" | "0" | "false" | "off" => Ok(false),
        _ => Err(format!("invalid value for {option}: {value} (use si|no)")),
    }
}

fn parse_percent(value: &str, option: &str) -> Result<u8, String> {
    let percent: u8 = parse_number(value, option)?;
    if percent > 100 {
        return Err(format!("{option} must be between 0 and 100"));
    }
    Ok(percent)
}

fn parse_lut_space(value: &str, option: &str) -> Result<u8, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "log" => Ok(0),
        "rec709" | "rec.709" => Ok(1),
        _ => Err(format!("{option} must be log or rec709")),
    }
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
        "v4l2" => find_live(CaptureBackendKind::V4l2)
            .map(|info| info.kind)
            .ok_or_else(|| "V4L2 capture is not live".into()),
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

#[derive(Clone)]
enum PacketDispatch {
    Queued(mpsc::SyncSender<EncodedPacket>),
    #[cfg(test)]
    Direct(Arc<Mutex<MultiStream>>),
}

impl PacketDispatch {
    fn start(
        stream: &Arc<Mutex<MultiStream>>,
        capacity: usize,
    ) -> Result<(Self, JoinHandle<Result<(), String>>), String> {
        let (tx, rx) = mpsc::sync_channel::<EncodedPacket>(capacity);
        let stream = Arc::clone(stream);
        let join = thread::Builder::new()
            .name("liucast-packet-dispatch".into())
            .spawn(move || {
                while let Ok(packet) = rx.recv() {
                    broadcast(&stream, &packet)?;
                }
                Ok(())
            })
            .map_err(|error| format!("spawn packet dispatch: {error}"))?;
        Ok((Self::Queued(tx), join))
    }

    fn send(&self, packet: EncodedPacket) -> Result<(), String> {
        match self {
            Self::Queued(tx) => tx.try_send(packet).map_err(|error| match error {
                mpsc::TrySendError::Full(_) => {
                    "packet dispatch full; cannot preserve MKV continuity".into()
                }
                mpsc::TrySendError::Disconnected(_) => "packet dispatch stopped".into(),
            }),
            #[cfg(test)]
            Self::Direct(stream) => broadcast(stream, &packet),
        }
    }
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

/// Resolution of the downscaled frames published to the UI monitors. Uses
/// area-averaging (box filter) for high-quality downscale; the renderer
/// upscales with bilinear interpolation into the monitor rectangle.
const PREVIEW_LANDSCAPE_WIDTH: u32 = 640;
const PREVIEW_LANDSCAPE_HEIGHT: u32 = 360;
const PREVIEW_PORTRAIT_WIDTH: u32 = 360;
const PREVIEW_PORTRAIT_HEIGHT: u32 = 640;
/// Minimum interval between two preview frames per canvas (100 ms / 10 Hz).
const PREVIEW_INTERVAL_NS: u64 = 100_000_000;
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
    pub health: liucast_ui_core::PreviewHealth,
    pub widget_thumbnails: Arc<BTreeMap<u64, NodeThumbnail>>,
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
// TODO(opt-hw): the box-averaging downscale is scalar; replace with a SIMD
// reduction kernel or a DMA-BUF/VA-API surface import so the capture thread
// never touches preview pixels on the CPU.
pub(crate) struct PreviewSink {
    preview_saturated: AtomicBool,
    preview_stalled: AtomicBool,
    filters_bypassed: AtomicBool,
    widgets_degraded: AtomicBool,
    widget_thumbnails: Mutex<Arc<BTreeMap<u64, NodeThumbnail>>>,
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
    audio_mix_bits: AtomicU64,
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
            preview_saturated: AtomicBool::new(false),
            preview_stalled: AtomicBool::new(false),
            filters_bypassed: AtomicBool::new(false),
            widgets_degraded: AtomicBool::new(false),
            widget_thumbnails: Mutex::default(),
            landscape: Mutex::new(PreviewSlot::new()),
            portrait: Mutex::new(PreviewSlot::new()),
            thumbnails: Mutex::new(BTreeMap::new()),
            thumb_seq: AtomicU64::new(0),
            thumbs_dirty: AtomicBool::new(false),
            audio_last_ns: AtomicU64::new(0),
            mic_peak_bits: AtomicU32::new(0),
            system_peak_bits: AtomicU32::new(0),
            audio_mix_bits: AtomicU64::new(
                (u64::from(1.0_f32.to_bits()) << 32) | u64::from(1.0_f32.to_bits()),
            ),
            frames_encoded: AtomicU64::new(0),
            live_metrics: Mutex::new(RecordingMetrics::default()),
            encoder: std::sync::OnceLock::new(),
        }
    }

    pub(crate) fn set_audio_mix(&self, mic: f32, master: f32) -> Result<(), String> {
        if !mic.is_finite() || !master.is_finite() || mic < 0.0 || mic > 4.0 || master < 0.0 {
            return Err("invalid microphone/master gain".into());
        }
        self.audio_mix_bits.store(
            (u64::from(mic.to_bits()) << 32) | u64::from(master.to_bits()),
            Ordering::Relaxed,
        );
        Ok(())
    }

    pub(crate) fn audio_mix(&self) -> (f32, f32) {
        let bits = self.audio_mix_bits.load(Ordering::Relaxed);
        (
            f32::from_bits((bits >> 32) as u32),
            f32::from_bits(bits as u32),
        )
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
        if let Ok(mut guard) = self.live_metrics.try_lock() {
            *guard = metrics;
        }
    }

    /// Publishes the last captured/composed frame for `canvas`. Never blocks
    /// the recording workers: an occupied or poisoned slot skips the preview.
    pub(crate) fn publish_frame(&self, canvas: u64, frame: &RawVideoFrame, now_ns: u64) {
        if self.publish_monitor(canvas, frame, now_ns) && canvas == CANVAS_LANDSCAPE {
            self.store_thumbnail(PREVIEW_SCREEN_NODE, frame);
        }
    }

    fn publish_monitor(&self, canvas: u64, frame: &RawVideoFrame, now_ns: u64) -> bool {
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
            _ => return false,
        };
        match slot.try_lock() {
            Ok(mut guard) => {
                let overwritten = guard.pending;
                let published = guard.publish(target_width, target_height, frame, now_ns);
                if overwritten && published {
                    self.preview_saturated.store(true, Ordering::Relaxed);
                }
                published
            }
            Err(_) => {
                self.preview_saturated.store(true, Ordering::Relaxed);
                false
            }
        }
    }

    fn store_thumbnail(&self, node: u64, frame: &RawVideoFrame) {
        let Ok(mut guard) = self.thumbnails.try_lock() else {
            self.preview_saturated.store(true, Ordering::Relaxed);
            return;
        };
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
        guard.insert(node, thumbnail);
        self.thumbs_dirty.store(true, Ordering::Release);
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
        if let Ok(mut guard) = self.thumbnails.try_lock() {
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
            health: liucast_ui_core::PreviewHealth {
                saturated: self.preview_saturated.swap(false, Ordering::Relaxed),
                stalled: self.preview_stalled.load(Ordering::Relaxed),
                filters_bypassed: self.filters_bypassed.load(Ordering::Relaxed),
                widgets_degraded: self.widgets_degraded.load(Ordering::Relaxed),
            },
            widget_thumbnails: Arc::clone(
                &self
                    .widget_thumbnails
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            ),
            frames,
            thumbnails,
            mic_level,
            system_level,
            metrics,
        }
    }
}

/// Area-average (box filter) downscale into `0x00RRGGBB` pixels. For each
/// destination pixel the source coverage rectangle is averaged, yielding sharp
/// results without the aliasing of nearest-neighbour. Returns false and leaves
/// `out` untouched when the frame is malformed or its layout is unsupported.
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
        PixelFormat::Rgba8 | PixelFormat::Bgra8 | PixelFormat::Bgrx8 | PixelFormat::Rgbx8 => {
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
            let bgra = frame.format.is_blue_first();
            out.clear();
            out.resize(dst_w * dst_h, 0);
            for dy in 0..dst_h {
                let sy0 = dy * src_h / dst_h;
                let sy1 = ((dy + 1) * src_h / dst_h).max(sy0 + 1).min(src_h);
                for dx in 0..dst_w {
                    let sx0 = dx * src_w / dst_w;
                    let sx1 = ((dx + 1) * src_w / dst_w).max(sx0 + 1).min(src_w);
                    let mut r_sum: u64 = 0;
                    let mut g_sum: u64 = 0;
                    let mut b_sum: u64 = 0;
                    let mut count: u64 = 0;
                    for sy in sy0..sy1 {
                        let row = sy * stride;
                        for sx in sx0..sx1 {
                            let offset = row + sx * 4;
                            if bgra {
                                b_sum += u64::from(frame.data[offset]);
                                g_sum += u64::from(frame.data[offset + 1]);
                                r_sum += u64::from(frame.data[offset + 2]);
                            } else {
                                r_sum += u64::from(frame.data[offset]);
                                g_sum += u64::from(frame.data[offset + 1]);
                                b_sum += u64::from(frame.data[offset + 2]);
                            }
                            count += 1;
                        }
                    }
                    let inv = if count > 0 { count } else { 1 };
                    out[dy * dst_w + dx] =
                        (((r_sum / inv) << 16) | ((g_sum / inv) << 8) | (b_sum / inv)) as u32;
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
                let sy0 = dy * src_h / dst_h;
                let sy1 = ((dy + 1) * src_h / dst_h).max(sy0 + 1).min(src_h);
                for dx in 0..dst_w {
                    let sx0 = dx * src_w / dst_w;
                    let sx1 = ((dx + 1) * src_w / dst_w).max(sx0 + 1).min(src_w);
                    let mut r_sum: u64 = 0;
                    let mut g_sum: u64 = 0;
                    let mut b_sum: u64 = 0;
                    let mut count: u64 = 0;
                    for sy in sy0..sy1 {
                        let y_row = sy * stride;
                        let uv_row = y_plane + (sy / 2) * stride;
                        for sx in sx0..sx1 {
                            let luma = frame.data[y_row + sx];
                            let uv = uv_row + (sx / 2) * 2;
                            let [red, green, blue] =
                                coefficients.yuv_to_rgb(luma, frame.data[uv], frame.data[uv + 1]);
                            r_sum += u64::from(red);
                            g_sum += u64::from(green);
                            b_sum += u64::from(blue);
                            count += 1;
                        }
                    }
                    let inv = if count > 0 { count } else { 1 };
                    out[dy * dst_w + dx] =
                        (((r_sum / inv) << 16) | ((g_sum / inv) << 8) | (b_sum / inv)) as u32;
                }
            }
        }
        PixelFormat::Yuv420p => {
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
                let sy0 = dy * src_h / dst_h;
                let sy1 = ((dy + 1) * src_h / dst_h).max(sy0 + 1).min(src_h);
                for dx in 0..dst_w {
                    let sx0 = dx * src_w / dst_w;
                    let sx1 = ((dx + 1) * src_w / dst_w).max(sx0 + 1).min(src_w);
                    let mut r_sum: u64 = 0;
                    let mut g_sum: u64 = 0;
                    let mut b_sum: u64 = 0;
                    let mut count: u64 = 0;
                    for sy in sy0..sy1 {
                        let y_row = sy * stride;
                        let chroma_row = (sy / 2) * chroma_stride;
                        for sx in sx0..sx1 {
                            let luma = frame.data[y_row + sx];
                            let chroma_x = sx / 2;
                            let [red, green, blue] = coefficients.yuv_to_rgb(
                                luma,
                                frame.data[u_plane + chroma_row + chroma_x],
                                frame.data[v_plane + chroma_row + chroma_x],
                            );
                            r_sum += u64::from(red);
                            g_sum += u64::from(green);
                            b_sum += u64::from(blue);
                            count += 1;
                        }
                    }
                    let inv = if count > 0 { count } else { 1 };
                    out[dy * dst_w + dx] =
                        (((r_sum / inv) << 16) | ((g_sum / inv) << 8) | (b_sum / inv)) as u32;
                }
            }
        }
        PixelFormat::P010 => {
            let Some(row_bytes) = src_w.checked_mul(2) else {
                return false;
            };
            if stride < row_bytes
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
            let Some(needed) = y_plane.checked_add(y_plane / 2) else {
                return false;
            };
            if frame.data.len() < needed {
                return false;
            }
            let coefficients = ColorSpace::BT709_LIMITED.coefficients();
            out.clear();
            out.resize(dst_w * dst_h, 0);
            for dy in 0..dst_h {
                let sy0 = dy * src_h / dst_h;
                let sy1 = ((dy + 1) * src_h / dst_h).max(sy0 + 1).min(src_h);
                for dx in 0..dst_w {
                    let sx0 = dx * src_w / dst_w;
                    let sx1 = ((dx + 1) * src_w / dst_w).max(sx0 + 1).min(src_w);
                    let mut r_sum: u64 = 0;
                    let mut g_sum: u64 = 0;
                    let mut b_sum: u64 = 0;
                    let mut count: u64 = 0;
                    for sy in sy0..sy1 {
                        let y_row = sy * stride;
                        let uv_row = y_plane + (sy / 2) * stride;
                        for sx in sx0..sx1 {
                            let luma_offset = y_row + sx * 2;
                            let luma = frame.data[luma_offset + 1];
                            let uv = uv_row + (sx / 2) * 4;
                            let [red, green, blue] = coefficients.yuv_to_rgb(
                                luma,
                                frame.data[uv + 1],
                                frame.data[uv + 3],
                            );
                            r_sum += u64::from(red);
                            g_sum += u64::from(green);
                            b_sum += u64::from(blue);
                            count += 1;
                        }
                    }
                    let inv = if count > 0 { count } else { 1 };
                    out[dy * dst_w + dx] =
                        (((r_sum / inv) << 16) | ((g_sum / inv) << 8) | (b_sum / inv)) as u32;
                }
            }
        }
    }
    true
}

#[derive(Clone)]
struct WorkerShared {
    stream: PacketDispatch,
    portrait_stream: Option<PacketDispatch>,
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
        record_portrait_error(&self.portrait_error, message.into());
    }
}

fn record_portrait_error(slot: &Mutex<Option<String>>, message: String) {
    if let Ok(mut slot) = slot.try_lock() {
        if slot.is_none() {
            liucast_log::error!("app::record_live", "9:16 lane degraded: {message}");
            *slot = Some(message);
        }
    }
}

/// Audio packets are shared by both MKV recorders (track 2), so every audio
/// packet is broadcast to the landscape stream and, when enabled, to the
/// portrait stream.
fn broadcast_all(shared: &WorkerShared, packet: EncodedPacket) -> Result<(), String> {
    if let Some(stream) = &shared.portrait_stream {
        if let Err(error) = stream.send(packet.clone()) {
            // The 9:16 lane is optional: a slow or failed portrait sink must
            // never stop the 16:9 recording.
            shared.portrait_error(format!("portrait audio broadcast: {error}"));
        }
    }
    shared.stream.send(packet)
}

/// Compiles the `local-mkv-1min` preset with the CLI `--bypass-node`,
/// `--mute-node` and `--solo-node` flags applied. Availability is an oracle
/// `Live` because the portrait lane writes a local MKV: the TikTok node models
/// that 9:16 lane even though live TikTok ingest is contract-only.
fn pipeline_graph(options: &RecordLiveOptions) -> Result<Graph, String> {
    let mut graph = match (&options.program_graph, &options.graph) {
        (Some(graph), _) => graph.clone(),
        (None, Some(path)) => {
            let text = std::fs::read_to_string(path)
                .map_err(|error| format!("--graph {}: {error}", path.display()))?;
            Graph::from_lcg(&text)
                .map_err(|error| format!("--graph {}: {error}", path.display()))?
        }
        (None, None) => Graph::preset_local_mkv_1min(),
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
    graph: Graph,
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
        graph,
    })
}

/// One active LUT stage: parsed table plus the grading controls.
#[derive(Clone, Debug)]
struct LutStage {
    lut: Lut,
    intensity: u8,
    space_in: LutSpace,
    space_out: LutSpace,
    tetrahedral: bool,
}

/// Video filter chain compiled from the CLI flags and the active graph nodes
/// (`Filter(Lut)`, `Filter(ChromaKey)`, `Filter(ColorDitherNoise)`).
///
/// Precedence is CLI flag > node parameter > default. LUT and chroma/luma key
/// run on packed 4-byte frames; ordered Bayer dither and subtle noise are fused
/// into the RGB->NV12 conversion (`EncoderSettings::effects`) so no extra
/// full-frame pass is paid. `--lut-order despues` is honored literally: the
/// effects plane runs on the RGB frame before the LUT and the encoder's fused
/// effects are disabled for that session; `antes` keeps effects fused.
#[derive(Clone, Debug)]
struct FilterChain {
    lut_rejected: bool,
    runtime_lut_bypassed: bool,
    runtime_key_bypassed: bool,
    plan: Option<Prepared<(), FilterFailure>>,
    lut: Option<LutStage>,
    key: Option<ChromaKeyConfig>,
    key_node: Option<u64>,
    lut_node: Option<u64>,
    effects: PixelEffects,
    lut_order_after: bool,
    color_info: ColorInfo,
    /// False when the capture delivers a planar format (NV12/P010/YUV420p):
    /// LUT and key need 4-byte frames, so the chain degrades cleanly and the
    /// fused effects stay on the conversion path.
    rgb_filters_supported: bool,
    warned_non_4byte: bool,
}

type FilterTap<'a> = &'a dyn Fn(Kernel, &RawVideoFrame);

#[derive(Clone, Copy, Debug)]
enum FilterFailure {
    MissingKey,
    MissingLut,
    KeyFrame,
    LutFrame,
    UnexpectedKernel,
}

struct LiveFilterBackend<'a> {
    frame: &'a mut RawVideoFrame,
    key: Option<&'a ChromaKeyConfig>,
    lut: Option<&'a LutStage>,
    effects: PixelEffects,
    lut_order_after: bool,
    tap: Option<FilterTap<'a>>,
}

impl Backend<(), FilterFailure> for LiveFilterBackend<'_> {
    fn evaluate(
        &mut self,
        _pts_ns: u64,
        step: &Step,
        _upstream: &[Option<()>],
    ) -> Result<Option<()>, FilterFailure> {
        if step.kernel == Kernel::VideoSource {
            return Ok(Some(()));
        }
        match step.kernel {
            Kernel::KeyAlpha => {
                let key = self.key.ok_or(FilterFailure::MissingKey)?;
                apply_chroma_key(self.frame, key).map_err(|_| FilterFailure::KeyFrame)?;
            }
            Kernel::Lut1d | Kernel::Lut3d => {
                let stage = self.lut.ok_or(FilterFailure::MissingLut)?;
                if self.lut_order_after {
                    apply_lut_frame_with_effects(
                        self.frame,
                        &stage.lut,
                        stage.intensity,
                        stage.space_in,
                        stage.space_out,
                        stage.tetrahedral,
                        self.effects,
                        true,
                    )
                } else {
                    apply_lut_frame(
                        self.frame,
                        &stage.lut,
                        stage.intensity,
                        stage.space_in,
                        stage.space_out,
                        stage.tetrahedral,
                    )
                }
                .map_err(|_| FilterFailure::LutFrame)?;
            }
            _ => return Err(FilterFailure::UnexpectedKernel),
        }
        if let Some(tap) = self.tap {
            tap(step.kernel, self.frame);
        }
        Ok(Some(()))
    }
}

fn compile_live_chain(kernels: impl IntoIterator<Item = Kernel>) -> Result<Plan, String> {
    let id = |local| NodeId {
        scene: Vec::new(),
        local,
    };
    let mut nodes = BTreeMap::new();
    let mut wires = Vec::new();
    for (index, kernel) in kernels.into_iter().enumerate() {
        let local = index as u64;
        nodes.insert(id(local), kernel);
        if local > 0 {
            wires.push(Wire {
                from: id(local - 1),
                to: id(local),
                port: 0,
            });
        }
    }
    Plan::compile(&nodes, &wires).map_err(|error| format!("plan DAG: {error:?}"))
}

fn compile_live_filters(
    key: bool,
    lut: Option<&LutStage>,
    lut_first: bool,
) -> Result<Option<Plan>, String> {
    if !key && lut.is_none() {
        return Ok(None);
    }
    let lut_kernel = lut.map(|stage| {
        if stage.lut.is_3d() {
            Kernel::Lut3d
        } else {
            Kernel::Lut1d
        }
    });
    let key_kernel = key.then_some(Kernel::KeyAlpha);
    let stages = if lut_first {
        [lut_kernel, key_kernel]
    } else {
        [key_kernel, lut_kernel]
    };
    compile_live_chain(std::iter::once(Kernel::VideoSource).chain(stages.into_iter().flatten()))
        .map(Some)
}

fn node_bool(node: &GraphNode, key: &str, default: bool) -> bool {
    match node.param(key) {
        Some(value) => matches!(value.trim(), "true" | "1" | "on" | "ON" | "si" | "sí"),
        None => default,
    }
}

fn node_u8(node: &GraphNode, key: &str, default: u8) -> u8 {
    node.param(key)
        .and_then(|value| value.trim().parse::<u8>().ok())
        .unwrap_or(default)
}

fn color_space_from(colorspace: u8, range: u8) -> ColorSpace {
    match (colorspace, range) {
        (0, 0) => ColorSpace::BT709_LIMITED,
        (0, _) => ColorSpace::BT709_FULL,
        (1, 0) => ColorSpace::BT2020_LIMITED,
        _ => ColorSpace::BT2020_FULL,
    }
}

fn transfer_from(index: u8) -> TransferFunction {
    match index {
        1 => TransferFunction::Pq,
        2 => TransferFunction::Hlg,
        _ => TransferFunction::Sdr,
    }
}

impl FilterChain {
    fn build(
        options: &RecordLiveOptions,
        graph: &Graph,
        active: &[u64],
        rgb_filters_supported: bool,
    ) -> Result<Self, String> {
        Self::build_with_order(options, graph, active, rgb_filters_supported, false)
    }

    fn build_with_order(
        options: &RecordLiveOptions,
        graph: &Graph,
        active: &[u64],
        rgb_filters_supported: bool,
        follow_wires: bool,
    ) -> Result<Self, String> {
        use liucast_blood::RgbStage;
        let kinds: Vec<_> = active
            .iter()
            .map(|id| match graph.node(*id).map(|node| node.kind) {
                Some(NodeKind::Filter(FilterKind::Lut)) => RgbStage::Lut,
                Some(NodeKind::Filter(FilterKind::ChromaKey)) => RgbStage::Key,
                Some(NodeKind::Filter(FilterKind::ColorDitherNoise)) => RgbStage::Color,
                _ => RgbStage::Other,
            })
            .collect();
        let selected = liucast_blood::dag_rgb_stages(&kinds)
            .map_err(|error| format!("etapas RGB del DAG: {error:?}"))?;
        let stage_node = |slot: Option<usize>| slot.and_then(|slot| graph.node(active[slot]));
        let (lut_node, key_node, color_node) = (
            stage_node(selected.lut),
            stage_node(selected.key),
            stage_node(selected.color),
        );

        // --- LUT ---------------------------------------------------------
        let lut_path = match &options.lut {
            Some(path) => Some(path.clone()),
            None => lut_node
                .and_then(|node| node.param("lut_file"))
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(PathBuf::from),
        };
        let mut lut_rejected = false;
        let lut = if let Some(path) = lut_path {
            let lut = match liucast_video::lut::read_cube(&path) {
                Ok(lut) => Some(lut),
                Err(error) if options.lut.is_some() => {
                    return Err(format!("lut {}: {error}", path.display()))
                }
                Err(error) => {
                    lut_rejected = true;
                    liucast_log::warn!(
                        "app::record_live",
                        "LUT omitida ({}): {error}",
                        path.display()
                    );
                    None
                }
            };
            let intensity = options
                .lut_intensity
                .unwrap_or_else(|| lut_node.map_or(100, |node| node_u8(node, "lut_intensity", 100)))
                .min(100);
            let space_in =
                LutSpace::from_index(options.lut_space_in.unwrap_or_else(|| {
                    lut_node.map_or(1, |node| node_u8(node, "lut_space_in", 1))
                }));
            let space_out =
                LutSpace::from_index(options.lut_space_out.unwrap_or_else(|| {
                    lut_node.map_or(1, |node| node_u8(node, "lut_space_out", 1))
                }));
            let tetrahedral = options.lut_tetrahedral.unwrap_or_else(|| {
                lut_node.is_none_or(|node| node_bool(node, "lut_tetrahedral", true))
            });
            lut.map(|lut| {
                (
                    path,
                    LutStage {
                        lut,
                        intensity,
                        space_in,
                        space_out,
                        tetrahedral,
                    },
                )
            })
        } else {
            None
        };
        let lut_order_after = options
            .lut_order_after
            .unwrap_or_else(|| lut_node.is_some_and(|node| node_u8(node, "lut_order", 0) == 1));

        // --- Chroma / luma key --------------------------------------------
        let mut key = match &options.chroma_key {
            Some(config) => Some(config.clone()),
            None => key_node.map(|node| {
                let key_color = node
                    .param("key_color")
                    .and_then(ChromaKeyConfig::parse_hex_color)
                    .unwrap_or([0, 177, 64]);
                ChromaKeyConfig {
                    key_color,
                    similarity: node_u8(node, "key_similarity", 40),
                    smoothness: node_u8(node, "key_smoothness", 20),
                    spill_suppression: node_u8(node, "key_spill", 80),
                    despill_luma_preserve: node_u8(node, "key_luma_preserve", 50),
                    clip_black: node_u8(node, "key_clip_black", 0),
                    clip_white: node_u8(node, "key_clip_white", 255),
                    mask_view: node_bool(node, "key_mask_view", false),
                    luma_key: None,
                    garbage_matte: None,
                }
            }),
        };
        if let Some(config) = key.as_mut() {
            if let Some(value) = options.key_similarity {
                config.similarity = value;
            }
            if let Some(value) = options.key_smoothness {
                config.smoothness = value;
            }
            if let Some(value) = options.key_spill {
                config.spill_suppression = value;
            }
            if let Some(value) = options.key_luma_preserve {
                config.despill_luma_preserve = value;
            }
            if let Some(value) = options.key_clip_black {
                config.clip_black = value;
            }
            if let Some(value) = options.key_clip_white {
                config.clip_white = value;
            }
            if let Some(value) = options.key_mask_view {
                config.mask_view = value;
            }
            if config.clip_white <= config.clip_black {
                config.clip_white = config.clip_black.saturating_add(1);
            }
            let luma_enabled = options
                .luma_key
                .unwrap_or_else(|| key_node.is_some_and(|node| node_bool(node, "luma_key", false)));
            if luma_enabled {
                let threshold = options.luma_threshold.unwrap_or_else(|| {
                    key_node.map_or(30, |node| node_u8(node, "luma_threshold", 30))
                });
                let low = (u16::from(threshold.min(100)) * 255 / 100) as u8;
                let high = (u16::from(low) + 40).min(255) as u8;
                config.luma_key = Some(LumaKeyConfig {
                    threshold_lo: low,
                    threshold_hi: high.max(low.saturating_add(1)),
                    invert: false,
                });
            } else {
                config.luma_key = None;
            }
        }

        // --- Color space / transfer ---------------------------------------
        let colorspace = options
            .colorspace
            .unwrap_or_else(|| color_node.map_or(0, |node| node_u8(node, "colorspace", 0)));
        let range = options
            .range
            .unwrap_or_else(|| color_node.map_or(0, |node| node_u8(node, "range", 0)));
        let transfer = options.transfer.unwrap_or_else(|| {
            transfer_from(color_node.map_or(0, |node| node_u8(node, "transfer", 0)))
        });
        let color_info =
            ColorInfo::new(color_space_from(colorspace, range)).with_transfer(transfer);

        // --- Dither / noise (fused into RGB->NV12, opt-in via flags/params) -
        // An active ColorDitherNoise node means the preset's "COLOR/TRAMA"
        // filter was not bypassed, so it defaults dither+noise ON (matching
        // `NodeParams::default()`); explicit CLI flags and the UI chrome
        // toggles override it.
        let bayer_index = options
            .bayer
            .unwrap_or_else(|| color_node.map_or(0, |node| node_u8(node, "bayer", 0)));
        let dither_enabled = options.dither.unwrap_or_else(|| {
            color_node
                .is_some_and(|node| node_bool(node, "dither", options.program_graph.is_none()))
        });
        let noise_enabled = options.noise.unwrap_or_else(|| {
            color_node.is_some_and(|node| node_bool(node, "noise", options.program_graph.is_none()))
        });
        let mut effects = PixelEffects::NONE;
        if dither_enabled {
            effects.dither = Some(if bayer_index == 1 {
                BayerSize::S8
            } else {
                BayerSize::S4
            });
        }
        if noise_enabled {
            effects.noise = NoiseConfig {
                enabled: true,
                ..NoiseConfig::default()
            };
        }

        let lut = lut.map(|(_, stage)| stage);
        let lut_first = follow_wires && selected.lut_first;
        let plan = if rgb_filters_supported {
            compile_live_filters(key.is_some(), lut.as_ref(), lut_first)?
        } else {
            None
        };
        let chain = Self {
            lut_rejected,
            runtime_lut_bypassed: false,
            runtime_key_bypassed: false,
            plan: plan.map(Prepared::new),
            lut,
            key,
            key_node: key_node.map(|node| node.id),
            lut_node: lut_node.map(|node| node.id),
            effects,
            lut_order_after,
            color_info,
            rgb_filters_supported,
            warned_non_4byte: false,
        };
        if chain.is_active() {
            liucast_log::info!(
                "app::record_live",
                "filtros: color={:?}/{:?} lut={} key={} luma={} dither={:?} noise={} orden={} rgb_ok={}",
                chain.color_info.space,
                chain.color_info.transfer,
                chain.lut.is_some(),
                chain.key.is_some(),
                chain.key.as_ref().is_some_and(|key| key.luma_key.is_some()),
                chain.effects.dither,
                chain.effects.noise.enabled,
                if chain.lut_order_after { "DESPUES" } else { "ANTES" },
                chain.rgb_filters_supported
            );
        }
        Ok(chain)
    }

    fn is_active(&self) -> bool {
        self.key.is_some() || self.lut.is_some() || self.effects != PixelEffects::NONE
    }

    fn filter_tap<'a>(&self, sink: &'a PreviewSink) -> impl Fn(Kernel, &RawVideoFrame) + use<'a> {
        let (key, lut) = (self.key_node, self.lut_node);
        move |kernel, frame| {
            let node = match kernel {
                Kernel::KeyAlpha => key,
                Kernel::Lut1d | Kernel::Lut3d => lut,
                _ => None,
            };
            if let Some(node) = node {
                sink.store_thumbnail(node, frame);
            }
        }
    }

    fn degraded(&self, frame: &RawVideoFrame) -> bool {
        self.lut_rejected
            || self.runtime_lut_bypassed
            || self.runtime_key_bypassed
            || (!frame.format.is_4byte() && (self.lut.is_some() || self.key.is_some()))
    }

    /// True when the key stage produced straight alpha that must be flattened
    /// onto an opaque background before NV12 conversion (not in mask view).
    fn key_active(&self) -> bool {
        !self.runtime_key_bypassed && self.key.as_ref().is_some_and(|key| !key.mask_view)
    }

    /// Effects handed to the encoder's RGB->NV12 conversion. Disabled when the
    /// requested order is `DESPUES`: the plane effects already ran on RGB
    /// before the LUT in [`Self::apply`].
    fn encoder_effects(&self) -> PixelEffects {
        if self.lut_order_after && self.lut.is_some() && self.rgb_filters_supported {
            PixelEffects::NONE
        } else {
            self.effects
        }
    }

    /// Applies key and LUT in place on packed 4-byte frames.
    fn apply(&mut self, frame: &mut RawVideoFrame) -> Result<(), String> {
        self.apply_with_tap(frame, None)
    }

    fn apply_with_tap(
        &mut self,
        frame: &mut RawVideoFrame,
        tap: Option<FilterTap<'_>>,
    ) -> Result<(), String> {
        let lut_was_bypassed = std::mem::take(&mut self.runtime_lut_bypassed);
        let key_was_bypassed = std::mem::take(&mut self.runtime_key_bypassed);
        if !frame.format.is_4byte() || !self.rgb_filters_supported {
            if !self.warned_non_4byte {
                self.warned_non_4byte = true;
                liucast_log::warn!(
                    "app::record_live",
                    "filtros LUT/LLAVE omitidos: formato {:?} no es 4-byte; dither/ruido siguen en la conversion NV12",
                    frame.format
                );
            }
            return Ok(());
        }
        let Some(plan) = &mut self.plan else {
            return Ok(());
        };
        let pts = frame.pts.max(0) as u64;
        let mut backend = LiveFilterBackend {
            frame,
            key: self.key.as_ref(),
            lut: self.lut.as_ref(),
            effects: self.effects,
            lut_order_after: self.lut_order_after,
            tap,
        };
        plan.tick(pts, &mut backend);
        for (step, status) in plan.diagnostics() {
            if let NodeStatus::Failed { error, dry } = status {
                if !dry {
                    return Err(format!("filtro DAG {:?}: {error:?}", step.kernel));
                }
                let was_bypassed = if step.kernel == Kernel::KeyAlpha {
                    self.runtime_key_bypassed = true;
                    key_was_bypassed
                } else {
                    self.runtime_lut_bypassed = true;
                    lut_was_bypassed
                };
                if !was_bypassed {
                    liucast_log::warn!(
                        "app::record_live",
                        "filtro DAG {:?} omitido: {error:?}",
                        step.kernel
                    );
                }
            }
        }
        Ok(())
    }

    /// Flattens a keyed frame onto an opaque black background so the encoder
    /// never receives transparent pixels.
    fn flatten_keyed(&self, frame: &mut RawVideoFrame) -> Result<(), String> {
        if !self.key_active() || !frame.format.is_4byte() || !self.rgb_filters_supported {
            return Ok(());
        }
        flatten_keyed_frame(frame).map_err(|error| error.to_string())
    }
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
    color_info: ColorInfo,
    effects: PixelEffects,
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
        color: color_info,
        effects,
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
    portrait_encoder_settings.color = Some(color_info);
    portrait_encoder_settings.effects = effects;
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
/// TODO(opt-hw): reuse a GPU/DMA-BUF upload between outputs; composition still
/// runs on the CPU, but its worker never blocks landscape capture/encoding.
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
                        for packet in packets {
                            if let Err(error) = stream.send(packet) {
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
                    for packet in packets {
                        stream.send(packet)?;
                    }
                }
                Ok(())
            }
            Err(error) => Err(format!("VA-API portrait flush: {error}")),
        }
    }
}

struct PortraitVideoWorker {
    sender: Option<mpsc::SyncSender<(RawVideoFrame, i64, Instant)>>,
    join: Option<JoinHandle<Result<(), String>>>,
    shared: WorkerShared,
    metrics: Arc<Mutex<PipelineMetrics>>,
}

impl PortraitVideoWorker {
    fn start(mut lane: PortraitVideoLane, shared: &WorkerShared) -> Result<Self, String> {
        let (sender, receiver) = mpsc::sync_channel::<(RawVideoFrame, i64, Instant)>(1);
        let worker_shared = shared.clone();
        let metrics = Arc::clone(&lane.metrics);
        let join = thread::Builder::new()
            .name("liucast-portrait-video".into())
            .spawn(move || {
                while let Ok((frame, pts, captured)) = receiver.recv() {
                    lane.encode(&frame, pts, captured, &worker_shared)?;
                }
                lane.flush(&worker_shared)
            })
            .map_err(|error| format!("spawn portrait worker: {error}"))?;
        Ok(Self {
            sender: Some(sender),
            join: Some(join),
            shared: shared.clone(),
            metrics,
        })
    }

    fn submit(&mut self, frame: RawVideoFrame, pts: i64, captured: Instant) {
        let Some(sender) = &self.sender else { return };
        match sender.try_send((frame, pts, captured)) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => {
                if let Ok(mut metrics) = self.metrics.try_lock() {
                    metrics.capture_skipped += 1;
                    if metrics.capture_skipped == 1 {
                        liucast_log::warn!(
                            "app::record_live",
                            "portrait raw queue full; skipping portrait frame, landscape continues"
                        );
                    }
                }
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                self.sender.take();
            }
        }
    }

    fn finish(&mut self) {
        self.sender.take();
        let Some(join) = self.join.take() else { return };
        match join.join() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => self.shared.portrait_error(error),
            Err(_) => self.shared.portrait_error("portrait worker panicked"),
        }
    }
}

impl Drop for PortraitVideoWorker {
    fn drop(&mut self) {
        self.finish();
    }
}

#[derive(Default)]
struct VideoStages {
    filters: Option<FrameState<Option<FilterChain>>>,
    overlay: Option<OverlayWorker>,
    spare: Option<SpareEncoder>,
    recovery_probe: RecoveryProbe,
}

struct SpareEncoder {
    session: Box<dyn EncoderSession>,
    expected: CodecConfig,
}

impl SpareEncoder {
    fn resume(&mut self, frame: &RawVideoFrame) -> Result<Vec<EncodedPacket>, String> {
        let packets = self
            .session
            .encode_video(frame)
            .map_err(|error| error.to_string())?;
        validate_spare_start(&packets, &self.expected)?;
        Ok(packets)
    }
}

fn encode_with_recovery(
    primary: &mut Box<dyn EncoderSession>,
    spare: &mut Option<SpareEncoder>,
    frame: &RawVideoFrame,
    simulated_loss: bool,
) -> Result<(Vec<EncodedPacket>, bool), String> {
    let result = if simulated_loss {
        Err(liucast_encoder::EncoderError::Backend(
            "injected GPU device loss".into(),
        ))
    } else {
        primary.encode_video(frame)
    };
    match result {
        Ok(packets) => Ok((packets, false)),
        Err(error) => {
            let Some(mut fallback) = spare.take() else {
                return Err(format!("VA-API encode: {error}"));
            };
            let packets = fallback.resume(frame).map_err(|fallback| {
                format!("VA-API encode: {error}; fallback rejected: {fallback}")
            })?;
            liucast_log::warn!(
                "app::record_live",
                "primary encoder failed; switched to compatible VA-API fallback: {error}"
            );
            *primary = fallback.session;
            Ok((packets, true))
        }
    }
}

fn validate_spare_start(packets: &[EncodedPacket], expected: &CodecConfig) -> Result<(), String> {
    let first = packets
        .first()
        .filter(|packet| {
            packet.keyframe
                && packet.codec == Codec::Video(VideoCodec::H264)
                && packet.validate().is_ok()
        })
        .ok_or("fallback did not start with a valid H.264 keyframe")?;
    let nals =
        liucast_codec::bitstream::split_annex_b(&first.data).map_err(|error| error.to_string())?;
    if ![5, 7, 8].into_iter().all(|kind| {
        nals.iter()
            .any(|nal| nal.first().is_some_and(|header| header & 0x9f == kind))
    }) {
        return Err("fallback keyframe lacks IDR/SPS/PPS".into());
    }
    let params = expected
        .video
        .clone()
        .ok_or("missing active video parameters")?;
    let config = liucast_codec::video::h264_config_from_keyframe(params, &first.data)
        .map_err(|error| error.to_string())?;
    if config.codec_private != expected.codec_private {
        return Err("fallback changed H.264 decoder configuration; start a new segment".into());
    }
    Ok(())
}

fn video_worker(
    mut source: Box<dyn liucast_capture::VideoCaptureSource>,
    mut session: Box<dyn EncoderSession>,
    portrait: Option<PortraitVideoLane>,
    initial_due_ns: Option<i64>,
    shared: WorkerShared,
    fps: u32,
    stages: VideoStages,
) -> Result<(), String> {
    let VideoStages {
        filters: mut chain,
        mut overlay,
        mut spare,
        recovery_probe,
    } = stages;
    let mut switch_frame = None;
    let mut emitted_frames = 0;
    let mut probe_ready = false;
    let mut next_due_ns = initial_due_ns
        .map(u64::try_from)
        .transpose()
        .map_err(|error| format!("Blood video pacing deadline: {error}"))?;
    liucast_blood::global_runtime().map_err(|error| format!("Blood video pacing: {error}"))?;
    let mut portrait = portrait.and_then(|lane| match PortraitVideoWorker::start(lane, &shared) {
        Ok(worker) => Some(worker),
        Err(error) => {
            shared.portrait_error(error);
            None
        }
    });
    let period_ns = 1_000_000_000_u64 / u64::from(fps.max(1));
    let mut last_pts_ns: Option<i64> = None;
    let mut encoded_frames = 0_u64;
    let mut filters_disabled = false;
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
        let pacing = liucast_blood::pace_video(fps.max(1), pts_ns as u64, next_due_ns)
            .map_err(|error| format!("Blood video pacing: {error}"))?;
        next_due_ns = Some(pacing.next_due_ns);
        if !pacing.accept {
            if let Ok(mut metrics) = shared.metrics.try_lock() {
                metrics.capture_skipped += 1;
            }
            continue;
        }
        frame.pts = pts_ns;
        frame.dts = pts_ns;
        frame.timebase_num = TIMELINE_TIMEBASE_NUM;
        frame.timebase_den = TIMELINE_TIMEBASE_DEN;
        if let Some(frames) = chain.as_mut() {
            if frames.begin_frame() {
                filters_disabled = false;
            }
        }
        let filters = chain
            .as_mut()
            .and_then(|frames| frames.active_mut().as_mut());
        if let Some(filters) = filters.filter(|_| !filters_disabled) {
            let result = filters.apply(&mut frame);
            shared.preview.filters_bypassed.store(
                filters.degraded(&frame) || result.is_err(),
                Ordering::Relaxed,
            );
            if let Err(error) = result {
                liucast_log::warn!("app::record_live", "filtro desactivado: {error}");
                filters_disabled = true;
            } else if let Err(error) = filters.flatten_keyed(&mut frame) {
                liucast_log::warn!("app::record_live", "llave desactivada al aplanar: {error}");
                shared
                    .preview
                    .filters_bypassed
                    .store(true, Ordering::Relaxed);
                filters_disabled = true;
            }
        }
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
        let mut clean_portrait = (portrait.is_some() && overlay.is_some()).then(|| frame.clone());
        if let Some(overlay) = &mut overlay {
            let mut degraded = overlay.composite(&mut frame, false);
            if let Some(frame) = &mut clean_portrait {
                degraded |= overlay.composite(frame, true);
            }
            shared
                .preview
                .widgets_degraded
                .store(degraded, Ordering::Relaxed);
        }
        if let Ok(mut metrics) = shared.metrics.try_lock() {
            metrics.register(1, pts_ns, capture_instant);
        }
        let elapsed_ns = capture_instant
            .saturating_duration_since(shared.origin)
            .as_nanos()
            .min(u64::MAX as u128) as u64;
        shared
            .preview
            .publish_frame(CANVAS_LANDSCAPE, &frame, elapsed_ns);
        let inject_now = recovery_probe == RecoveryProbe::Injected && encoded_frames == 3;
        let packets = encode_with_recovery(&mut session, &mut spare, &frame, inject_now);
        match packets {
            Ok((packets, switched)) => {
                if switched {
                    shared.preview.set_encoder("VAAPI FALLBACK");
                    if recovery_probe == RecoveryProbe::ObserveDeviceError && !probe_ready {
                        return Err(
                            "primary encoder failed before the GPU recovery harness was ready"
                                .into(),
                        );
                    }
                    if inject_now || recovery_probe == RecoveryProbe::ObserveDeviceError {
                        switch_frame = Some(emitted_frames);
                        if let Some(idr) = packets.first() {
                            outln!("gpu-recovery-test: fallback IDR pts_ms={}", idr.pts_ms());
                        }
                    }
                }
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
                let emitted = !packets.is_empty();
                for packet in packets {
                    shared.stream.send(packet)?;
                }
                if emitted {
                    emitted_frames += 1;
                    if recovery_probe == RecoveryProbe::ObserveDeviceError && !probe_ready {
                        probe_ready = true;
                        outln!("gpu-recovery-test: ready; primary encoder emitted a video frame");
                    }
                }
                if let Some(worker) = portrait.as_mut() {
                    worker.submit(clean_portrait.unwrap_or(frame), pts_ns, capture_instant);
                }
                encoded_frames += 1;
                shared.preview.record_encoded_frame();
            }
            Err(message) => {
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
            shared.stream.send(packet)?;
        }
    }
    if let Some(worker) = portrait.as_mut() {
        worker.finish();
    }
    recovery_probe.verify(switch_frame, emitted_frames)
}

struct LiveAudioBackend<'a> {
    pipeline: &'a mut AudioPipeline,
    output: &'a mut RawAudioBuffer,
    frames: usize,
    pts_ns: i64,
}

impl Backend<(), String> for LiveAudioBackend<'_> {
    fn evaluate(
        &mut self,
        _pts: u64,
        step: &Step,
        upstream: &[Option<()>],
    ) -> Result<Option<()>, String> {
        if step.kernel == Kernel::AudioSource {
            return Ok(Some(()));
        }
        if !matches!(step.inputs.as_ref(), [slot] if upstream.get(*slot) == Some(&Some(()))) {
            return Err("audio DAG sin entrada PCM".into());
        }
        match step.kernel {
            Kernel::AudioMix { channels, .. }
                if usize::from(channels.get()) == self.pipeline.channels() =>
            {
                self.pipeline
                    .process_into(self.frames, self.output, self.pts_ns)
                    .map_err(|error| format!("audio pipeline process: {error}"))?;
            }
            Kernel::AudioBus => {}
            _ => return Err("nodo o canales invalidos en DAG de audio".into()),
        }
        Ok(Some(()))
    }
}

fn compile_live_audio(channels: u16) -> Result<Plan, String> {
    let channels = u8::try_from(channels)
        .ok()
        .and_then(NonZeroU8::new)
        .filter(|channels| usize::from(channels.get()) <= liucast_audio::MAX_CHANNELS)
        .ok_or("canales invalidos para DAG de audio")?;
    compile_live_chain([
        Kernel::AudioSource,
        Kernel::AudioMix {
            inputs: NonZeroU8::MIN,
            channels,
        },
        Kernel::AudioBus,
    ])
}

fn audio_worker(
    mut source: Box<dyn liucast_capture::AudioCaptureSource>,
    mut pipeline: AudioPipeline,
    mut session: Box<dyn EncoderSession>,
    mut pending_audio: Option<(RawAudioBuffer, Instant)>,
    shared: WorkerShared,
    sample_rate: u32,
    plan: Plan,
) -> Result<(), String> {
    let channels = u16::try_from(pipeline.channels())
        .map_err(|error| format!("canales del mezclador: {error}"))?;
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
        let (mic_gain, master_gain) = shared.preview.audio_mix();
        pipeline
            .set_volume(1, mic_gain)
            .map_err(|error| format!("audio mixer gain: {error}"))?;
        let channels = pipeline.channels();
        pipeline
            .dsp_mut()
            .gain_mut()
            .set_all_gains(channels, master_gain);
        let mut backend = LiveAudioBackend {
            pipeline: &mut pipeline,
            output: &mut mixed,
            frames: due as usize,
            pts_ns,
        };
        plan.tick(pts_ns as u64, &mut backend, &mut [None; 3])
            .map_err(|error| match error {
                TickError::SlotCount => "cantidad de slots incorrecta en DAG de audio".into(),
                TickError::Backend { source, .. } => source,
            })?;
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
        if let Ok(mut metrics) = shared.metrics.try_lock() {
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
                    broadcast_all(&shared, packet)?;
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
                broadcast_all(&shared, packet)?;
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
    #[cfg(unix)]
    install_stop_signal_handlers();
    run_pipeline(&options, &output, &cancel).map(|_| ())
}

pub(crate) fn gpu_recovery_test(
    primary: &str,
    spare: &str,
    output: &str,
    observe_ms: Option<u64>,
) -> Result<(), String> {
    let (probe, duration_ms, evidence) = match observe_ms {
        None => (RecoveryProbe::Injected, 3000, "injected encoder error"),
        Some(ms @ 1_000..=120_000) => (RecoveryProbe::ObserveDeviceError, ms, "real encoder error"),
        Some(_) => return Err("--observe-device-error-ms must be between 1000 and 120000".into()),
    };
    let duration_ms = duration_ms.to_string();
    let arguments = [
        "--device",
        primary,
        "--fallback-device",
        spare,
        "--output",
        output,
        "--video-source",
        "synthetic",
        "--audio-capture",
        "synthetic",
        "--audio-codec",
        "pcm",
        "--width",
        "640",
        "--height",
        "360",
        "--duration-ms",
        &duration_ms,
    ];
    let mut options = parse_record_live_options(&arguments.map(String::from))?;
    options.recovery_probe = probe;
    let output = Path::new(output);
    if output.try_exists().map_err(|error| error.to_string())? {
        return Err("gpu-recovery-test requires a new output path".into());
    }
    run_pipeline(&options, output, &Arc::new(AtomicBool::new(false)))?;
    outln!("gpu-recovery-test: ok ({evidence}, VA-API failover, validated MKV)");
    Ok(())
}

/// Set by `SIGINT`/`SIGTERM` so the capture loop can stop on a signal without
/// killing the process mid-write. The handler itself only stores a flag: it
/// touches no locks, allocations or file descriptors, so it is async-signal safe.
#[cfg(unix)]
static SIGNAL_STOP: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn handle_stop_signal(_signal: c_int) {
    SIGNAL_STOP.store(true, Ordering::Release);
}

#[cfg(unix)]
unsafe extern "C" {
    fn signal(signum: c_int, handler: usize) -> usize;
}

/// Installs SIGINT/SIGTERM handlers once so `Ctrl-C` or `kill` finalizes the
/// MKV cleanly instead of truncating it (SIGTERM) or being ignored (the shell
/// starts background jobs with SIGINT ignored).
#[cfg(unix)]
fn install_stop_signal_handlers() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        const SIGINT: c_int = 2;
        const SIGTERM: c_int = 15;
        let handler = handle_stop_signal as *const () as usize;
        // SAFETY: `signal(2)` with a valid function pointer and constant signal
        // numbers is safe; the handler only stores to an atomic flag.
        unsafe {
            signal(SIGINT, handler);
            signal(SIGTERM, handler);
        }
        liucast_log::info!(
            "app::record_live",
            "installed SIGINT/SIGTERM handlers for clean shutdown"
        );
    });
}

/// Returns true when a stop was requested through `cancel` or a caught signal.
/// A caught signal is folded into `cancel` so every existing check (pipeline
/// wait loop, workers, media buffer) observes the same flag.
#[cfg(unix)]
fn stop_requested(cancel: &Arc<AtomicBool>) -> bool {
    if cancel.load(Ordering::Acquire) {
        return true;
    }
    if SIGNAL_STOP.swap(false, Ordering::AcqRel) {
        liucast_log::info!("app::record_live", "signal stop requested (SIGINT/SIGTERM)");
        cancel.store(true, Ordering::Release);
        return true;
    }
    false
}

#[cfg(not(unix))]
fn stop_requested(cancel: &Arc<AtomicBool>) -> bool {
    cancel.load(Ordering::Acquire)
}

#[cfg(not(unix))]
fn install_stop_signal_handlers() {}

/// Consumes a pending signal stop request (used by the UI event loop so
/// `Ctrl-C` / `kill` finalizes the MKV and closes the window cleanly).
#[cfg(unix)]
pub(crate) fn take_signal_stop() -> bool {
    SIGNAL_STOP.swap(false, Ordering::AcqRel)
}

#[cfg(not(unix))]
pub(crate) fn take_signal_stop() -> bool {
    false
}

/// Installs signal handlers for the UI loop (same once-guard as recording).
pub(crate) fn install_signal_handlers_for_ui() {
    install_stop_signal_handlers();
}

/// Capture-only session: no audio, encoder, muxer or recording metrics. Opening
/// the portal and reading frames stay off the UI thread; one latest frame per
/// canvas is retained by `PreviewSink`, irrespective of UI drain speed.
pub(crate) struct LivePreviewHandle {
    cancel: Arc<AtomicBool>,
    sink: Arc<PreviewSink>,
    edits: mpsc::SyncSender<Graph>,
    edit_errors: mpsc::Receiver<String>,
    join: Option<JoinHandle<Result<(), String>>>,
}

type PreviewOverlayBindings = [(Option<u64>, Vec<u64>); 2];

fn prepare_preview_chain(
    graph: &Graph,
    options: &RecordLiveOptions,
    source: u64,
    overlay: &PreviewOverlayBindings,
) -> Result<FilterChain, String> {
    let plan = graph
        .compile_with_availability(|_| NodeAvailability::Live)
        .map_err(|error| format!("preview graph: {error}"))?;
    if !plan.active_order.contains(&source) {
        return Err("el recableado no conserva la fuente activa del preview".into());
    }
    if &preview_overlay_bindings(graph, &plan)? != overlay {
        return Err("el recableado cambia las conexiones de widgets del preview".into());
    }
    build_preview_chain(options, graph, &plan, source)
}

fn build_preview_chain(
    options: &RecordLiveOptions,
    graph: &Graph,
    plan: &BranchPlan,
    source: u64,
) -> Result<FilterChain, String> {
    for output in [GRAPH_RECORD_NODE, GRAPH_PORTRAIT_NODE] {
        if let Some(route) = primary_video_route(graph, plan, output, Some(source))? {
            return FilterChain::build_with_order(options, graph, &route[1..], true, true);
        }
    }
    FilterChain::build(options, graph, &[], true)
}

// Includes the capture node and excludes the output node.
fn primary_video_route(
    graph: &Graph,
    plan: &BranchPlan,
    output: u64,
    required_source: Option<u64>,
) -> Result<Option<Vec<u64>>, String> {
    let Some(branch) = plan
        .branches
        .iter()
        .find(|branch| branch.active && branch.output_node == Some(output))
    else {
        return Ok(None);
    };
    let positions: BTreeMap<_, _> = branch
        .steps
        .iter()
        .enumerate()
        .map(|(slot, step)| (step.node, slot as u32))
        .collect();
    let Some(&end) = positions.get(&output) else {
        return Err(format!("ruta DAG: falta la salida {output} en su rama"));
    };
    let slots: Vec<_> = branch
        .steps
        .iter()
        .enumerate()
        .map(|(slot, step)| {
            let upstream = step.inputs.first().and_then(|input| {
                let (producer, 0) = input.from? else {
                    return None;
                };
                positions
                    .get(&producer)
                    .copied()
                    .filter(|&producer| (producer as usize) < slot)
            });
            let eligible = required_source.is_none_or(|id| id == step.node)
                && graph.node(step.node).is_some_and(|node| {
                    matches!(node.kind,
                    NodeKind::Capture(kind) if kind != liucast_graph::CaptureNodeKind::AlsaAudio)
                });
            (upstream, eligible)
        })
        .collect();
    let mut route = liucast_blood::dag_primary_source_route(end, &slots)
        .map_err(|error| format!("ruta DAG de video: {error:?}"))?;
    Ok(route.pop().map(|_| {
        route
            .into_iter()
            .map(|slot| branch.steps[slot as usize].node)
            .collect()
    }))
}

fn program_video_route(gate: &PipelineGraphGate, portrait: bool) -> Result<Vec<u64>, String> {
    let route = primary_video_route(&gate.graph, &gate.plan, GRAPH_RECORD_NODE, None)?
        .ok_or("PROGRAM no tiene una ruta de video compatible hacia 16:9")?;
    if portrait
        && primary_video_route(&gate.graph, &gate.plan, GRAPH_PORTRAIT_NODE, None)?.as_ref()
            != Some(&route)
    {
        return Err("PROGRAM no admite rutas RGB distintas para las dos ramas de grabacion".into());
    }
    Ok(route)
}

#[derive(Debug, PartialEq, Eq)]
struct ProgramVideoBinding {
    node: u64,
    backend: &'static str,
    target: Option<String>,
}

fn program_video_binding(graph: &Graph, id: u64) -> Result<ProgramVideoBinding, String> {
    use liucast_graph::CaptureNodeKind::*;
    let node = graph
        .node(id)
        .ok_or_else(|| format!("falta la fuente {id}"))?;
    let backend = match node.kind {
        NodeKind::Capture(WaylandPortal) => "portal",
        NodeKind::Capture(PipeWire) => "pipewire",
        NodeKind::Capture(DrmKms) => "drm",
        _ => return Err(format!("fuente {id} no compatible con PROGRAM en vivo")),
    };
    let target = node
        .param("source")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    Ok(ProgramVideoBinding {
        node: id,
        backend,
        target,
    })
}
fn preview_overlay_bindings(
    graph: &Graph,
    plan: &BranchPlan,
) -> Result<PreviewOverlayBindings, String> {
    let binding = |output| {
        widget_sources(graph, plan, output)
            .map(|sources| (widget_for_output(plan, output), sources))
    };
    Ok([binding(GRAPH_RECORD_NODE)?, binding(GRAPH_PORTRAIT_NODE)?])
}

impl LivePreviewHandle {
    pub(crate) fn start(
        source: u64,
        kind: CaptureBackendKind,
        target: Option<String>,
        graph: Graph,
    ) -> Result<Self, String> {
        if !matches!(
            kind,
            CaptureBackendKind::WaylandPortal
                | CaptureBackendKind::PipeWire
                | CaptureBackendKind::DrmKms
        ) {
            return Err("preview requires a real Linux video source".into());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let sink = Arc::new(PreviewSink::new());
        let worker_cancel = Arc::clone(&cancel);
        let worker_sink = Arc::clone(&sink);
        let (edits, requests) = mpsc::sync_channel::<Graph>(1);
        let (errors, edit_errors) = mpsc::sync_channel(1);
        let join = thread::Builder::new()
            .name("liucast-live-preview".into())
            .spawn(move || {
                if worker_cancel.load(Ordering::Acquire) {
                    return Ok(());
                }
                let options = parse_record_live_options(&[])?;
                let plan = graph
                    .compile_with_availability(|_| NodeAvailability::Live)
                    .map_err(|error| format!("preview graph: {error}"))?;
                let source_node = source;
                let chain = build_preview_chain(&options, &graph, &plan, source_node)?;
                let overlay_bindings = preview_overlay_bindings(&graph, &plan);
                let mut overlay = start_overlay(&options, &graph, &plan, &worker_sink, true);
                if worker_cancel.load(Ordering::Acquire) {
                    return Ok(());
                }
                let mut settings = VideoCaptureSettings::new(0, 0, 30);
                settings.source = target;
                let source = CaptureRegistry::platform()
                    .open_video(kind, &settings)
                    .map_err(|error| format!("open {kind:?} preview: {error}"))?;
                let (mut control, frames) = frame_exchange(chain);
                let edit_cancel = Arc::clone(&worker_cancel);
                let compiler = thread::Builder::new()
                    .name("liucast-preview-dag".into())
                    .spawn(move || {
                        let mut pending = None;
                        while !edit_cancel.load(Ordering::Acquire) {
                            control.reclaim();
                            match requests.recv_timeout(Duration::from_millis(20)) {
                                Ok(graph) => {
                                    let graph = requests.try_recv().unwrap_or(graph);
                                    pending = match overlay_bindings
                                        .as_ref()
                                        .map_err(Clone::clone)
                                        .and_then(|bindings| {
                                            prepare_preview_chain(
                                                &graph,
                                                &options,
                                                source_node,
                                                bindings,
                                            )
                                        }) {
                                        Ok(chain) => Some(Box::new(chain)),
                                        Err(error) => {
                                            liucast_log::warn!("app::record_live", "{error}");
                                            let _ = errors.try_send(error);
                                            None
                                        }
                                    };
                                }
                                Err(mpsc::RecvTimeoutError::Timeout) => {}
                                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                            if let Some(candidate) = pending.take() {
                                pending = control.publish(candidate).err();
                            }
                        }
                    })
                    .map_err(|error| format!("spawn preview DAG compiler: {error}"))?;
                let result = capture_preview(
                    source,
                    &worker_cancel,
                    &worker_sink,
                    frames,
                    source_node,
                    overlay.as_mut(),
                );
                worker_cancel.store(true, Ordering::Release);
                compiler
                    .join()
                    .map_err(|_| "preview DAG compiler panicked")?;
                result
            })
            .map_err(|error| format!("spawn preview thread: {error}"))?;
        Ok(Self {
            cancel,
            sink,
            edits,
            edit_errors,
            join: Some(join),
        })
    }

    pub(crate) fn sink(&self) -> Arc<PreviewSink> {
        Arc::clone(&self.sink)
    }

    pub(crate) fn try_edit(&self, graph: Graph) -> Result<bool, String> {
        match self.edits.try_send(graph) {
            Ok(()) => Ok(true),
            Err(mpsc::TrySendError::Full(_)) => Ok(false),
            Err(mpsc::TrySendError::Disconnected(_)) => Err("preview DAG compiler stopped".into()),
        }
    }

    pub(crate) fn take_edit_error(&self) -> Option<String> {
        self.edit_errors.try_recv().ok()
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub(crate) fn try_finish(&mut self) -> Option<Result<(), String>> {
        if !self.join.as_ref()?.is_finished() {
            return None;
        }
        Some(
            self.join
                .take()?
                .join()
                .unwrap_or_else(|_| Err("preview thread panicked".into())),
        )
    }
}

impl Drop for LivePreviewHandle {
    fn drop(&mut self) {
        // Portal permission and backend reads may block: dropping never joins.
        self.cancel();
    }
}

fn capture_preview(
    mut source: Box<dyn VideoCaptureSource>,
    cancel: &AtomicBool,
    sink: &PreviewSink,
    mut frames: FrameState<FilterChain>,
    source_node: u64,
    mut overlay: Option<&mut OverlayWorker>,
) -> Result<(), String> {
    let origin = Instant::now();
    let mut last_frame = origin;
    let mut last_tap = None;
    let mut filters_failed = false;
    while !cancel.load(Ordering::Acquire) {
        match source.next_frame() {
            Ok(mut frame) => {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                last_frame = Instant::now();
                sink.preview_stalled.store(false, Ordering::Relaxed);
                let now_ns = origin.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                if frames.begin_frame() {
                    filters_failed = false;
                    last_tap = None;
                    if let Ok(mut images) = sink.thumbnails.try_lock() {
                        images.retain(|id, _| *id == source_node);
                    }
                }
                let chain = frames.active_mut();
                let sample = last_tap.is_none_or(|last| now_ns - last >= PREVIEW_INTERVAL_NS);
                if sample {
                    sink.store_thumbnail(source_node, &frame);
                    last_tap = Some(now_ns);
                }
                let tap = chain.filter_tap(sink);
                if !filters_failed {
                    chain.rgb_filters_supported = frame.format.is_4byte();
                    let result = chain
                        .apply_with_tap(&mut frame, sample.then_some(&tap))
                        .and_then(|()| chain.flatten_keyed(&mut frame));
                    sink.filters_bypassed
                        .store(chain.degraded(&frame) || result.is_err(), Ordering::Relaxed);
                    if let Err(error) = result {
                        liucast_log::warn!(
                            "app::record_live",
                            "preview: filtros desactivados: {error}"
                        );
                        filters_failed = true;
                        sink.filters_bypassed.store(true, Ordering::Relaxed);
                        if let Ok(mut images) = sink.thumbnails.lock() {
                            images.retain(|id, _| *id == source_node);
                        }
                        continue;
                    }
                    if chain.encoder_effects() != PixelEffects::NONE && frame.format.is_4byte() {
                        liucast_video::lut::apply_effects_plane_frame(
                            &mut frame,
                            chain.encoder_effects(),
                        );
                    }
                }
                if let Some(overlay) = overlay.as_deref_mut() {
                    let degraded = overlay.composite(&mut frame, false);
                    sink.widgets_degraded.store(degraded, Ordering::Relaxed);
                    if sample {
                        let images = overlay.thumbnails();
                        if let Ok(mut slot) = sink.widget_thumbnails.try_lock() {
                            *slot = images;
                        }
                    }
                }
                sink.publish_monitor(CANVAS_LANDSCAPE, &frame, now_ns);
                // Some backends return immediately. Bound polling independently
                // of encoder pacing, without inventing a frame on timeouts.
                thread::sleep(Duration::from_millis(10));
            }

            Err(CaptureError::Timeout) if last_frame.elapsed() < Duration::from_secs(10) => {
                sink.preview_stalled.store(
                    last_frame.elapsed() >= Duration::from_millis(500),
                    Ordering::Relaxed,
                );
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(format!("preview capture stopped: {error}")),
        }
    }
    Ok(())
}

fn start_overlay(
    options: &RecordLiveOptions,
    graph: &Graph,
    plan: &BranchPlan,
    preview: &PreviewSink,
    inspect: bool,
) -> Option<OverlayWorker> {
    let outputs = [GRAPH_RECORD_NODE, GRAPH_PORTRAIT_NODE];
    let active = outputs
        .iter()
        .any(|&output| widget_for_output(plan, output).is_some());
    let nodes = outputs
        .into_iter()
        .flat_map(|output| match widget_sources(graph, plan, output) {
            Ok(sources) => sources,
            Err(error) => {
                preview.widgets_degraded.store(true, Ordering::Relaxed);
                liucast_log::warn!("app::widget", "{error}");
                Vec::new()
            }
        });
    let configured = nodes.filter_map(|id| graph.node(id)).find(|node| {
        node.param("widget_profile")
            .is_some_and(|value| !value.trim().is_empty())
    });
    let path = |key| {
        configured
            .and_then(|node| node.param(key))
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let profile = options
        .widget_profile
        .clone()
        .or_else(|| path("widget_profile"));
    let events = options
        .widget_events
        .clone()
        .or_else(|| path("widget_events"));
    match (active, profile) {
        (true, profile) => {
            match OverlayWorker::start(profile, events, graph.clone(), plan, inspect) {
                Ok(worker) => Some(worker),
                Err(error) => {
                    preview.widgets_degraded.store(true, Ordering::Relaxed);
                    liucast_log::warn!("app::widget", "overlay worker unavailable: {error}");
                    None
                }
            }
        }
        (false, profile) => {
            if profile.is_some() || events.is_some() {
                preview.widgets_degraded.store(true, Ordering::Relaxed);
                liucast_log::warn!(
                    "app::widget",
                    "overlay requires an active widget output cable"
                );
            }
            None
        }
    }
}

/// Background recording session started from the native UI. `start` validates
/// the CLI-style options and spawns the capture/encode pipeline; the UI keeps
/// polling `try_finish` until the session ends or calls `stop` to finalize the
/// MKV early.
pub(crate) struct RecordLiveHandle {
    cancel: Arc<AtomicBool>,
    output: PathBuf,
    preview: Arc<PreviewSink>,
    program_ready: mpsc::Receiver<ProgramCut>,
    join: Option<JoinHandle<Result<String, String>>>,
    publish: PipelinePublish,
    emit_ids: Vec<u64>,
}

pub(crate) struct ProgramCut {
    control: FrameControl<Option<FilterChain>>,
    format: PixelFormat,
    color: ColorInfo,
    effects: PixelEffects,
    lanes: (bool, bool),
    sources: Vec<u64>,
    video_binding: ProgramVideoBinding,
    portrait_enabled: bool,
    overlay: Result<PreviewOverlayBindings, String>,
}

pub(crate) struct PreparedCut(FilterChain);

impl ProgramCut {
    pub(crate) fn can_publish(&self) -> bool {
        self.control.can_publish()
    }

    pub(crate) fn reclaim(&mut self) {
        self.control.reclaim();
    }

    pub(crate) fn prepare(
        &self,
        arguments: &[String],
        graph: Graph,
    ) -> Result<PreparedCut, String> {
        let mut options = parse_record_live_options(arguments)?;
        options.program_graph = Some(graph);
        let gate = pipeline_graph_gate(&options)?;
        if self.lanes != (gate.record_active, gate.portrait_active) {
            return Err("el CUT cambia las ramas activas de grabacion".into());
        }
        if self.sources != active_cut_sources(&gate) {
            return Err("el CUT cambia las fuentes activas".into());
        }
        let overlay = self.overlay.as_ref().map_err(Clone::clone)?;
        if preview_overlay_bindings(&gate.graph, &gate.plan)? != *overlay {
            return Err("el CUT cambia las conexiones de widgets".into());
        }

        let route = program_video_route(&gate, self.portrait_enabled)?;
        if program_video_binding(&gate.graph, route[0])? != self.video_binding {
            return Err("el CUT cambia la fuente de video de PROGRAM".into());
        }
        let chain = FilterChain::build_with_order(
            &options,
            &gate.graph,
            &route[1..],
            self.format.is_4byte(),
            true,
        )?;
        if chain.color_info != self.color || chain.encoder_effects() != self.effects {
            return Err("el CUT requiere reconfigurar el color o los efectos del encoder".into());
        }
        if !self.format.is_4byte() && (chain.key.is_some() || chain.lut.is_some()) {
            return Err("el formato de captura no admite filtros RGB en vivo".into());
        }
        Ok(PreparedCut(chain))
    }

    pub(crate) fn publish(&mut self, candidate: PreparedCut) -> Result<(), String> {
        self.control
            .publish(Box::new(Some(candidate.0)))
            .map_err(|_| "hay un CUT pendiente del siguiente frame".into())
    }
}

fn active_cut_sources(gate: &PipelineGraphGate) -> Vec<u64> {
    let mut sources: Vec<_> = gate
        .plan
        .active_order
        .iter()
        .copied()
        .filter(|id| {
            gate.graph
                .node(*id)
                .is_some_and(|node| matches!(node.kind, NodeKind::Capture(_)))
        })
        .collect();
    sources.sort_unstable();
    sources
}

impl RecordLiveHandle {
    #[cfg(test)]
    fn start(arguments: &[String]) -> Result<Self, String> {
        Self::start_options(parse_record_live_options(arguments)?, (1.0, 1.0))
    }

    pub(crate) fn start_program(
        arguments: &[String],
        graph: Graph,
        audio_mix: (f32, f32),
    ) -> Result<Self, String> {
        Self::start_program_with_emit(arguments, graph, audio_mix, Vec::new())
    }

    pub(crate) fn start_program_with_emit(
        arguments: &[String],
        graph: Graph,
        audio_mix: (f32, f32),
        destinations: Vec<EmitDestination>,
    ) -> Result<Self, String> {
        let ids: Vec<u64> = destinations
            .iter()
            .map(|destination| destination.id)
            .collect();
        let mut options = parse_record_live_options(arguments)?;
        options.program_graph = Some(graph);
        options.emit_destinations = destinations;
        let mut handle = Self::start_options(options, audio_mix)?;
        handle.emit_ids = ids;
        Ok(handle)
    }

    fn start_options(options: RecordLiveOptions, audio_mix: (f32, f32)) -> Result<Self, String> {
        let output = options.output.clone().unwrap_or_else(temporary_output_path);
        let cancel = Arc::new(AtomicBool::new(false));
        let preview = Arc::new(PreviewSink::new());
        preview.set_audio_mix(audio_mix.0, audio_mix.1)?;
        let thread_cancel = Arc::clone(&cancel);
        let thread_output = output.clone();
        let thread_preview = Arc::clone(&preview);
        let (program_tx, program_ready) = mpsc::channel();
        let publish = PipelinePublish::default();
        let thread_publish = publish.clone();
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
                    Some(program_tx),
                    Some(&thread_publish),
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
            program_ready,
            join: Some(join),
            publish,
            emit_ids: Vec::new(),
        })
    }

    pub(crate) fn attach_emit(&mut self, destinations: &[EmitDestination]) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(3);
        let (stream, codecs) = loop {
            let stream = self
                .publish
                .stream
                .lock()
                .ok()
                .and_then(|slot| slot.clone());
            let codecs = self
                .publish
                .codecs
                .lock()
                .ok()
                .and_then(|slot| slot.clone());
            if let (Some(stream), Some(codecs)) = (stream, codecs) {
                break (stream, codecs);
            }
            if Instant::now() >= deadline {
                return Err("el pipeline de emision aun no esta listo".into());
            }
            thread::sleep(Duration::from_millis(20));
        };
        let mut guard = stream
            .lock()
            .map_err(|_| "stream mutex poisoned".to_string())?;
        for destination in destinations {
            let mut config = OutputConfig::new(
                destination.id,
                destination.name.clone(),
                Canvas::new(1920, 1080, 30),
            );
            config.destination = destination.url.clone();
            config.transport = TransportKind::Rtmps;
            config.drop_policy = DropPolicy::DropOldest;
            config.queue_capacity = config.queue_capacity.min(64);
            let sink =
                liucast_transport::RtmpsSink::with_system_tls(liucast_transport::RtmpSinkConfig {
                    server_url: destination.url.clone(),
                    stream_key: destination.key.clone(),
                    timeout: Duration::from_secs(3),
                    video: Some(codecs.0.clone()),
                    audio: Some(codecs.1.clone()),
                });
            guard
                .add_output(config, Box::new(sink))
                .map_err(|error| error.to_string())?;
            self.emit_ids.push(destination.id);
        }
        Ok(())
    }

    pub(crate) fn detach_emit(&mut self) {
        let stream = self
            .publish
            .stream
            .lock()
            .ok()
            .and_then(|slot| slot.clone());
        if let Some(stream) = stream {
            if let Ok(mut guard) = stream.lock() {
                for id in self.emit_ids.drain(..) {
                    let _ = guard.stop_output(id);
                }
                return;
            }
        }
        self.emit_ids.clear();
    }

    pub(crate) fn take_program_cut(&self) -> Option<ProgramCut> {
        self.program_ready.try_recv().ok()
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
/// Validates that the primary (16:9) local recording lane did not drop any
/// packet. A local file sink that fails to write (disk full, revoked
/// permissions, closed output) must abort the recording as an error instead of
/// reporting `ok` with a truncated MKV.
fn ensure_primary_recording_complete(output_id: u64, stats: &OutputStats) -> Result<(), String> {
    let reasons = &stats.drop_reasons;
    if reasons.total() == 0 {
        return Ok(());
    }
    Err(format!(
        "grabacion incompleta: la salida local {output_id} descarto {} paquetes (queue_full={}, awaiting_keyframe={}, sink_failed={}, output_closed={}, synthetic_blocked={}); posibles causas: disco lleno, permisos o error de escritura",
        reasons.total(),
        reasons.queue_full,
        reasons.awaiting_keyframe,
        reasons.sink_failed,
        reasons.output_closed,
        reasons.synthetic_blocked
    ))
}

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
    run_pipeline_with_preview(
        options,
        output,
        cancel,
        Arc::new(PreviewSink::new()),
        None,
        None,
    )
}

fn ensure_simulcast_delivery(stats: &[OutputStats]) -> Result<(), String> {
    let mut missing = Vec::new();
    for (id, name) in [
        (SIMULCAST_TWITCH_ID, "twitch"),
        (SIMULCAST_YOUTUBE_ID, "youtube"),
    ] {
        if !stats
            .iter()
            .any(|output| output.id == id && output.sent_av_on_same_connection)
        {
            missing.push(name);
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "simulcast audio and video writes on the same connection not confirmed for {}",
            missing.join(", ")
        ))
    }
}

#[derive(Clone, Debug)]
pub(crate) struct EmitDestination {
    pub id: u64,
    pub name: String,
    pub url: String,
    pub key: String,
}

#[derive(Clone, Default)]
struct PipelinePublish {
    stream: Arc<Mutex<Option<Arc<Mutex<MultiStream>>>>>,
    codecs: Arc<Mutex<Option<(CodecConfig, CodecConfig)>>>,
}

fn simulcast_destinations(
    store: &impl liucast_secrets::SecretStore,
) -> Result<Vec<EmitDestination>, String> {
    use liucast_platform::PlatformKind::{Twitch, YouTube};
    [
        (
            SIMULCAST_TWITCH_ID,
            Twitch,
            "rtmps://live.twitch.tv:443/app",
        ),
        (
            SIMULCAST_YOUTUBE_ID,
            YouTube,
            "rtmps://a.rtmps.youtube.com:443/live2",
        ),
    ]
    .into_iter()
    .map(|(id, platform, url)| {
        crate::preflight::load_platform_credential(store, platform).map(|key| EmitDestination {
            id,
            name: platform.name().into(),
            url: url.into(),
            key,
        })
    })
    .collect()
}

fn rtmps_sink(
    options: &RecordLiveOptions,
    destination: &EmitDestination,
    video: CodecConfig,
    audio: CodecConfig,
) -> liucast_transport::RtmpsSink {
    let config = liucast_transport::RtmpSinkConfig {
        server_url: destination.url.clone(),
        stream_key: destination.key.clone(),
        timeout: Duration::from_secs(3),
        video: Some(video),
        audio: Some(audio),
    };
    #[cfg(test)]
    if let Some((port, roots)) = &options.loopback_tls {
        return liucast_transport::RtmpsSink::new(
            config,
            Box::new(liucast_net::tls::test_support::LoopbackTlsConnector::new(
                *port,
                roots.clone(),
            )),
        );
    }
    let _ = options;
    liucast_transport::RtmpsSink::with_system_tls(config)
}

fn run_pipeline_with_preview(
    options: &RecordLiveOptions,
    output: &Path,
    cancel: &Arc<AtomicBool>,
    preview: Arc<PreviewSink>,
    program: Option<mpsc::Sender<ProgramCut>>,
    publish: Option<&PipelinePublish>,
) -> Result<String, String> {
    let started = Instant::now();
    let mut destinations = options.emit_destinations.clone();
    if options.simulcast {
        destinations.extend(simulcast_destinations(
            &liucast_secrets::SystemSecretStore::new(crate::preflight::DEFAULT_KEYRING_SERVICE),
        )?);
    }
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
    let mut overlay = start_overlay(
        options,
        &graph_gate.graph,
        &graph_gate.plan,
        &preview,
        false,
    );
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
    // The filter chain needs to know whether the capture format can carry
    // packed 4-byte LUT/key work; the first frame below decides it. Build the
    // table/key configuration now so configuration errors abort before any
    // capture device is opened.
    let program_route = if options.program_graph.is_some() {
        Some(program_video_route(&graph_gate, portrait_enabled)?)
    } else {
        None
    };
    let mut chain_plan = if let Some(route) = &program_route {
        FilterChain::build_with_order(options, &graph_gate.graph, &route[1..], true, true)?
    } else {
        FilterChain::build(
            options,
            &graph_gate.graph,
            &graph_gate.plan.active_order,
            true,
        )?
    };

    let video_binding = program_route
        .as_ref()
        .map(|route| program_video_binding(&graph_gate.graph, route[0]))
        .transpose()?;
    let capture_registry = CaptureRegistry::platform();
    let requested_backend = video_binding
        .as_ref()
        .map_or(options.video_source.as_str(), |binding| binding.backend);
    let video_kind = choose_video_backend(&capture_registry, requested_backend)?;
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
    video_settings.source = if video_kind == liucast_capture::CaptureBackendKind::V4l2 {
        options.v4l2_device.clone()
    } else {
        video_binding.as_ref().map_or_else(
            || options.pipewire_target.clone(),
            |binding| binding.target.clone(),
        )
    };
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
    if !capture_format.is_4byte() {
        chain_plan.rgb_filters_supported = false;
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
    video_encoder_settings.color = Some(chain_plan.color_info);
    video_encoder_settings.effects = chain_plan.encoder_effects();
    let cut_color = chain_plan.color_info;
    let cut_effects = chain_plan.encoder_effects();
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
        match open_portrait_setup(
            options,
            &vaapi,
            &device_label,
            chain_plan.color_info,
            chain_plan.encoder_effects(),
        ) {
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
    let mut chain = Some(chain_plan);
    if let Some(filters) = chain.as_mut() {
        let result = filters.apply(&mut first_frame);
        preview.filters_bypassed.store(
            filters.degraded(&first_frame) || result.is_err(),
            Ordering::Relaxed,
        );
        if let Err(error) = result {
            liucast_log::warn!("app::record_live", "filtro desactivado: {error}");
            chain = None;
        }
    }
    if let Some(Err(error)) = chain
        .as_ref()
        .map(|filters| filters.flatten_keyed(&mut first_frame))
    {
        liucast_log::warn!("app::record_live", "llave desactivada al aplanar: {error}");
        preview.filters_bypassed.store(true, Ordering::Relaxed);
        chain = None;
    }
    let mut clean_portrait =
        (portrait_setup.is_some() && overlay.is_some()).then(|| first_frame.clone());
    if let Some(overlay) = &mut overlay {
        let mut degraded = overlay.composite(&mut first_frame, false);
        if let Some(frame) = &mut clean_portrait {
            degraded |= overlay.composite(frame, true);
        }
        preview.widgets_degraded.store(degraded, Ordering::Relaxed);
    }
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
            match encode_first_portrait_frame(
                setup,
                clean_portrait.as_ref().unwrap_or(&first_frame),
                first_video_pts_ns,
                &preview,
            ) {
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
    let spare = options.fallback_device.as_ref().and_then(|path| {
        let primary = vaapi
            .selected_device()
            .and_then(|path| std::fs::canonicalize(path).ok());
        if primary.is_some() && primary == std::fs::canonicalize(path).ok() {
            liucast_log::warn!(
                "app::record_live",
                "fallback VA-API device is the primary; ignoring {}",
                path.display()
            );
            return None;
        }
        match VaapiBackend::with_device(path).open(&video_encoder_settings) {
            Ok(session) => Some(SpareEncoder {
                session,
                expected: video_config.clone(),
            }),
            Err(error) => {
                liucast_log::warn!(
                    "app::record_live",
                    "fallback VA-API unavailable ({}): {error}",
                    path.display()
                );
                None
            }
        }
    });
    if options.recovery_probe != RecoveryProbe::Disabled && spare.is_none() {
        return Err("gpu-recovery-test requires two available, distinct VA-API devices".into());
    }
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
    let mut outputs: Vec<(OutputConfig, Box<dyn PacketSink>)> = vec![(
        output_config.clone(),
        Box::new(FilePacketSink {
            recorder: Arc::clone(&recorder),
            metrics: Arc::clone(&metrics),
        }),
    )];
    for destination in &destinations {
        let mut config = output_config.clone();
        config.id = destination.id;
        config.name = destination.name.clone();
        config.destination = destination.url.clone();
        config.transport = TransportKind::Rtmps;
        config.drop_policy = DropPolicy::DropOldest;
        config.queue_capacity = config.queue_capacity.min(64);
        #[cfg(test)]
        if options.loopback_tls.is_some() {
            config.reconnect.max_attempts = 0;
        }
        let sink = rtmps_sink(
            options,
            destination,
            video_config.clone(),
            audio_config.clone(),
        );
        outputs.push((config, Box::new(sink)));
    }
    let stream = MultiStream::start(outputs).map_err(|error| {
        liucast_log::error!("app::record_live", "start liucast-stream failed: {error}");
        format!("start liucast-stream: {error}")
    })?;
    let stream = Arc::new(Mutex::new(stream));
    if let Some(publish) = publish {
        if let Ok(mut slot) = publish.stream.lock() {
            *slot = Some(Arc::clone(&stream));
        }
        if let Ok(mut codecs) = publish.codecs.lock() {
            *codecs = Some((video_config.clone(), audio_config.clone()));
        }
    }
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
    let audio_plan = compile_live_audio(options.channels)?;
    let (dispatch, dispatch_worker) = PacketDispatch::start(&stream, options.queue_capacity)?;
    let (portrait_dispatch, portrait_dispatch_worker) = match &portrait_stream {
        Some(stream) => {
            let (dispatch, worker) = PacketDispatch::start(stream, options.queue_capacity)?;
            (Some(dispatch), Some(worker))
        }
        None => (None, None),
    };

    let (filter_control, filter_frames) = frame_exchange(chain);
    if let (Some(program), Some(video_binding)) = (program, video_binding) {
        let _ = program.send(ProgramCut {
            control: filter_control,
            format: capture_format,
            color: cut_color,
            effects: cut_effects,
            lanes: (graph_gate.record_active, graph_gate.portrait_active),
            sources: active_cut_sources(&graph_gate),
            video_binding,
            portrait_enabled,
            overlay: preview_overlay_bindings(&graph_gate.graph, &graph_gate.plan),
        });
    }
    let video_handle = {
        let stop = Arc::clone(&stop);
        let error_slot = Arc::clone(&error_slot);
        let portrait_error = Arc::clone(&portrait_error_slot);
        let shared = WorkerShared {
            stream: dispatch.clone(),
            portrait_stream: portrait_dispatch.clone(),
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
        let recovery_probe = options.recovery_probe;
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
                    VideoStages {
                        filters: Some(filter_frames),
                        overlay,
                        spare,
                        recovery_probe,
                    },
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
            stream: dispatch,
            portrait_stream: portrait_dispatch,
            metrics: Arc::clone(&metrics),
            stop: Arc::clone(&stop),
            error_slot: Arc::clone(&error_slot),
            portrait_error: Arc::clone(&portrait_error),
            preview: Arc::clone(&preview),
            origin,
        };
        let sample_rate = options.sample_rate;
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
                    audio_plan,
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
    while Instant::now() < deadline && !stop.load(Ordering::Acquire) && !stop_requested(cancel) {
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
    if let Err(error) = join_result(dispatch_worker, "packet dispatch") {
        worker_errors.push(error);
    }
    if let Some(worker) = portrait_dispatch_worker {
        if let Err(error) = join_result(worker, "portrait packet dispatch") {
            record_portrait_error(&portrait_error_slot, error);
        }
    }
    if let Ok(error) = error_slot.lock() {
        if let Some(message) = error.as_ref() {
            if !worker_errors.iter().any(|item| item.contains(message)) {
                worker_errors.push(message.clone());
            }
        }
    }

    if let Some(publish) = publish {
        if let Ok(mut slot) = publish.stream.lock() {
            *slot = None;
        }
    }
    let stream = Arc::try_unwrap(stream)
        .map_err(|_| "liucast-stream still has worker references".to_string())?
        .into_inner()
        .map_err(|_| "liucast-stream mutex poisoned".to_string())?;
    let stats = stream.stop();
    for stats in stats.iter().filter(|stats| stats.id != 1) {
        let platform = destinations
            .iter()
            .find(|destination| destination.id == stats.id)
            .map(|destination| destination.name.as_str())
            .unwrap_or("rtmps");
        outln!(
            "simulcast {platform}: sent={} audio={} video={} dropped={} resyncs={} reconnects={} error_seen={}",
            stats.packets_sent,
            stats.audio_packets_sent,
            stats.video_packets_sent,
            stats.packets_dropped,
            stats.resyncs,
            stats.reconnects,
            stats.last_error.is_some()
        );
    }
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
    ensure_primary_recording_complete(output_stats.id, output_stats)?;
    let validation = validate_recorded_mkv(
        &expected_output,
        &video_config.codec_private,
        options.audio_codec,
        &audio_config.codec_private,
        output_stats.packets_sent,
    )?;
    if options.require_simulcast_delivery {
        ensure_simulcast_delivery(&stats).map_err(|error| {
            format!(
                "{error}; local MKV validated and preserved at {}",
                expected_output.display()
            )
        })?;
        outln!("simulcast delivery: ok (audio and video written on one connection per destination: twitch, youtube)");
    }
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
    outln!(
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
    outln!("mkv: {}", expected_output.display());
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
        let dual_capture_skipped = portrait_metrics
            .as_ref()
            .ok_or_else(|| "portrait metrics missing".to_string())?
            .lock()
            .map_err(|_| "portrait metrics mutex poisoned".to_string())?
            .capture_skipped;
        let dual_duration_secs = dual.last_video_ms.max(dual.last_audio_ms) as f64 / 1000.0;
        let dual_fps_effective = if dual_duration_secs > 0.0 {
            dual.video_blocks as f64 / dual_duration_secs
        } else {
            0.0
        };
        outln!(
            "dual-live: ok (output={} {}x{}@{} bitrate={}kbps mkv_bytes={} duration={:?} video_packets={} audio_packets={} keyframes={} capture_skipped={} av_first_offset_ms={} av_last_offset_ms={} av_drift_ms={} packets_sent={} drop_reasons={{queue_full={},awaiting_keyframe={},sink_failed={},output_closed={},total={}}} resyncs={} reconnects={} fps_effective={:.2})",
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
            dual_capture_skipped,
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
            dual_stats.reconnects,
            dual_fps_effective
        );
        outln!("dual-mkv: {}", dual_path.display());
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
    fn parser_accepts_v4l2_device_flag() {
        // A bare --v4l2-device records its path and defaults to no source.
        let defaults = parse_record_live_options(&[]).unwrap();
        assert_eq!(defaults.v4l2_device, None);
        let options = parse_record_live_options(&[
            "--video-source".into(),
            "v4l2".into(),
            "--v4l2-device".into(),
            "/dev/video0".into(),
        ])
        .unwrap();
        assert_eq!(options.video_source, "v4l2");
        assert_eq!(options.v4l2_device.as_deref(), Some("/dev/video0"));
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
    fn packet_dispatch_never_waits_on_stream_lock_and_drains_in_order() {
        let packets = Arc::new(Mutex::new(Vec::new()));
        let mut config = OutputConfig::new(1, "local", Canvas::new(64, 48, 30));
        config.transport = TransportKind::File;
        config.audio_codec = Codec::Audio(AudioCodec::PcmS16Le);
        let stream = Arc::new(Mutex::new(
            MultiStream::start(vec![(
                config,
                Box::new(CollectAudioSink(Arc::clone(&packets))),
            )])
            .unwrap(),
        ));
        let held = stream.lock().unwrap();
        let (dispatch, worker) = PacketDispatch::start(&stream, 2).unwrap();
        let packet = |pts| {
            EncodedPacket::new(Codec::Audio(AudioCodec::PcmS16Le), pts, vec![0; 4]).with_track(2)
        };
        let (reported, result) = mpsc::sync_channel(1);
        let producer = thread::spawn(move || {
            let mut accepted = 0;
            let error = (0..4).find_map(|pts| match dispatch.send(packet(pts)) {
                Ok(()) => {
                    accepted += 1;
                    None
                }
                Err(error) => Some(error),
            });
            reported.send((accepted, error)).unwrap();
        });
        let outcome = result.recv_timeout(Duration::from_secs(2));
        drop(held);
        producer.join().unwrap();
        worker.join().unwrap().unwrap();
        assert_eq!(
            Arc::try_unwrap(stream)
                .ok()
                .unwrap()
                .into_inner()
                .unwrap()
                .stop()[0]
                .packets_dropped,
            0
        );
        let (accepted, error) = outcome.expect("producer blocked on stream lock");
        assert!((2..=3).contains(&accepted));
        assert!(error.unwrap().contains("cannot preserve MKV continuity"));
        assert_eq!(
            packets
                .lock()
                .unwrap()
                .iter()
                .map(|p| p.pts)
                .collect::<Vec<_>>(),
            (0..accepted).collect::<Vec<_>>()
        );
    }
    struct StoppingAudioSink {
        packets: Arc<Mutex<Vec<EncodedPacket>>>,
        stop: Arc<AtomicBool>,
    }

    impl PacketSink for StoppingAudioSink {
        fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
            let mut packets = self.packets.lock().unwrap();
            packets.push(packet.clone());
            if packets.len() >= 8 {
                self.stop.store(true, Ordering::Release);
            }
            Ok(())
        }
    }

    #[test]
    fn microphone_mix_reaches_encoded_pcm_and_muting_produces_silence() {
        for gain in [1.0, 0.0] {
            let params = AudioParameters::new(AudioCodec::PcmS16Le, 48_000, 2);
            let session = SoftwareBackend
                .open(&EncoderSettings::new(None, Some(params)))
                .unwrap();
            let source = CaptureRegistry::platform()
                .open_audio(
                    CaptureBackendKind::Synthetic,
                    &AudioCaptureSettings::new(48_000, 2),
                )
                .unwrap();
            let mut pipeline = AudioPipeline::new(AudioPipelineConfig::default()).unwrap();
            pipeline.add_source(1, 1.0, false).unwrap();
            let packets = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let mut config = OutputConfig::new(1, "pcm", Canvas::new(64, 36, 30));
            config.transport = TransportKind::File;
            config.audio_codec = Codec::Audio(AudioCodec::PcmS16Le);
            let stream = Arc::new(Mutex::new(
                MultiStream::start(vec![(
                    config,
                    Box::new(StoppingAudioSink {
                        packets: Arc::clone(&packets),
                        stop: Arc::clone(&stop),
                    }),
                )])
                .unwrap(),
            ));
            let preview = Arc::new(PreviewSink::new());
            preview.set_audio_mix(gain, 1.0).unwrap();
            assert!(preview.set_audio_mix(f32::NAN, 1.0).is_err());
            assert_eq!(preview.audio_mix(), (gain, 1.0));
            let error = Arc::new(Mutex::new(None));
            let shared = WorkerShared {
                stream: PacketDispatch::Direct(Arc::clone(&stream)),
                portrait_stream: None,
                metrics: Arc::new(Mutex::new(PipelineMetrics::default())),
                stop,
                error_slot: Arc::clone(&error),
                portrait_error: Arc::new(Mutex::new(None)),
                preview,
                origin: Instant::now(),
            };
            audio_worker(
                source,
                pipeline,
                session,
                None,
                shared,
                48_000,
                compile_live_audio(2).unwrap(),
            )
            .unwrap();
            Arc::try_unwrap(stream)
                .ok()
                .unwrap()
                .into_inner()
                .unwrap()
                .stop();
            let packets = packets.lock().unwrap();
            assert!(packets.len() >= 8);
            let nonzero = packets
                .iter()
                .any(|packet| packet.data.iter().any(|byte| *byte != 0));
            assert_eq!(nonzero, gain != 0.0, "mixer did not reach PCM encoder");
            assert!(error.lock().unwrap().is_none());
        }
    }
    #[test]
    fn live_audio_dag_preserves_six_channel_order_and_timestamps() {
        let config = AudioPipelineConfig {
            channels: 6,
            ..AudioPipelineConfig::default()
        };
        let rate = config.sample_rate;
        let mut direct = AudioPipeline::new(config).unwrap();
        let mut through_graph = AudioPipeline::new(config).unwrap();
        let frame = [300i16, -600, 900, -1200, 1500, -1800];
        let captured = frame.repeat(80);
        for pipeline in [&mut direct, &mut through_graph] {
            pipeline.add_source(1, 1.0, false).unwrap();
            pipeline.push_s16(1, &captured).unwrap();
        }
        let mut expected = reusable_audio_buffer(rate, 6, 0);
        let mut actual = reusable_audio_buffer(rate, 6, 0);
        direct.process_into(64, &mut expected, 123_000).unwrap();
        let plan = compile_live_audio(6).unwrap();
        let mut backend = LiveAudioBackend {
            pipeline: &mut through_graph,
            output: &mut actual,
            frames: 64,
            pts_ns: 123_000,
        };
        plan.tick(123_000, &mut backend, &mut [None; 3]).unwrap();
        assert!(expected.data.iter().any(|&byte| byte != 0));
        assert_eq!(actual.data, expected.data);
        assert_eq!((actual.channels, actual.pts), (6, 123_000));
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
            stream: PacketDispatch::Direct(Arc::clone(&stream)),
            portrait_stream: None,
            metrics: Arc::clone(&metrics),
            stop: Arc::clone(&stop),
            error_slot: Arc::clone(&error_slot),
            portrait_error: Arc::new(Mutex::new(None)),
            preview: Arc::new(PreviewSink::new()),
            origin,
        };
        let plan = compile_live_audio(channels).unwrap();
        // Feed the synthetic source through the real audio_worker on its own thread.
        let worker = thread::spawn(move || {
            audio_worker(source, pipeline, session, None, shared, sample_rate, plan)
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

    #[test]
    fn spare_requires_matching_decoder_configuration_and_idr() {
        let sps_pps = [0, 0, 1, 0x67, 100, 0, 31, 0, 0, 1, 0x68, 0x80];
        let idr = [0, 0, 1, 0x65, 0x80];
        let data = [sps_pps.as_slice(), &idr].concat();
        let expected = liucast_codec::video::h264_config_from_keyframe(
            VideoParameters::new(VideoCodec::H264, 64, 36, FrameRate::fps(30)),
            &data,
        )
        .unwrap();
        let verify = |data| {
            let first = EncodedPacket::new(Codec::Video(VideoCodec::H264), 0, data)
                .with_track(1)
                .with_keyframe(true);
            validate_spare_start(&[first], &expected)
        };
        assert!(verify(data.clone()).is_ok());
        assert!(verify(idr.to_vec()).unwrap_err().contains("IDR/SPS/PPS"));
        assert!(verify(sps_pps.to_vec())
            .unwrap_err()
            .contains("IDR/SPS/PPS"));
        let mut incompatible = data;
        incompatible[6] = 32;
        assert!(verify(incompatible)
            .unwrap_err()
            .contains("decoder configuration"));
    }

    #[test]
    fn gpu_probe_requires_a_switch_and_a_second_emitted_frame() {
        let probe = RecoveryProbe::ObserveDeviceError;
        assert!(probe
            .verify(None, 100)
            .unwrap_err()
            .contains("did not observe"));
        assert!(probe
            .verify(Some(99), 100)
            .unwrap_err()
            .contains("after the fallback IDR"));
        assert!(probe.verify(Some(98), 100).is_ok());
    }

    #[test]
    fn injected_gpu_loss_switches_once_and_keeps_frame_timestamps() {
        struct Spare(Vec<u8>, bool);
        impl EncoderSession for Spare {
            fn backend(&self) -> EncoderBackendKind {
                EncoderBackendKind::Vaapi
            }
            fn encode_video(
                &mut self,
                frame: &EncoderVideoFrame,
            ) -> Result<Vec<EncodedPacket>, EncoderError> {
                let first = !std::mem::replace(&mut self.1, true);
                let data = if first {
                    self.0.clone()
                } else {
                    vec![0, 0, 1, 0x41, 0x80]
                };
                Ok(vec![EncodedPacket::new(
                    Codec::Video(VideoCodec::H264),
                    frame.pts,
                    data,
                )
                .with_track(1)
                .with_keyframe(first)])
            }
            fn encode_audio(
                &mut self,
                _: &EncoderAudioBuffer,
            ) -> Result<Vec<EncodedPacket>, EncoderError> {
                unreachable!()
            }
            fn flush(&mut self) -> Result<Vec<EncodedPacket>, EncoderError> {
                Ok(Vec::new())
            }
        }
        let data = vec![
            0, 0, 1, 0x67, 100, 0, 31, 0, 0, 1, 0x68, 0x80, 0, 0, 1, 0x65, 0x80,
        ];
        let expected = liucast_codec::video::h264_config_from_keyframe(
            VideoParameters::new(VideoCodec::H264, 64, 36, FrameRate::fps(30)),
            &data,
        )
        .unwrap();
        let mut primary: Box<dyn EncoderSession> = Box::new(FailingPortraitSession);
        let mut spare = Some(SpareEncoder {
            session: Box::new(Spare(data, false)),
            expected,
        });
        let mut frame = preview_frame(64, 36, PixelFormat::Rgba8, [0; 4]);
        frame.pts = 30;
        let (packets, switched) =
            encode_with_recovery(&mut primary, &mut spare, &frame, false).unwrap();
        assert!(switched && spare.is_none() && packets[0].keyframe);
        assert_eq!(packets[0].pts, 30);
        frame.pts = 60;
        let (packets, switched) =
            encode_with_recovery(&mut primary, &mut spare, &frame, false).unwrap();
        assert!(!switched && !packets[0].keyframe);
        assert_eq!(packets[0].pts, 60);
    }

    #[test]
    fn simulcast_delivery_gate_rejects_a_missing_or_idle_destination() {
        let twitch = OutputStats {
            id: SIMULCAST_TWITCH_ID,
            packets_sent: 2,
            audio_packets_sent: 1,
            video_packets_sent: 1,
            sent_av_on_same_connection: true,
            ..OutputStats::default()
        };
        let mut youtube = OutputStats {
            id: SIMULCAST_YOUTUBE_ID,
            ..OutputStats::default()
        };
        assert!(ensure_simulcast_delivery(std::slice::from_ref(&twitch))
            .unwrap_err()
            .contains("youtube"));
        assert!(ensure_simulcast_delivery(&[twitch.clone(), youtube.clone()]).is_err());
        youtube.packets_sent = 3;
        youtube.video_packets_sent = 3;
        assert!(ensure_simulcast_delivery(&[twitch.clone(), youtube.clone()]).is_err());
        youtube.packets_sent += 1;
        youtube.audio_packets_sent = 1;
        assert!(ensure_simulcast_delivery(&[twitch.clone(), youtube.clone()]).is_err());
        youtube.sent_av_on_same_connection = true;
        assert!(ensure_simulcast_delivery(&[twitch, youtube]).is_ok());
        assert!(
            parse_record_live_options(&["--require-simulcast-delivery".into()])
                .unwrap_err()
                .contains("requires --simulcast")
        );
    }

    #[test]
    fn simulcast_requires_both_keys_and_rejects_raw_or_pcm_inputs() {
        use liucast_platform::{PlatformCredentialStore, PlatformKind};
        let store = liucast_secrets::MemorySecretStore::default();
        let creds = PlatformCredentialStore::new(&store);
        creds.save(PlatformKind::Twitch, "test-twitch").unwrap();
        assert!(simulcast_destinations(&store).is_err());
        creds.save(PlatformKind::YouTube, "test-youtube").unwrap();
        let destinations = simulcast_destinations(&store).unwrap();
        assert!(destinations
            .iter()
            .all(|destination| destination.url.starts_with("rtmps://")));
        assert_eq!(
            destinations
                .iter()
                .map(|destination| destination.key.as_str())
                .collect::<Vec<_>>(),
            ["test-twitch", "test-youtube"]
        );
        assert!(parse_args(&["--simulcast", "--audio-codec", "pcm"]).is_err());
        assert!(parse_args(&[
            "--simulcast",
            "--video-source",
            "synthetic",
            "--width",
            "64",
            "--height",
            "36"
        ])
        .is_err());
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

    struct PausedPortraitSession {
        started: mpsc::SyncSender<()>,
        release: mpsc::Receiver<()>,
        timestamps: Arc<Mutex<Vec<i64>>>,
    }

    impl EncoderSession for PausedPortraitSession {
        fn backend(&self) -> EncoderBackendKind {
            EncoderBackendKind::Vaapi
        }

        fn encode_video(
            &mut self,
            frame: &EncoderVideoFrame,
        ) -> Result<Vec<EncodedPacket>, EncoderError> {
            let first = self.timestamps.lock().unwrap().is_empty();
            if first {
                self.started.send(()).unwrap();
                self.release
                    .recv_timeout(Duration::from_secs(2))
                    .map_err(|error| EncoderError::Backend(error.to_string()))?;
            }
            self.timestamps.lock().unwrap().push(frame.pts);
            Ok(Vec::new())
        }

        fn encode_audio(
            &mut self,
            _audio: &EncoderAudioBuffer,
        ) -> Result<Vec<EncodedPacket>, EncoderError> {
            Err(EncoderError::Backend("portrait audio unused".into()))
        }

        fn flush(&mut self) -> Result<Vec<EncodedPacket>, EncoderError> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn portrait_worker_is_bounded_nonblocking_and_drains_in_timestamp_order() {
        let mut config = OutputConfig::new(1, "test", Canvas::new(64, 36, 30));
        config.transport = TransportKind::File;
        let packets = Arc::new(Mutex::new(Vec::new()));
        let stream = Arc::new(Mutex::new(
            MultiStream::start(vec![(config, Box::new(CollectAudioSink(packets)))]).unwrap(),
        ));
        let shared = WorkerShared {
            stream: PacketDispatch::Direct(Arc::clone(&stream)),
            portrait_stream: Some(PacketDispatch::Direct(stream)),
            metrics: Arc::new(Mutex::new(PipelineMetrics::default())),
            stop: Arc::new(AtomicBool::new(false)),
            error_slot: Arc::new(Mutex::new(None)),
            portrait_error: Arc::new(Mutex::new(None)),
            preview: Arc::new(PreviewSink::new()),
            origin: Instant::now(),
        };
        let timestamps = Arc::new(Mutex::new(Vec::new()));
        let (started, ready) = mpsc::sync_channel(1);
        let (release, gate) = mpsc::sync_channel(1);
        let metrics = Arc::new(Mutex::new(PipelineMetrics::default()));
        let lane = PortraitVideoLane {
            session: Box::new(PausedPortraitSession {
                started,
                release: gate,
                timestamps: Arc::clone(&timestamps),
            }),
            compositor: Compositor::new(CompositeConfig {
                width: 64,
                height: 36,
                ..CompositeConfig::default()
            })
            .unwrap(),
            nv12: vec![0; 64 * 36 * 3 / 2],
            metrics: Arc::clone(&metrics),
            width: 64,
            height: 36,
        };
        let mut worker = PortraitVideoWorker::start(lane, &shared).unwrap();
        worker.submit(
            preview_frame(64, 36, PixelFormat::Rgba8, [128; 4]),
            0,
            shared.origin,
        );
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        worker.submit(
            preview_frame(64, 36, PixelFormat::Rgba8, [128; 4]),
            33_000_000,
            shared.origin,
        );
        worker.submit(
            preview_frame(64, 36, PixelFormat::Rgba8, [128; 4]),
            66_000_000,
            shared.origin,
        );
        assert_eq!(metrics.lock().unwrap().capture_skipped, 1);
        assert!(
            timestamps.lock().unwrap().is_empty(),
            "encoder must still be paused"
        );
        release.send(()).unwrap();
        worker.finish();
        assert_eq!(*timestamps.lock().unwrap(), vec![0, 33_000_000]);
        assert!(shared.portrait_error.lock().unwrap().is_none());
        assert!(shared.error_slot.lock().unwrap().is_none());
        assert!(!shared.stop.load(Ordering::Acquire));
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
            stream: PacketDispatch::Direct(Arc::clone(&stream)),
            portrait_stream: None,
            metrics: Arc::new(Mutex::new(PipelineMetrics::default())),
            stop: Arc::clone(&stop),
            error_slot: Arc::clone(&error_slot),
            portrait_error: Arc::clone(&portrait_error),
            preview: Arc::new(PreviewSink::new()),
            origin,
        };

        let worker = thread::spawn(move || {
            video_worker(
                source,
                session,
                Some(portrait),
                None,
                shared,
                fps,
                VideoStages::default(),
            )
        });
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
            PixelFormat::Rgba8 | PixelFormat::Bgra8 | PixelFormat::Bgrx8 | PixelFormat::Rgbx8 => {
                (width * height * 4) as usize
            }
            PixelFormat::Nv12 | PixelFormat::Yuv420p => (width * height * 3 / 2) as usize,
            PixelFormat::P010 => (width * height * 3) as usize,
        };
        let mut data = vec![0_u8; bytes];
        match format {
            PixelFormat::Rgba8 | PixelFormat::Bgra8 | PixelFormat::Bgrx8 | PixelFormat::Rgbx8 => {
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
            PixelFormat::P010 => {
                let y_plane = (width * height) as usize * 2;
                for sample in data[..y_plane].as_chunks_mut::<2>().0 {
                    sample[0] = 0;
                    sample[1] = color[0];
                }
                for sample in data[y_plane..].as_chunks_mut::<2>().0 {
                    sample[0] = 0;
                    sample[1] = color[1];
                }
            }
        }
        RawVideoFrame {
            width,
            height,
            format,
            stride: match format {
                PixelFormat::Rgba8
                | PixelFormat::Bgra8
                | PixelFormat::Bgrx8
                | PixelFormat::Rgbx8 => (width * 4) as usize,
                PixelFormat::Nv12 | PixelFormat::Yuv420p => width as usize,
                PixelFormat::P010 => (width * 2) as usize,
            },
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 1_000_000_000,
            data,
        }
    }

    #[test]
    fn preview_sink_skips_contended_slots_and_recovers_on_the_next_sample() {
        let sink = PreviewSink::new();
        let frame = preview_frame(4, 4, PixelFormat::Rgba8, [255, 0, 0, 255]);
        let guard = sink.landscape.lock().unwrap();
        sink.publish_frame(CANVAS_LANDSCAPE, &frame, 1);
        drop(guard);
        let update = sink.take_latest();
        assert!(update.frames.is_empty());
        assert!(update.health.saturated);
        let guard = sink.thumbnails.lock().unwrap();
        sink.publish_frame(CANVAS_LANDSCAPE, &frame, 2);
        sink.publish_audio(0.5, 2);
        drop(guard);
        let pending = sink.take_latest();
        assert_eq!(pending.frames.len(), 1);
        assert!(pending.thumbnails.is_empty());
        assert!(pending.health.saturated);
        sink.publish_frame(CANVAS_LANDSCAPE, &frame, 2 + PREVIEW_INTERVAL_NS);
        let update = sink.take_latest();
        assert_eq!(update.thumbnails[0].0, PREVIEW_SCREEN_NODE);
        assert!(!update.health.saturated);
    }

    #[test]
    fn preview_sink_downscales_all_pixel_formats_and_swaps_buffers() {
        let sink = PreviewSink::new();
        // RGBA red -> 0x00ff0000 after box-average downscale of a solid frame.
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

    fn parse_args(arguments: &[&str]) -> Result<RecordLiveOptions, String> {
        let owned: Vec<String> = arguments.iter().map(|value| (*value).to_string()).collect();
        parse_record_live_options(&owned)
    }

    fn temporary_cube(text: &str) -> PathBuf {
        let path = temporary_output_path().with_extension("cube");
        std::fs::write(&path, text).unwrap();
        path
    }

    fn identity_cube_3d() -> String {
        // Entries ordered `((b * N + g) * N + r)` (red fastest), identity map.
        "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n".into()
    }

    fn channel_swap_cube_3d() -> String {
        // Maps grid `(r, g, b)` to output `(b, g, r)`.
        "LUT_3D_SIZE 2\n0 0 0\n0 0 1\n0 1 0\n0 1 1\n1 0 0\n1 0 1\n1 1 0\n1 1 1\n".into()
    }

    /// Builds a filter chain from CLI flags only (no active graph nodes), so
    /// defaults come from the flags instead of the preset's COLOR/TRAMA node.
    fn chain_from_flags(arguments: &[&str], rgb_filters_supported: bool) -> FilterChain {
        let options = parse_args(arguments).unwrap();
        let graph = Graph::preset_local_mkv_1min();
        FilterChain::build(&options, &graph, &[], rgb_filters_supported).unwrap()
    }

    #[test]
    fn live_filter_dag_keys_before_a_channel_swapping_lut() {
        let path = temporary_cube(&channel_swap_cube_3d());
        let mut chain = chain_from_flags(
            &["--lut", path.to_str().unwrap(), "--chroma-key", "#FF0000"],
            true,
        );
        std::fs::remove_file(path).unwrap();
        let mut frame = preview_frame(2, 2, PixelFormat::Rgba8, [255, 0, 0, 255]);
        let sink = PreviewSink::new();
        sink.store_thumbnail(25, &frame);
        chain
            .apply_with_tap(
                &mut frame,
                Some(&|kernel, frame| {
                    let node = match kernel {
                        Kernel::KeyAlpha => 26,
                        Kernel::Lut3d => 27,
                        other => panic!("unexpected preview tap: {other:?}"),
                    };
                    sink.store_thumbnail(node, frame);
                }),
            )
            .unwrap();
        let thumbnails = sink.take_latest().thumbnails;
        assert_eq!(
            thumbnails.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            [25, 26, 27]
        );
        assert_eq!(thumbnails[0].1.pixels[0], 0x00ff_0000);
        assert!(thumbnails[2].1.pixels[0] & 0xff > thumbnails[2].1.pixels[0] >> 16);
        assert_eq!(
            frame.data[3], 0,
            "red must be keyed before swapping to blue"
        );
        assert_eq!(
            chain
                .plan
                .as_ref()
                .unwrap()
                .steps()
                .iter()
                .map(|step| step.kernel)
                .collect::<Vec<_>>(),
            [Kernel::VideoSource, Kernel::KeyAlpha, Kernel::Lut3d]
        );
    }

    #[test]
    fn live_filter_dag_keys_padded_capture_without_replacing_the_buffer() {
        let mut chain = chain_from_flags(&["--chroma-key", "#FF0000"], true);
        for (input, output, pixel) in [
            (PixelFormat::Bgrx8, PixelFormat::Bgra8, [0, 0, 255, 123]),
            (PixelFormat::Rgbx8, PixelFormat::Rgba8, [255, 0, 0, 123]),
        ] {
            let mut frame = preview_frame(2, 2, input, pixel);
            let allocation = frame.data.as_ptr();
            chain.apply(&mut frame).unwrap();
            assert_eq!(frame.data.as_ptr(), allocation);
            assert_eq!(frame.format, output);
            assert!(frame
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[3] == 0));
        }
    }

    #[test]
    fn live_filter_dag_key_failure_preserves_dry_frame_and_recovers() {
        let mut chain = chain_from_flags(&["--chroma-key", "#FF0000"], true);
        let mut frame = preview_frame(2, 2, PixelFormat::Rgbx8, [255, 0, 0, 255]);
        let dry = frame.data.clone();
        let stride = frame.stride;
        frame.stride = 4;

        chain.apply(&mut frame).unwrap();
        assert!(chain.degraded(&frame));
        assert!(!chain.key_active());
        assert_eq!(frame.format, PixelFormat::Rgbx8);
        assert_eq!(frame.data, dry);
        chain.flatten_keyed(&mut frame).unwrap();
        assert_eq!(frame.data, dry);

        frame.stride = stride;
        chain.apply(&mut frame).unwrap();
        assert!(!chain.degraded(&frame));
        assert!(chain.key_active());
        assert_eq!(frame.data[3], 0);
    }

    #[test]
    fn live_filter_dag_lut_failure_preserves_key_and_recovers_next_frame() {
        let path = temporary_cube(&channel_swap_cube_3d());
        let mut chain = chain_from_flags(
            &["--lut", path.to_str().unwrap(), "--chroma-key", "#FF0000"],
            true,
        );
        std::fs::remove_file(path).unwrap();
        let lut = chain.lut.take();
        let mut frame = preview_frame(2, 2, PixelFormat::Rgba8, [255, 0, 0, 255]);
        chain.apply(&mut frame).unwrap();
        assert!(chain.degraded(&frame));
        assert_eq!(frame.data[3], 0);
        let mut flat = frame.clone();
        chain.flatten_keyed(&mut flat).unwrap();
        assert_eq!(&flat.data[..4], &[0, 0, 0, 255]);

        chain.lut = lut;
        let mut next = preview_frame(2, 2, PixelFormat::Rgba8, [255, 0, 0, 255]);
        chain.apply(&mut next).unwrap();
        assert!(!chain.degraded(&next));
        assert_eq!(next.data[3], 0);
        assert_ne!(next.data, frame.data);
    }

    #[test]
    fn preview_dag_adopts_prepared_filters_only_at_frame_boundary() {
        let graph = Graph::preset_local_mkv_1min();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let bindings = preview_overlay_bindings(&graph, &plan).unwrap();
        let before =
            prepare_preview_chain(&graph, &parse_args(&[]).unwrap(), 1, &bindings).unwrap();
        let after = prepare_preview_chain(
            &graph,
            &parse_args(&["--chroma-key", "#FF0000"]).unwrap(),
            1,
            &bindings,
        )
        .unwrap();
        assert!(
            prepare_preview_chain(&graph, &parse_args(&[]).unwrap(), u64::MAX, &bindings).is_err()
        );
        let (mut control, mut frames) = frame_exchange(before);
        assert!(control.publish(Box::new(after)).is_ok());
        let red = || preview_frame(2, 2, PixelFormat::Rgba8, [255, 0, 0, 255]);
        let mut old = red();
        frames.active_mut().apply(&mut old).unwrap();
        assert_eq!(old.data[3], 255);
        assert!(frames.begin_frame());
        let mut new = red();
        frames.active_mut().apply(&mut new).unwrap();
        assert_eq!(new.data[3], 0);
        assert!(control.reclaim());
    }

    #[test]
    fn preview_rewire_follows_rgb_route_at_the_frame_boundary() {
        let path = temporary_cube(&channel_swap_cube_3d());
        let mut graph = Graph::preset_local_mkv_1min();
        let key = graph
            .add_node(NodeKind::Filter(FilterKind::ChromaKey), 0, 0, None)
            .unwrap();
        let lut = graph
            .add_node(NodeKind::Filter(FilterKind::Lut), 0, 0, None)
            .unwrap();
        let options =
            parse_args(&["--lut", path.to_str().unwrap(), "--chroma-key", "#FF0000"]).unwrap();
        assert!(graph.disconnect(1, 0, 3, 0));
        graph.connect(1, 0, key, 0).unwrap();
        graph.connect(key, 0, lut, 0).unwrap();
        graph.connect(lut, 0, 3, 0).unwrap();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let bindings = preview_overlay_bindings(&graph, &plan).unwrap();
        let before = prepare_preview_chain(&graph, &options, 1, &bindings).unwrap();

        assert!(graph.disconnect(1, 0, key, 0));
        assert!(graph.disconnect(key, 0, lut, 0));
        assert!(graph.disconnect(lut, 0, 3, 0));
        graph.connect(1, 0, lut, 0).unwrap();
        graph.connect(lut, 0, key, 0).unwrap();
        graph.connect(key, 0, 3, 0).unwrap();
        let after = prepare_preview_chain(&graph, &options, 1, &bindings).unwrap();
        std::fs::remove_file(path).unwrap();
        let (mut control, mut frames) = frame_exchange(before);
        assert!(control.publish(Box::new(after)).is_ok());
        let mut red = preview_frame(2, 2, PixelFormat::Rgba8, [255, 0, 0, 255]);
        let mut next = red.clone();
        frames.active_mut().apply(&mut red).unwrap();
        assert_eq!(red.data[3], 0);
        assert!(frames.begin_frame());
        frames.active_mut().apply(&mut next).unwrap();
        assert_eq!(next.data[3], 255);
    }

    #[test]
    fn preview_rewire_drops_disconnected_color_stage_without_mutating_graph() {
        let mut graph = Graph::preset_local_mkv_1min();
        let options = parse_args(&[]).unwrap();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let bindings = preview_overlay_bindings(&graph, &plan).unwrap();
        let before = prepare_preview_chain(&graph, &options, 1, &bindings).unwrap();
        assert_ne!(before.encoder_effects(), PixelEffects::NONE);
        assert!(graph.disconnect(3, 0, 4, 0));
        assert!(graph.disconnect(3, 0, 6, 0));
        graph.connect(1, 0, 4, 0).unwrap();
        graph.connect(1, 0, 6, 0).unwrap();
        let after = prepare_preview_chain(&graph, &options, 1, &bindings).unwrap();
        assert!(graph.edge_exists(1, 0, 3, 0));
        assert_eq!(after.encoder_effects(), PixelEffects::NONE);
    }

    #[test]
    fn program_cut_preserves_encoder_contract_and_switches_at_frame_boundary() {
        let graph = Graph::preset_local_mkv_1min();
        let options = RecordLiveOptions {
            program_graph: Some(graph.clone()),
            ..Default::default()
        };
        let gate = pipeline_graph_gate(&options).unwrap();
        let initial = FilterChain::build(&options, &graph, &gate.plan.active_order, true).unwrap();
        let color = initial.color_info;
        let effects = initial.encoder_effects();
        let (control, mut frames) = frame_exchange(Some(initial));
        let mut cut = ProgramCut {
            control,
            format: PixelFormat::Rgba8,
            color,
            effects,
            lanes: (gate.record_active, gate.portrait_active),
            sources: active_cut_sources(&gate),
            video_binding: program_video_binding(&graph, 1).unwrap(),
            portrait_enabled: false,
            overlay: preview_overlay_bindings(&graph, &gate.plan),
        };
        let flags = |flags: &[&str]| {
            flags
                .iter()
                .map(|flag| (*flag).to_owned())
                .collect::<Vec<_>>()
        };
        assert!(cut
            .prepare(&flags(&["--transfer", "pq"]), graph.clone())
            .is_err());
        let mut retargeted = graph.clone();
        retargeted
            .set_node_param(1, "source", "other-screen")
            .unwrap();
        assert!(cut
            .prepare(&[], retargeted)
            .err()
            .unwrap()
            .contains("fuente de video"));
        let mut unrelated = graph.clone();
        let key = unrelated
            .add_node(NodeKind::Filter(FilterKind::ChromaKey), 0, 0, None)
            .unwrap();
        assert!(unrelated.disconnect(3, 0, 6, 0));
        unrelated.connect(3, 0, key, 0).unwrap();
        unrelated.connect(key, 0, 6, 0).unwrap();
        assert!(!cut.prepare(&[], unrelated.clone()).unwrap().0.key_active());
        cut.portrait_enabled = true;
        assert!(cut
            .prepare(&[], unrelated)
            .err()
            .unwrap()
            .contains("rutas RGB distintas"));
        cut.portrait_enabled = false;
        assert!(!frames.begin_frame());
        let lut_file = temporary_cube(&channel_swap_cube_3d());
        let mut rewired = graph.clone();
        let lut = rewired
            .add_node(NodeKind::Filter(FilterKind::Lut), 0, 0, None)
            .unwrap();
        let key = rewired
            .add_node(NodeKind::Filter(FilterKind::ChromaKey), 0, 0, None)
            .unwrap();
        rewired
            .set_node_param(lut, "lut_file", lut_file.to_str().unwrap())
            .unwrap();
        rewired.set_node_param(key, "key_color", "#FF0000").unwrap();
        assert!(rewired.disconnect(1, 0, 3, 0));
        rewired.connect(1, 0, lut, 0).unwrap();
        rewired.connect(lut, 0, key, 0).unwrap();
        rewired.connect(key, 0, 3, 0).unwrap();
        let mut ordered = cut.prepare(&[], rewired).unwrap().0;
        std::fs::remove_file(lut_file).unwrap();
        let mut red = preview_frame(2, 2, PixelFormat::Rgba8, [255, 0, 0, 255]);
        ordered.apply(&mut red).unwrap();
        assert_eq!(&red.data[..4], &[0, 0, 255, 255]);
        let replacement = cut
            .prepare(&flags(&["--chroma-key", "#FF0000"]), graph)
            .unwrap();
        cut.publish(replacement).unwrap();
        assert!(!cut.can_publish());
        assert!(!frames.active_mut().as_ref().unwrap().key_active());
        assert!(frames.begin_frame());
        let mut frame = preview_frame(2, 2, PixelFormat::Rgba8, [255, 0, 0, 255]);
        frames
            .active_mut()
            .as_mut()
            .unwrap()
            .apply(&mut frame)
            .unwrap();
        assert_eq!(frame.data[3], 0);
        cut.reclaim();
        assert!(cut.can_publish());
    }

    #[test]
    fn parser_accepts_video_filter_flags_and_rejects_bad_values() {
        let cube = temporary_cube(&identity_cube_3d());
        let cube_flag = cube.to_string_lossy().into_owned();
        let options = parse_args(&[
            "--lut",
            &cube_flag,
            "--lut-intensity",
            "75",
            "--lut-space-in",
            "log",
            "--lut-space-out",
            "rec709",
            "--lut-order",
            "despues",
            "--lut-tetra",
            "no",
            "--chroma-key",
            "#00B140",
            "--key-similarity",
            "30",
            "--key-smoothness",
            "40",
            "--key-spill",
            "50",
            "--key-luma-preserve",
            "60",
            "--key-clip-black",
            "5",
            "--key-clip-white",
            "200",
            "--key-mask-view",
            "si",
            "--luma-key",
            "si",
            "--luma-threshold",
            "25",
            "--transfer",
            "pq",
            "--colorspace",
            "bt2020",
            "--range",
            "completo",
            "--dither",
            "no",
            "--noise",
            "si",
            "--bayer",
            "8x8",
        ])
        .unwrap();
        assert_eq!(options.lut.as_deref(), Some(cube.as_path()));
        assert_eq!(options.lut_intensity, Some(75));
        assert_eq!(options.lut_space_in, Some(0));
        assert_eq!(options.lut_space_out, Some(1));
        assert_eq!(options.lut_order_after, Some(true));
        assert_eq!(options.lut_tetrahedral, Some(false));
        assert_eq!(options.chroma_key.as_ref().unwrap().key_color, [0, 177, 64]);
        assert_eq!(options.key_similarity, Some(30));
        assert_eq!(options.key_smoothness, Some(40));
        assert_eq!(options.key_spill, Some(50));
        assert_eq!(options.key_luma_preserve, Some(60));
        assert_eq!(options.key_clip_black, Some(5));
        assert_eq!(options.key_clip_white, Some(200));
        assert_eq!(options.key_mask_view, Some(true));
        assert_eq!(options.luma_key, Some(true));
        assert_eq!(options.luma_threshold, Some(25));
        assert_eq!(options.transfer, Some(TransferFunction::Pq));
        assert_eq!(options.colorspace, Some(1));
        assert_eq!(options.range, Some(1));
        assert_eq!(options.dither, Some(false));
        assert_eq!(options.noise, Some(true));
        assert_eq!(options.bayer, Some(1));

        // Named presets and bare hex colors.
        for key in ["green", "verde", "blue", "azul"] {
            let parsed = parse_args(&["--chroma-key", key]).unwrap();
            assert!(parsed.chroma_key.is_some(), "{key}");
        }
        let blue = parse_args(&["--chroma-key", "blue"]).unwrap();
        assert_eq!(blue.chroma_key.unwrap().key_color, [0, 71, 187]);
        let hex = parse_args(&["--chroma-key", "00FF00"]).unwrap();
        assert_eq!(hex.chroma_key.unwrap().key_color, [0, 255, 0]);
        assert!(parse_args(&["--chroma-key", "zzz"]).is_err());
        assert!(parse_args(&["--chroma-key", "#12345"]).is_err());

        // Malformed values fail deterministically.
        let bad_cases: &[&[&str]] = &[
            &["--lut-intensity", "101"],
            &["--luma-threshold", "101"],
            &["--key-similarity", "101"],
            &["--key-smoothness", "101"],
            &["--key-spill", "101"],
            &["--key-luma-preserve", "101"],
            &["--key-mask-view", "quizas"],
            &["--lut-order", "en-medio"],
            &["--lut-space-in", "xyz"],
            &["--lut-space-out", "xyz"],
            &["--lut-tetra", "quizas"],
            &["--transfer", "xyz"],
            &["--colorspace", "xyz"],
            &["--range", "xyz"],
            &["--dither", "quizas"],
            &["--noise", "quizas"],
            &["--bayer", "16x16"],
            &["--key-clip-black", "10", "--key-clip-white", "10"],
            &["--key-clip-black", "200", "--key-clip-white", "100"],
        ];
        for bad in bad_cases {
            assert!(parse_args(bad).is_err(), "{bad:?} should fail");
        }

        // Missing file or malformed `.cube` fails at parse with the flag name.
        let missing = parse_args(&["--lut", "/nonexistent/liucast-lut.cube"]).unwrap_err();
        assert!(missing.contains("--lut"), "{missing}");
        let broken = temporary_cube("LUT_3D_SIZE 2\n0 0 0\n");
        let broken_flag = broken.to_string_lossy().into_owned();
        let error = parse_args(&["--lut", &broken_flag]).unwrap_err();
        assert!(error.contains("--lut"), "{error}");

        let _ = std::fs::remove_file(&cube);
        let _ = std::fs::remove_file(&broken);
    }

    #[test]
    fn filter_chain_applies_identity_and_swap_luts_in_place() {
        let identity = temporary_cube(&identity_cube_3d());
        let identity_flag = identity.to_string_lossy().into_owned();
        let mut chain = chain_from_flags(&["--lut", &identity_flag], true);
        assert!(chain.is_active());
        assert!(chain.lut.is_some());
        let mut frame = preview_frame(4, 2, PixelFormat::Rgba8, [10, 20, 30, 255]);
        let original = frame.data.clone();
        chain.apply(&mut frame).unwrap();
        assert_eq!(frame.data, original, "identity LUT must not alter bits");
        let _ = std::fs::remove_file(&identity);

        // Swap LUT exchanges red and blue; 50% intensity blends halfway.
        let swap = temporary_cube(&channel_swap_cube_3d());
        let swap_flag = swap.to_string_lossy().into_owned();
        let mut chain = chain_from_flags(&["--lut", &swap_flag], true);
        chain.apply(&mut frame).unwrap();
        assert_eq!(&frame.data[..4], &[30, 20, 10, 255]);
        let mut half = preview_frame(2, 2, PixelFormat::Rgba8, [10, 20, 30, 255]);
        let mut chain = chain_from_flags(&["--lut", &swap_flag, "--lut-intensity", "50"], true);
        chain.apply(&mut half).unwrap();
        assert_eq!(&half.data[..4], &[20, 20, 20, 255]);
        // A 4-byte BGRA frame round-trips through the same channels.
        let mut bgra = preview_frame(2, 2, PixelFormat::Bgra8, [30, 20, 10, 255]);
        let mut chain = chain_from_flags(&["--lut", &swap_flag], true);
        chain.apply(&mut bgra).unwrap();
        assert_eq!(&bgra.data[..4], &[10, 20, 30, 255]);
        let _ = std::fs::remove_file(&swap);
    }

    #[test]
    fn filter_chain_applies_chroma_key_luma_key_and_flattens_to_opaque_black() {
        let mut chain = chain_from_flags(&["--chroma-key", "green"], true);
        assert!(chain.is_active());
        assert!(chain.key_active());
        // Key color goes fully transparent; red subject stays opaque.
        let mut green = preview_frame(4, 2, PixelFormat::Rgba8, [0, 177, 64, 255]);
        chain.apply(&mut green).unwrap();
        assert!(
            green
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[3] == 0),
            "green screen must be keyed out"
        );
        chain.flatten_keyed(&mut green).unwrap();
        assert!(green
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [0, 0, 0, 255]));
        let mut red = preview_frame(4, 2, PixelFormat::Rgba8, [255, 0, 0, 255]);
        chain.apply(&mut red).unwrap();
        assert!(red
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[3] == 255));
        chain.flatten_keyed(&mut red).unwrap();
        assert!(red
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [255, 0, 0, 255]));

        // BGRX8 input is expanded to BGRA8 before the key runs.
        let mut bgrx = preview_frame(2, 2, PixelFormat::Bgrx8, [64, 177, 0, 0]);
        let mut chain = chain_from_flags(&["--chroma-key", "green"], true);
        chain.apply(&mut bgrx).unwrap();
        assert_eq!(bgrx.format, PixelFormat::Bgra8);
        assert!(bgrx.data.iter().skip(3).step_by(4).all(|alpha| *alpha == 0));

        // Mask view draws the matte opaque and is not flattened.
        let mut chain = chain_from_flags(&["--chroma-key", "green", "--key-mask-view", "si"], true);
        assert!(chain.is_active());
        assert!(!chain.key_active());
        let mut mask = preview_frame(2, 2, PixelFormat::Rgba8, [0, 177, 64, 255]);
        chain.apply(&mut mask).unwrap();
        assert!(mask
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [0, 0, 0, 255]));
        let before = mask.data.clone();
        chain.flatten_keyed(&mut mask).unwrap();
        assert_eq!(mask.data, before);

        // Luma key removes the dark red subject only when enabled.
        let mut chain = chain_from_flags(
            &[
                "--chroma-key",
                "green",
                "--luma-key",
                "si",
                "--luma-threshold",
                "60",
            ],
            true,
        );
        let mut red = preview_frame(2, 2, PixelFormat::Rgba8, [255, 0, 0, 255]);
        chain.apply(&mut red).unwrap();
        assert!(red.data.iter().skip(3).step_by(4).all(|alpha| *alpha == 0));
        let mut plain = chain_from_flags(&["--chroma-key", "green"], true);
        let mut red = preview_frame(2, 2, PixelFormat::Rgba8, [255, 0, 0, 255]);
        plain.apply(&mut red).unwrap();
        assert!(red
            .data
            .iter()
            .skip(3)
            .step_by(4)
            .all(|alpha| *alpha == 255));
    }

    #[test]
    fn filter_chain_degrades_honestly_on_planar_frames() {
        let mut chain = chain_from_flags(
            &[
                "--chroma-key",
                "green",
                "--lut-order",
                "despues",
                "--dither",
                "si",
            ],
            false,
        );
        assert!(!chain.rgb_filters_supported);
        assert_eq!(chain.effects.dither, Some(BayerSize::S4));
        // Planar capture disables the post-LUT effect split: the encoder keeps
        // the fused effects.
        assert_eq!(chain.encoder_effects(), chain.effects);
        let mut nv12 = preview_frame(4, 4, PixelFormat::Nv12, [100, 128, 128, 0]);
        let before = nv12.data.clone();
        chain.apply(&mut nv12).unwrap();
        assert_eq!(nv12.data, before, "NV12 must not be touched by LUT/key");
        chain.flatten_keyed(&mut nv12).unwrap();
        assert_eq!(nv12.data, before);

        // Even with 4-byte capture allowed, a planar frame is skipped safely.
        let mut chain = chain_from_flags(&["--chroma-key", "green"], true);
        assert!(chain.rgb_filters_supported);
        let mut nv12 = preview_frame(4, 4, PixelFormat::Nv12, [100, 128, 128, 0]);
        let before = nv12.data.clone();
        chain.apply(&mut nv12).unwrap();
        assert_eq!(nv12.data, before);
    }

    #[test]
    fn filter_chain_lut_order_despues_moves_effects_out_of_the_encoder() {
        let identity = temporary_cube(&identity_cube_3d());
        let flag = identity.to_string_lossy().into_owned();

        let antes = chain_from_flags(&["--lut", &flag, "--dither", "si"], true);
        assert!(!antes.lut_order_after);
        assert_eq!(antes.effects.dither, Some(BayerSize::S4));
        assert_eq!(antes.encoder_effects(), antes.effects);

        let despues = chain_from_flags(
            &["--lut", &flag, "--lut-order", "despues", "--dither", "si"],
            true,
        );
        assert!(despues.lut_order_after);
        assert_eq!(despues.effects.dither, Some(BayerSize::S4));
        assert_eq!(despues.encoder_effects(), PixelEffects::NONE);
        // Applying the chain still works: the effects plane runs on RGB and
        // the identity LUT keeps the dithered values within one LSB.
        let mut frame = preview_frame(4, 2, PixelFormat::Rgba8, [128, 128, 128, 255]);
        despues.clone().apply(&mut frame).unwrap();
        for (channel, value) in frame.data[..3].iter().enumerate() {
            let delta = i32::from(*value) - 128;
            assert!(delta.abs() <= 1, "channel {channel} delta {delta}");
        }
        let _ = std::fs::remove_file(&identity);
    }

    #[test]
    fn filter_chain_reads_graph_node_params_and_cli_wins() {
        let active = vec![1_u64, 2, 3, 5, 4, 6];
        let mut graph = Graph::preset_local_mkv_1min();
        graph.set_node_param(3, "colorspace", "1").unwrap();
        graph.set_node_param(3, "range", "1").unwrap();
        graph.set_node_param(3, "transfer", "1").unwrap();
        graph.set_node_param(3, "bayer", "1").unwrap();
        graph.set_node_param(3, "noise", "false").unwrap();
        let options = parse_args(&[]).unwrap();
        let chain = FilterChain::build(&options, &graph, &active, true).unwrap();
        assert_eq!(chain.color_info.space, ColorSpace::BT2020_FULL);
        assert_eq!(chain.color_info.transfer, TransferFunction::Pq);
        assert_eq!(chain.effects.dither, Some(BayerSize::S8));
        assert!(!chain.effects.noise.enabled);

        // CLI flags override the node parameters.
        let options = parse_args(&[
            "--colorspace",
            "bt709",
            "--range",
            "limitado",
            "--transfer",
            "sdr",
            "--bayer",
            "4x4",
            "--noise",
            "si",
        ])
        .unwrap();
        let chain = FilterChain::build(&options, &graph, &active, true).unwrap();
        assert_eq!(chain.color_info.space, ColorSpace::BT709_LIMITED);
        assert_eq!(chain.color_info.transfer, TransferFunction::Sdr);
        assert_eq!(chain.effects.dither, Some(BayerSize::S4));
        assert!(chain.effects.noise.enabled);

        // The preset COLOR/TRAMA node defaults dither + noise ON.
        let preset = Graph::preset_local_mkv_1min();
        let options = parse_args(&[]).unwrap();
        let chain = FilterChain::build(&options, &preset, &active, true).unwrap();
        assert_eq!(chain.effects.dither, Some(BayerSize::S4));
        assert!(chain.effects.noise.enabled);

        // Bypassing node 3 removes that default; explicit flags still drive the
        // effects and with both off the chain is inactive.
        let mut bypassed = Graph::preset_local_mkv_1min();
        bypassed.set_node_bypass(3, true).unwrap();
        let plan = bypassed
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        assert!(!plan.active_order.contains(&3));
        let options = parse_args(&["--dither", "no", "--noise", "no"]).unwrap();
        let chain = FilterChain::build(&options, &bypassed, &plan.active_order, true).unwrap();
        assert_eq!(chain.effects, PixelEffects::NONE);
        assert!(!chain.is_active());
    }

    #[test]
    fn filter_chain_reads_lut_node_params_and_cli_overrides() {
        let identity = temporary_cube(&identity_cube_3d());
        let swap = temporary_cube(&channel_swap_cube_3d());
        let mut graph = Graph::preset_local_mkv_1min();
        let lut_node = graph
            .add_node(NodeKind::Filter(FilterKind::Lut), 8, 8, Some(1))
            .unwrap();
        graph
            .set_node_param(lut_node, "lut_file", &identity.to_string_lossy())
            .unwrap();
        graph
            .set_node_param(lut_node, "lut_intensity", "50")
            .unwrap();
        graph.set_node_param(lut_node, "lut_order", "1").unwrap();
        graph
            .set_node_param(lut_node, "lut_tetrahedral", "false")
            .unwrap();
        graph.set_node_param(lut_node, "lut_space_in", "0").unwrap();
        let active = vec![lut_node];
        let options = parse_args(&[]).unwrap();
        let chain = FilterChain::build(&options, &graph, &active, true).unwrap();
        let stage = chain.lut.as_ref().expect("LUT stage from node params");
        assert_eq!(stage.intensity, 50);
        assert_eq!(stage.space_in, LutSpace::Log);
        assert_eq!(stage.space_out, LutSpace::Rec709);
        assert!(!stage.tetrahedral);
        assert!(chain.lut_order_after);

        // CLI flags win over the node parameters (swap cube + full intensity +
        // rec709 in/out, undoing the node's Log hint).
        let swap_flag = swap.to_string_lossy().into_owned();
        let options = parse_args(&[
            "--lut",
            &swap_flag,
            "--lut-intensity",
            "100",
            "--lut-space-in",
            "rec709",
            "--lut-space-out",
            "rec709",
            "--lut-order",
            "antes",
            "--lut-tetra",
            "si",
        ])
        .unwrap();
        let chain = FilterChain::build(&options, &graph, &active, true).unwrap();
        let stage = chain.lut.as_ref().unwrap();
        assert_eq!(stage.intensity, 100);
        assert_eq!(stage.space_in, LutSpace::Rec709);
        assert_eq!(stage.space_out, LutSpace::Rec709);
        assert!(stage.tetrahedral);
        assert!(!chain.lut_order_after);
        let mut frame = preview_frame(2, 2, PixelFormat::Rgba8, [10, 20, 30, 255]);
        chain.clone().apply(&mut frame).unwrap();
        assert_eq!(&frame.data[..4], &[30, 20, 10, 255]);

        // An unavailable graph asset bypasses the LUT without killing the pipeline.
        let missing = temporary_output_path().with_extension("missing.cube");
        graph
            .set_node_param(lut_node, "lut_file", &missing.to_string_lossy())
            .unwrap();
        let options = parse_args(&[]).unwrap();
        let mut chain = FilterChain::build(&options, &graph, &active, true).unwrap();
        let mut frame = preview_frame(2, 2, PixelFormat::Rgba8, [10, 20, 30, 255]);
        let original = frame.clone();
        chain.apply(&mut frame).unwrap();
        assert!(chain.lut.is_none());
        assert_eq!(frame, original);

        let _ = std::fs::remove_file(&identity);
        let _ = std::fs::remove_file(&swap);
    }

    #[test]
    fn blood_lut_editor_drives_compiled_preview_and_cut_filter_chain() {
        use liucast_ui_core::{UiCore, UiCoreEvent};
        let path = temporary_cube(&channel_swap_cube_3d());
        let mut core = UiCore::default();
        let original_program = core.snapshot().workspace.program_graph;
        core.apply(UiCoreEvent::PaletteAdd(NodeKind::Filter(FilterKind::Lut)))
            .unwrap();
        let node = core.snapshot().selected_node.unwrap();
        core.apply(UiCoreEvent::DisconnectPort {
            node: 4,
            port: 0,
            out: false,
        })
        .unwrap();
        for (source, target) in [(1, node), (node, 4)] {
            core.apply(UiCoreEvent::BeginLink {
                node: source,
                port: 0,
                out: true,
            })
            .unwrap();
            core.apply(UiCoreEvent::CompleteLink {
                node: target,
                port: 0,
                out: false,
            })
            .unwrap();
        }
        let mut editor = crate::lut_editor::LutEditor::default();
        editor.open(&core).unwrap();
        for ch in path.to_str().unwrap().chars() {
            editor.character(ch).unwrap();
        }
        editor.validate().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while editor.view.as_ref().unwrap().loading {
            assert!(std::time::Instant::now() < deadline);
            editor.poll(&mut core);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(editor.view.as_ref().unwrap().error.is_none());
        assert_eq!(core.snapshot().workspace.program_graph, original_program);
        let graph = core.snapshot().graph;
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        assert!(plan.active_order.contains(&node));
        let options = parse_args(&["--dither", "no", "--noise", "no"]).unwrap();
        let mut chain = FilterChain::build(&options, &graph, &plan.active_order, true).unwrap();
        let mut frame = preview_frame(2, 2, PixelFormat::Rgba8, [10, 20, 30, 255]);
        chain.apply(&mut frame).unwrap();
        assert_eq!(&frame.data[..4], &[30, 20, 10, 255]);
        core.apply(UiCoreEvent::StudioCut).unwrap();
        let program = core.snapshot().workspace.program_graph;
        assert_eq!(program, graph);
        let plan = program
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let mut chain = FilterChain::build(&options, &program, &plan.active_order, true).unwrap();
        let mut frame = preview_frame(2, 2, PixelFormat::Rgba8, [10, 20, 30, 255]);
        chain.apply(&mut frame).unwrap();
        assert_eq!(&frame.data[..4], &[30, 20, 10, 255]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn primary_recording_health_accepts_clean_stats_and_rejects_any_drop() {
        use liucast_stream::DropCounters;

        let clean = OutputStats {
            sent_av_on_same_connection: false,
            audio_packets_sent: 0,
            video_packets_sent: 0,
            id: 1,
            connected: true,
            queued: 0,
            packets_sent: 30,
            bytes_sent: 12_345,
            packets_dropped: 0,
            drop_reasons: DropCounters::default(),
            awaiting_keyframe: false,
            resyncs: 0,
            reconnects: 0,
            bitrate_bps: 0,
            last_error: None,
        };
        assert!(ensure_primary_recording_complete(clean.id, &clean).is_ok());

        // Disk full / write failure: the local sink reports dropped packets and
        // the run must fail instead of printing `record-live: ok`.
        let mut disk_full = clean.clone();
        disk_full.drop_reasons.sink_failed = 367;
        disk_full.packets_dropped = 367;
        let error = ensure_primary_recording_complete(disk_full.id, &disk_full).unwrap_err();
        assert!(error.contains("grabacion incompleta"), "{error}");
        assert!(error.contains("sink_failed=367"), "{error}");

        // A queue overflow on the primary lane is also a lost recording.
        let mut slow = clean.clone();
        slow.drop_reasons.queue_full = 4;
        slow.drop_reasons.awaiting_keyframe = 2;
        slow.packets_dropped = 6;
        let error = ensure_primary_recording_complete(slow.id, &slow).unwrap_err();
        assert!(error.contains("queue_full=4"), "{error}");
        assert!(error.contains("awaiting_keyframe=2"), "{error}");
    }

    #[test]
    fn wired_lut_and_chroma_from_the_program_route_change_preview_pixels() {
        let lut_file = temporary_cube(&channel_swap_cube_3d());
        let mut graph = Graph::preset_local_mkv_1min();
        let lut = graph
            .add_node(NodeKind::Filter(FilterKind::Lut), 0, 0, None)
            .unwrap();
        let key = graph
            .add_node(NodeKind::Filter(FilterKind::ChromaKey), 0, 0, None)
            .unwrap();
        graph
            .set_node_param(lut, "lut_file", lut_file.to_str().unwrap())
            .unwrap();
        graph.set_node_param(key, "key_color", "#FF0000").unwrap();
        assert!(graph.disconnect(1, 0, 3, 0));
        graph.connect(1, 0, key, 0).unwrap();
        graph.connect(key, 0, lut, 0).unwrap();
        graph.connect(lut, 0, 3, 0).unwrap();
        let options = RecordLiveOptions {
            program_graph: Some(graph.clone()),
            ..Default::default()
        };
        let gate = pipeline_graph_gate(&options).unwrap();
        let route = program_video_route(&gate, false).unwrap();
        let mut chain =
            FilterChain::build_with_order(&options, &graph, &route[1..], true, true).unwrap();
        let mut red = preview_frame(2, 2, PixelFormat::Rgba8, [255, 0, 0, 255]);
        chain.apply(&mut red).unwrap();
        chain.flatten_keyed(&mut red).unwrap();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let bindings = preview_overlay_bindings(&graph, &plan).unwrap();
        let mut preview = prepare_preview_chain(&graph, &options, 1, &bindings).unwrap();
        let mut preview_red = preview_frame(2, 2, PixelFormat::Rgba8, [255, 0, 0, 255]);
        preview.apply(&mut preview_red).unwrap();
        preview.flatten_keyed(&mut preview_red).unwrap();
        std::fs::remove_file(lut_file).unwrap();
        assert_eq!(&red.data[..4], &[0, 0, 0, 255]);
        assert_eq!(&preview_red.data[..4], &[0, 0, 0, 255]);
    }

    #[test]
    fn wired_effect_shader_inverts_overlay_pixels() {
        let program = crate::widget_shader::compile("liucast", "invert").unwrap();
        let mut pixels = [[10_u8, 20, 30, 255]];
        liucast_blood::shade_rgba(&program, &mut pixels).unwrap();
        assert_eq!(pixels[0], [245, 235, 225, 255]);
        let mut graph = Graph::preset_local_mkv_1min();
        let effect = graph
            .add_node(
                NodeKind::Widget(liucast_graph::WidgetNodeKind::Effect),
                0,
                0,
                None,
            )
            .unwrap();
        graph.set_node_param(effect, "shader", "invert").unwrap();
        graph
            .set_node_param(effect, "shader_language", "liucast")
            .unwrap();
        assert!(graph.disconnect(5, 0, 4, 2));
        graph.connect(5, 0, effect, 0).unwrap();
        graph.connect(effect, 0, 4, 2).unwrap();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        crate::widget_runtime::validate_shaders(&graph, &plan).unwrap();
        assert!(plan.active_order.contains(&effect));
    }

    #[test]
    fn local_rtmps_emit_receives_encoded_h264_and_aac_from_the_live_pipeline() {
        use liucast_net::tls::test_support::{accept_tls, loopback_identity, Fault};
        use liucast_net::Transport;
        use liucast_rtmp::amf::{decode_amf, encode_amf};
        use liucast_rtmp::{
            AmfValue, RtmpChunkDecoder, RtmpChunkWriter, RtmpMessage, MSG_AUDIO, MSG_COMMAND_AMF0,
            MSG_VIDEO,
        };
        use std::net::TcpListener;

        fn read_exact<T: Transport>(transport: &mut T, mut buffer: &mut [u8]) {
            while !buffer.is_empty() {
                let count = transport.read(buffer).unwrap();
                assert!(count > 0);
                buffer = &mut buffer[count..];
            }
        }
        fn respond<T: Transport>(transport: &mut T, stream_id: u32, values: &[AmfValue]) {
            let mut payload = liucast_encoding::ByteWriter::new();
            encode_amf(values, &mut payload).unwrap();
            let bytes = RtmpChunkWriter::new(128)
                .encode_message(
                    3,
                    &RtmpMessage {
                        type_id: MSG_COMMAND_AMF0,
                        stream_id,
                        timestamp: 0,
                        payload: payload.into_vec(),
                    },
                )
                .unwrap();
            transport.write_all(&bytes).unwrap();
        }

        let identity = loopback_identity(21);
        let roots = vec![identity.root.clone()];
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let mut transport = accept_tls(listener, identity, Fault::None).unwrap();
            let mut c0c1 = [0; 1537];
            read_exact(&mut transport, &mut c0c1);
            let mut s1 = [0; 1536];
            s1[0..4].copy_from_slice(&7_u32.to_be_bytes());
            transport.write_all(&[3]).unwrap();
            transport.write_all(&s1).unwrap();
            transport.write_all(&c0c1[1..]).unwrap();
            let mut c2 = [0; 1536];
            read_exact(&mut transport, &mut c2);
            let mut decoder = RtmpChunkDecoder::new();
            let _connect = decoder.read_message(&mut transport).unwrap();
            respond(
                &mut transport,
                0,
                &[
                    AmfValue::String("_result".into()),
                    AmfValue::Number(1.0),
                    AmfValue::Null,
                    AmfValue::Object(vec![(
                        "code".into(),
                        AmfValue::String("NetConnection.Connect.Success".into()),
                    )]),
                ],
            );
            let _create = decoder.read_message(&mut transport).unwrap();
            respond(
                &mut transport,
                0,
                &[
                    AmfValue::String("_result".into()),
                    AmfValue::Number(2.0),
                    AmfValue::Null,
                    AmfValue::Number(7.0),
                ],
            );
            let publish = decoder.read_message(&mut transport).unwrap();
            let publish_values = decode_amf(&publish.payload).unwrap();
            assert_eq!(publish_values[0], AmfValue::String("publish".into()));
            respond(
                &mut transport,
                7,
                &[
                    AmfValue::String("onStatus".into()),
                    AmfValue::Number(0.0),
                    AmfValue::Null,
                    AmfValue::Object(vec![(
                        "code".into(),
                        AmfValue::String("NetStream.Publish.Start".into()),
                    )]),
                ],
            );
            let chunk_size = decoder.read_message(&mut transport).unwrap();
            assert_eq!(chunk_size.type_id, liucast_rtmp::MSG_SET_CHUNK_SIZE);
            decoder.set_chunk_size(4096);
            let mut video = 0;
            let mut audio = 0;
            loop {
                match decoder.read_message(&mut transport) {
                    Ok(message) if message.type_id == MSG_VIDEO => video += 1,
                    Ok(message) if message.type_id == MSG_AUDIO => audio += 1,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            (video, audio)
        });

        let output = temporary_output_path();
        let mut options = parse_record_live_options(&[
            "--output".into(),
            output.display().to_string(),
            "--duration-ms".into(),
            "4000".into(),
            "--fps".into(),
            "30".into(),
            "--width".into(),
            "320".into(),
            "--height".into(),
            "180".into(),
            "--video-source".into(),
            "synthetic".into(),
            "--audio-capture".into(),
            "synthetic".into(),
            "--audio-codec".into(),
            "aac-lc".into(),
        ])
        .unwrap();
        options.loopback_tls = Some((address.port(), roots));
        options.emit_destinations = vec![EmitDestination {
            id: 20,
            name: "loopback".into(),
            url: format!("rtmps://{address}/live"),
            key: "fixture-local-only".into(),
        }];
        let result = run_pipeline_with_preview(
            &options,
            &output,
            &Arc::new(AtomicBool::new(false)),
            Arc::new(PreviewSink::new()),
            None,
            None,
        );
        let (video, audio) = server.join().expect("loopback ingest");
        let _ = std::fs::remove_file(&output);
        result.expect("emit pipeline");
        assert!(video >= 2, "video messages={video}");
        assert!(audio >= 2, "audio messages={audio}");
    }

    fn write_graph(graph: &Graph) -> PathBuf {
        let path = temporary_output_path().with_extension("lcg");
        std::fs::write(&path, graph.to_lcg().unwrap()).unwrap();
        path
    }

    fn run_graph_preview(graph: &Graph, output: &Path) -> (Vec<u32>, Vec<u8>) {
        let graph_path = write_graph(graph);
        let options = parse_record_live_options(&[
            "--output".into(),
            output.display().to_string(),
            "--graph".into(),
            graph_path.display().to_string(),
            "--duration-ms".into(),
            "1500".into(),
            "--fps".into(),
            "30".into(),
            "--width".into(),
            "320".into(),
            "--height".into(),
            "180".into(),
            "--video-source".into(),
            "synthetic".into(),
            "--audio-capture".into(),
            "synthetic".into(),
        ])
        .unwrap();
        let preview = Arc::new(PreviewSink::new());
        let worker_preview = Arc::clone(&preview);
        let worker_output = output.to_path_buf();
        let worker = thread::spawn(move || {
            run_pipeline_with_preview(
                &options,
                &worker_output,
                &Arc::new(AtomicBool::new(false)),
                worker_preview,
                None,
                None,
            )
        });
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut pixels = None;
        while Instant::now() < deadline {
            let update = preview.take_latest();
            if let Some((_, _, _, _, frame)) = update
                .frames
                .into_iter()
                .find(|(canvas, _, _, _, frame)| *canvas == CANVAS_LANDSCAPE && !frame.is_empty())
            {
                pixels = Some(frame);
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        worker.join().unwrap().expect("graph preview pipeline");
        let recorded = std::fs::read(output).unwrap();
        let _ = std::fs::remove_file(&graph_path);
        (pixels.expect("preview frame"), recorded)
    }

    #[test]
    fn wired_lut_changes_preview_and_recording_pixels_from_the_program_graph() {
        let lut_file = temporary_cube(&channel_swap_cube_3d());
        let mut graph = Graph::preset_local_mkv_1min();
        let lut = graph
            .add_node(NodeKind::Filter(FilterKind::Lut), 0, 0, None)
            .unwrap();
        let key = graph
            .add_node(NodeKind::Filter(FilterKind::ChromaKey), 0, 0, None)
            .unwrap();
        graph
            .set_node_param(lut, "lut_file", lut_file.to_str().unwrap())
            .unwrap();
        graph.set_node_param(key, "key_color", "#00FF00").unwrap();
        assert!(graph.disconnect(1, 0, 3, 0));
        graph.connect(1, 0, lut, 0).unwrap();
        graph.connect(lut, 0, key, 0).unwrap();
        graph.connect(key, 0, 3, 0).unwrap();
        let baseline_output = temporary_output_path();
        let filtered_output = temporary_output_path();
        let (baseline_pixels, _) =
            run_graph_preview(&Graph::preset_local_mkv_1min(), &baseline_output);
        let (filtered_pixels, recorded) = run_graph_preview(&graph, &filtered_output);
        std::fs::remove_file(lut_file).unwrap();
        let _ = std::fs::remove_file(&baseline_output);
        let _ = std::fs::remove_file(&filtered_output);
        assert_ne!(baseline_pixels, filtered_pixels);
        assert!(parse_mkv(&recorded).unwrap().blocks.len() >= 2);
    }

    #[test]
    fn wired_effect_shader_changes_preview_pixels_from_the_program_graph() {
        let mut graph = Graph::preset_local_mkv_1min();
        let effect = graph
            .add_node(
                NodeKind::Widget(liucast_graph::WidgetNodeKind::Effect),
                0,
                0,
                None,
            )
            .unwrap();
        graph.set_node_param(effect, "shader", "invert").unwrap();
        graph
            .set_node_param(effect, "shader_language", "liucast")
            .unwrap();
        assert!(graph.disconnect(5, 0, 4, 2));
        graph.connect(5, 0, effect, 0).unwrap();
        graph.connect(effect, 0, 4, 2).unwrap();
        let baseline_output = temporary_output_path();
        let shaded_output = temporary_output_path();
        let (baseline_pixels, _) =
            run_graph_preview(&Graph::preset_local_mkv_1min(), &baseline_output);
        let (shaded_pixels, _) = run_graph_preview(&graph, &shaded_output);
        let _ = std::fs::remove_file(&baseline_output);
        let _ = std::fs::remove_file(&shaded_output);
        assert_ne!(baseline_pixels, shaded_pixels);
    }
}
