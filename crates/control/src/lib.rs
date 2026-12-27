use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use liucast_capture::CaptureRegistry;
use liucast_codec::{
    AudioCodec, AudioParameters, Codec, CodecConfig, EncodedPacket, FrameRate, RawAudioBuffer,
    RawVideoFrame, VideoCodec, VideoParameters,
};
use liucast_core::{Rect, Scene, SceneId, Source, SourceId};
use liucast_encoder::{
    EncoderBackendInfo, EncoderBackendKind, EncoderError, EncoderRegistry, EncoderSettings,
    OpenEncoder,
};
use liucast_hw_probe::{HardwareRecommendation, OutputProfile};
use liucast_stream::{
    Canvas, MultiStream, OutputConfig, OutputSendResult, OutputStats, PacketSink, StreamError,
    TransportKind,
};
use liucast_transport::{RtmpSink, RtmpSinkConfig, TransportError};

#[derive(Clone, Debug)]
pub struct StudioProfile {
    pub name: String,
    pub scenes: Vec<Scene>,
    pub active_scene: SceneId,
    pub video: VideoParameters,
    pub audio: AudioParameters,
    pub outputs: Vec<OutputConfig>,
}

impl StudioProfile {
    pub fn new(name: impl Into<String>) -> Self {
        let scene = Scene::new(1, "Main");
        Self {
            name: name.into(),
            scenes: vec![scene],
            active_scene: 1,
            video: VideoParameters::new(VideoCodec::H264, 1920, 1080, FrameRate::fps(60)),
            audio: AudioParameters::new(AudioCodec::AacLc, 48_000, 2),
            outputs: Vec::new(),
        }
    }

    pub fn raw_reference(name: impl Into<String>) -> Self {
        let mut profile = Self::new(name);
        profile.video = VideoParameters::new(VideoCodec::RawRgba, 1920, 1080, FrameRate::fps(60));
        profile.audio = AudioParameters::new(AudioCodec::PcmS16Le, 48_000, 2);
        profile
    }

    pub fn add_scene(&mut self, scene: Scene) {
        self.scenes.push(scene);
    }

    pub fn active_scene(&self) -> Option<&Scene> {
        self.scenes
            .iter()
            .find(|scene| scene.id == self.active_scene)
    }

    pub fn active_scene_mut(&mut self) -> Option<&mut Scene> {
        self.scenes
            .iter_mut()
            .find(|scene| scene.id == self.active_scene)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncoderTelemetry {
    pub backend: EncoderBackendKind,
    pub codecs: Vec<Codec>,
    pub frames_encoded: u64,
    pub audio_buffers_encoded: u64,
    pub bytes_encoded: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TelemetrySnapshot {
    pub timestamp_ms: u64,
    pub outputs: Vec<OutputStats>,
    pub encoder: Option<EncoderTelemetry>,
    pub streaming: bool,
}

#[derive(Debug)]
pub enum ControlError {
    InvalidConfig(String),
    NotFound(String),
    NotStreaming,
    Encoder(EncoderError),
    Codec(liucast_codec::CodecError),
    Stream(StreamError),
    Transport(TransportError),
    MissingCredential(u64),
    SyntheticBlocked(String),
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(f, "invalid control configuration: {message}"),
            Self::NotFound(message) => write!(f, "not found: {message}"),
            Self::NotStreaming => write!(f, "no outputs are active"),
            Self::Encoder(error) => write!(f, "encoder error: {error}"),
            Self::Codec(error) => write!(f, "codec error: {error}"),
            Self::Stream(error) => write!(f, "stream error: {error}"),
            Self::Transport(error) => write!(f, "transport error: {error}"),
            Self::MissingCredential(id) => {
                write!(f, "output {id} has no stream key/credential configured")
            }
            Self::SyntheticBlocked(message) => {
                write!(f, "RAW/synthetic external output blocked: {message}")
            }
        }
    }
}

impl std::error::Error for ControlError {}

impl From<EncoderError> for ControlError {
    fn from(error: EncoderError) -> Self {
        Self::Encoder(error)
    }
}

impl From<liucast_codec::CodecError> for ControlError {
    fn from(error: liucast_codec::CodecError) -> Self {
        Self::Codec(error)
    }
}

impl From<StreamError> for ControlError {
    fn from(error: StreamError) -> Self {
        Self::Stream(error)
    }
}

impl From<TransportError> for ControlError {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}

pub struct StudioController {
    profile: StudioProfile,
    encoder_registry: EncoderRegistry,
    capture_registry: CaptureRegistry,
    encoder: Option<OpenEncoder>,
    encoder_settings: Option<EncoderSettings>,
    active: Option<MultiStream>,
    stream_keys: BTreeMap<u64, String>,
    frames_encoded: u64,
    audio_buffers_encoded: u64,
    bytes_encoded: u64,
    allow_synthetic: bool,
    synthetic_source: bool,
}

impl StudioController {
    pub fn new(profile: StudioProfile) -> Self {
        let synthetic_source = profile.video.codec == VideoCodec::RawRgba;
        Self {
            profile,
            encoder_registry: EncoderRegistry::platform(),
            capture_registry: CaptureRegistry::platform(),
            encoder: None,
            encoder_settings: None,
            active: None,
            stream_keys: BTreeMap::new(),
            frames_encoded: 0,
            audio_buffers_encoded: 0,
            bytes_encoded: 0,
            allow_synthetic: false,
            synthetic_source,
        }
    }

    /// Explicit test-only override for sending RAW/synthetic video to external
    /// destinations. Production callers must leave this disabled.
    pub fn set_allow_synthetic(&mut self, allow: bool) {
        self.allow_synthetic = allow;
    }

    /// Marks the active source as synthetic even when encoded to H.264.
    pub fn set_synthetic_source(&mut self, synthetic: bool) {
        self.synthetic_source = synthetic;
    }

    fn validate_output_safety(&self) -> Result<(), ControlError> {
        let external: Vec<u64> = self
            .profile
            .outputs
            .iter()
            .filter(|output| output.transport != TransportKind::File)
            .map(|output| output.id)
            .collect();
        if external.is_empty() || self.allow_synthetic {
            return Ok(());
        }
        if self.synthetic_source || self.profile.video.codec == VideoCodec::RawRgba {
            return Err(ControlError::SyntheticBlocked(format!(
                "outputs {external:?} use external transports with RAW/synthetic video; pass --allow-synthetic only for tests"
            )));
        }
        Ok(())
    }

    pub fn with_registries(
        profile: StudioProfile,
        encoder_registry: EncoderRegistry,
        capture_registry: CaptureRegistry,
    ) -> Self {
        let mut controller = Self::new(profile);
        controller.encoder_registry = encoder_registry;
        controller.capture_registry = capture_registry;
        controller
    }

    pub fn profile(&self) -> &StudioProfile {
        &self.profile
    }

    pub fn encoder_backends(&self) -> Vec<EncoderBackendInfo> {
        self.encoder_registry.backends()
    }

    pub fn capture_backends(&self) -> Vec<liucast_capture::CaptureBackendInfo> {
        self.capture_registry.backends()
    }

    pub fn add_scene(&mut self, scene: Scene) {
        self.profile.add_scene(scene);
    }

    pub fn apply_hardware_recommendation(
        &mut self,
        recommendation: &HardwareRecommendation,
        replace_existing: bool,
    ) -> Result<usize, ControlError> {
        if replace_existing {
            self.profile.outputs.clear();
            self.stream_keys.clear();
        }
        let mut added = 0;
        for profile in &recommendation.profiles {
            self.add_output_from_profile(profile)?;
            added += 1;
        }
        Ok(added)
    }

    pub fn add_output_from_profile(&mut self, profile: &OutputProfile) -> Result<(), ControlError> {
        let id = self
            .profile
            .outputs
            .iter()
            .map(|output| output.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let mut output = OutputConfig::new(
            id,
            profile.id.clone(),
            Canvas::new(profile.width, profile.height, profile.fps),
        );
        output.video_codec = profile.video_codec;
        output.audio_codec = profile.audio_codec;
        output.video_bitrate_kbps = profile.video_bitrate_kbps;
        output.audio_bitrate_bps = profile.audio_bitrate_bps;
        self.add_output(output)
    }

    pub fn select_scene(&mut self, id: SceneId) -> Result<(), ControlError> {
        if !self.profile.scenes.iter().any(|scene| scene.id == id) {
            return Err(ControlError::NotFound(format!("scene {id}")));
        }
        self.profile.active_scene = id;
        Ok(())
    }

    pub fn add_source(&mut self, source: Source) -> Result<(), ControlError> {
        self.profile
            .active_scene_mut()
            .ok_or_else(|| ControlError::NotFound("active scene".into()))?
            .add_source(source);
        Ok(())
    }

    pub fn move_source(&mut self, id: SourceId, x: f64, y: f64) -> Result<(), ControlError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(ControlError::InvalidConfig(
                "source position must be finite".into(),
            ));
        }
        let source = self
            .profile
            .active_scene_mut()
            .and_then(|scene| scene.source_mut(id))
            .ok_or_else(|| ControlError::NotFound(format!("source {id}")))?;
        if source.locked {
            return Err(ControlError::InvalidConfig("source is locked".into()));
        }
        source.rect = Rect::new(x, y, source.rect.width, source.rect.height);
        Ok(())
    }

    pub fn resize_source(
        &mut self,
        id: SourceId,
        width: f64,
        height: f64,
    ) -> Result<(), ControlError> {
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return Err(ControlError::InvalidConfig(
                "source size must be positive and finite".into(),
            ));
        }
        let source = self
            .profile
            .active_scene_mut()
            .and_then(|scene| scene.source_mut(id))
            .ok_or_else(|| ControlError::NotFound(format!("source {id}")))?;
        if source.locked {
            return Err(ControlError::InvalidConfig("source is locked".into()));
        }
        source.rect = Rect::new(source.rect.x, source.rect.y, width, height);
        Ok(())
    }

    pub fn add_output(&mut self, output: OutputConfig) -> Result<(), ControlError> {
        if self.profile.outputs.iter().any(|item| item.id == output.id) {
            return Err(ControlError::InvalidConfig(format!(
                "duplicate output id {}",
                output.id
            )));
        }
        if output.canvas.width == 0 || output.canvas.height == 0 || output.canvas.fps == 0 {
            return Err(ControlError::InvalidConfig(
                "output canvas dimensions and fps must be non-zero".into(),
            ));
        }
        if output.queue_capacity == 0 {
            return Err(ControlError::InvalidConfig(
                "output queue capacity must be non-zero".into(),
            ));
        }
        self.profile.outputs.push(output);
        Ok(())
    }

    pub fn remove_output(&mut self, id: u64) -> Result<(), ControlError> {
        let before = self.profile.outputs.len();
        self.profile.outputs.retain(|output| output.id != id);
        if self.profile.outputs.len() == before {
            return Err(ControlError::NotFound(format!("output {id}")));
        }
        self.stream_keys.remove(&id);
        Ok(())
    }

    pub fn set_stream_key(&mut self, output_id: u64, key: impl Into<String>) {
        self.stream_keys.insert(output_id, key.into());
    }

    pub fn configure_encoder(
        &mut self,
        settings: EncoderSettings,
        preference: Option<EncoderBackendKind>,
    ) -> Result<EncoderBackendInfo, ControlError> {
        let opened = self.encoder_registry.open(&settings, preference)?;
        let info = opened.info.clone();
        self.profile.video = settings
            .video
            .clone()
            .unwrap_or_else(|| self.profile.video.clone());
        self.profile.audio = settings
            .audio
            .clone()
            .unwrap_or_else(|| self.profile.audio.clone());
        self.encoder_settings = Some(settings);
        self.encoder = Some(opened);
        self.frames_encoded = 0;
        self.audio_buffers_encoded = 0;
        self.bytes_encoded = 0;
        Ok(info)
    }

    pub fn encode_video(
        &mut self,
        frame: &RawVideoFrame,
    ) -> Result<Vec<EncodedPacket>, ControlError> {
        let encoder = self
            .encoder
            .as_mut()
            .ok_or_else(|| ControlError::InvalidConfig("encoder is not configured".into()))?;
        let packets = encoder.session.encode_video(frame)?;
        self.frames_encoded += 1;
        self.bytes_encoded += packets
            .iter()
            .map(|packet| packet.data.len() as u64)
            .sum::<u64>();
        Ok(packets)
    }

    pub fn encode_audio(
        &mut self,
        audio: &RawAudioBuffer,
    ) -> Result<Vec<EncodedPacket>, ControlError> {
        let encoder = self
            .encoder
            .as_mut()
            .ok_or_else(|| ControlError::InvalidConfig("encoder is not configured".into()))?;
        let packets = encoder.session.encode_audio(audio)?;
        self.audio_buffers_encoded += 1;
        self.bytes_encoded += packets
            .iter()
            .map(|packet| packet.data.len() as u64)
            .sum::<u64>();
        Ok(packets)
    }

    pub fn start_with_sinks(
        &mut self,
        sinks: Vec<(u64, Box<dyn PacketSink>)>,
    ) -> Result<(), ControlError> {
        if self.active.is_some() {
            return Err(ControlError::InvalidConfig(
                "outputs are already active".into(),
            ));
        }
        self.validate_output_safety()?;
        if sinks.len() != self.profile.outputs.len() {
            return Err(ControlError::InvalidConfig(
                "one sink per configured output is required".into(),
            ));
        }
        let mut sink_map: BTreeMap<u64, Box<dyn PacketSink>> = sinks.into_iter().collect();
        let mut outputs = Vec::new();
        for output in &self.profile.outputs {
            let sink = sink_map.remove(&output.id).ok_or_else(|| {
                ControlError::InvalidConfig(format!("missing sink for output {}", output.id))
            })?;
            outputs.push((output.clone(), sink));
        }
        if !sink_map.is_empty() {
            return Err(ControlError::InvalidConfig(
                "sinks were provided for unknown outputs".into(),
            ));
        }
        self.active = Some(MultiStream::start(outputs)?);
        Ok(())
    }

    pub fn start_outputs(&mut self) -> Result<(), ControlError> {
        if self.active.is_some() {
            return Err(ControlError::InvalidConfig(
                "outputs are already active".into(),
            ));
        }
        if self.profile.outputs.is_empty() {
            return Err(ControlError::InvalidConfig(
                "at least one output is required".into(),
            ));
        }
        self.validate_output_safety()?;
        let mut sinks: Vec<(u64, Box<dyn PacketSink>)> = Vec::new();
        for output in &self.profile.outputs {
            match output.transport {
                TransportKind::Rtmp => {
                    let key = self
                        .stream_keys
                        .get(&output.id)
                        .cloned()
                        .ok_or(ControlError::MissingCredential(output.id))?;
                    let video = self.codec_config_for(output.video_codec)?;
                    let audio = self.codec_config_for(output.audio_codec)?;
                    let sink = RtmpSink::connect(RtmpSinkConfig {
                        server_url: output.destination.clone(),
                        stream_key: key,
                        timeout: Duration::from_secs(5),
                        video: Some(video),
                        audio: Some(audio),
                    })?;
                    sinks.push((output.id, Box::new(sink)));
                }
                TransportKind::Rtmps => {
                    return Err(ControlError::Transport(TransportError::TlsUnavailable))
                }
                TransportKind::Srt => {
                    return Err(ControlError::Transport(TransportError::ContractOnly(
                        "SRT output is contract-only".into(),
                    )))
                }
                TransportKind::Whip => {
                    return Err(ControlError::Transport(TransportError::ContractOnly(
                        "WHIP media output is contract-only".into(),
                    )))
                }
                TransportKind::File => {
                    return Err(ControlError::Transport(TransportError::Unsupported(
                        "file output is configured through the recorder",
                    )))
                }
            }
        }
        self.start_with_sinks(sinks)
    }

    pub fn stop_outputs(&mut self) -> Result<Vec<OutputStats>, ControlError> {
        self.active
            .take()
            .map(MultiStream::stop)
            .ok_or(ControlError::NotStreaming)
    }

    pub fn broadcast(
        &mut self,
        packet: &EncodedPacket,
    ) -> Result<Vec<OutputSendResult>, ControlError> {
        self.active
            .as_mut()
            .map(|stream| stream.broadcast(packet))
            .ok_or(ControlError::NotStreaming)
    }

    pub fn broadcast_packets(
        &mut self,
        packets: &[EncodedPacket],
    ) -> Result<Vec<OutputSendResult>, ControlError> {
        let stream = self.active.as_mut().ok_or(ControlError::NotStreaming)?;
        let mut results = Vec::new();
        for packet in packets {
            results.extend(stream.broadcast(packet));
        }
        Ok(results)
    }

    pub fn telemetry(&self) -> TelemetrySnapshot {
        let encoder = self.encoder.as_ref().map(|opened| EncoderTelemetry {
            backend: opened.info.kind,
            codecs: self
                .encoder_settings
                .as_ref()
                .map(EncoderSettings::required_codecs)
                .unwrap_or_default(),
            frames_encoded: self.frames_encoded,
            audio_buffers_encoded: self.audio_buffers_encoded,
            bytes_encoded: self.bytes_encoded,
        });
        TelemetrySnapshot {
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            outputs: self
                .active
                .as_ref()
                .map(MultiStream::stats)
                .unwrap_or_default(),
            encoder,
            streaming: self.active.is_some(),
        }
    }

    pub fn is_streaming(&self) -> bool {
        self.active.is_some()
    }

    fn codec_config_for(&self, codec: Codec) -> Result<CodecConfig, ControlError> {
        match codec {
            Codec::Video(codec) => {
                let mut parameters = self.profile.video.clone();
                parameters.codec = codec;
                parameters.profile = liucast_codec::VideoProfile::for_codec(codec);
                Ok(CodecConfig::video(parameters)?)
            }
            Codec::Audio(codec) => {
                let mut parameters = self.profile.audio.clone();
                parameters.codec = codec;
                Ok(CodecConfig::audio(parameters)?)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_codec::PixelFormat;
    use liucast_stream::{Canvas, PacketSink, SinkError};
    use std::sync::{Arc, Mutex};

    struct CollectSink {
        packets: Arc<Mutex<Vec<EncodedPacket>>>,
    }

    impl PacketSink for CollectSink {
        fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
            self.packets.lock().unwrap().push(packet.clone());
            Ok(())
        }
    }

    #[test]
    fn profile_manages_scenes_sources_and_outputs() {
        let mut controller = StudioController::new(StudioProfile::new("test"));
        controller.add_scene(Scene::new(2, "Vertical"));
        controller.select_scene(2).unwrap();
        controller
            .add_source(Source::new(10, "Camera", liucast_core::SourceKind::Camera))
            .unwrap();
        controller.move_source(10, 100.0, 50.0).unwrap();
        assert_eq!(
            controller
                .profile()
                .active_scene()
                .unwrap()
                .source(10)
                .unwrap()
                .rect,
            Rect::new(100.0, 50.0, 0.0, 0.0)
        );
        controller
            .add_output(OutputConfig::new(1, "16:9", Canvas::landscape_1080p60()))
            .unwrap();
        let mut vertical = OutputConfig::new(2, "9:16", Canvas::portrait_1080x1920_60());
        vertical.video_bitrate_kbps = 3_500;
        vertical.audio_bitrate_bps = 128_000;
        controller.add_output(vertical).unwrap();
        assert!(controller
            .add_output(OutputConfig::new(
                2,
                "duplicate",
                Canvas::landscape_1080p60()
            ))
            .is_err());
        assert_eq!(controller.profile().outputs.len(), 2);
    }

    #[test]
    fn hardware_recommendation_creates_dual_outputs() {
        let mut controller = StudioController::new(StudioProfile::new("test"));
        let recommendation = HardwareRecommendation {
            composition_gpu: None,
            encoder_gpu: None,
            encoder_backend: Some(EncoderBackendKind::Software),
            profiles: vec![
                OutputProfile::twitch_youtube_1080p60(),
                OutputProfile::tiktok_vertical_1080x1920_30(),
            ],
            rationale: vec!["test".into()],
            warnings: vec![],
        };
        assert_eq!(
            controller
                .apply_hardware_recommendation(&recommendation, true)
                .unwrap(),
            2
        );
        assert_eq!(controller.profile().outputs[0].canvas.width, 1920);
        assert_eq!(controller.profile().outputs[1].canvas.height, 1920);
        assert_eq!(controller.profile().outputs[1].canvas.fps, 30);
    }

    #[test]
    fn raw_encoder_and_two_outputs_run_end_to_end() {
        let mut profile = StudioProfile::raw_reference("test");
        profile.outputs = vec![
            OutputConfig::new(1, "Twitch 16:9", Canvas::landscape_1080p60()),
            OutputConfig::new(2, "TikTok 9:16", Canvas::portrait_1080x1920_60()),
        ];
        profile.outputs[0].canvas.fps = 60;
        profile.outputs[1].canvas.fps = 30;
        assert_eq!(profile.outputs[0].canvas.fps, 60);
        assert_eq!(profile.outputs[1].canvas.fps, 30);
        let mut controller = StudioController::new(profile);
        // The raw reference profile is synthetic; external outputs require the
        // explicit test-only override.
        controller.set_allow_synthetic(true);
        let settings = EncoderSettings::new(
            Some(controller.profile().video.clone()),
            Some(controller.profile().audio.clone()),
        );
        let info = controller
            .configure_encoder(settings, Some(EncoderBackendKind::Software))
            .unwrap();
        assert_eq!(info.kind, EncoderBackendKind::Software);

        let first = Arc::new(Mutex::new(Vec::new()));
        let second = Arc::new(Mutex::new(Vec::new()));
        controller
            .start_with_sinks(vec![
                (
                    1,
                    Box::new(CollectSink {
                        packets: Arc::clone(&first),
                    }),
                ),
                (
                    2,
                    Box::new(CollectSink {
                        packets: Arc::clone(&second),
                    }),
                ),
            ])
            .unwrap();
        let frame = RawVideoFrame {
            width: 1920,
            height: 1080,
            format: PixelFormat::Rgba8,
            stride: 1920 * 4,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 60,
            data: vec![3; 1920 * 1080 * 4],
        };
        let packets = controller.encode_video(&frame).unwrap();
        controller.broadcast_packets(&packets).unwrap();
        let audio = RawAudioBuffer {
            sample_rate: 48_000,
            channels: 2,
            format: liucast_codec::AudioSampleFormat::PcmS16Le,
            pts: 0,
            timebase_num: 1,
            timebase_den: 48_000,
            data: vec![0; 3840],
        };
        let packets = controller.encode_audio(&audio).unwrap();
        controller.broadcast_packets(&packets).unwrap();
        let telemetry = controller.telemetry();
        assert_eq!(telemetry.outputs.len(), 2);
        assert_eq!(telemetry.encoder.as_ref().unwrap().frames_encoded, 1);
        assert!(telemetry.streaming);
        let stats = controller.stop_outputs().unwrap();
        assert_eq!(stats.len(), 2);
        assert!(!controller.is_streaming());
        let _ = first;
        let _ = second;
    }

    #[test]
    fn compressed_encoder_requires_a_live_backend() {
        let mut controller = StudioController::new(StudioProfile::new("test"));
        let settings = EncoderSettings::new(
            Some(controller.profile().video.clone()),
            Some(controller.profile().audio.clone()),
        );
        assert!(controller.configure_encoder(settings, None).is_err());
    }

    #[test]
    fn start_outputs_requires_credentials_without_touching_network() {
        let mut profile = StudioProfile::new("test");
        profile.outputs = vec![OutputConfig::new(1, "RTMP", Canvas::landscape_1080p60())];
        let mut controller = StudioController::new(profile);
        assert!(matches!(
            controller.start_outputs(),
            Err(ControlError::MissingCredential(1))
        ));
    }

    #[test]
    fn raw_or_synthetic_external_outputs_require_explicit_test_override() {
        let mut profile = StudioProfile::raw_reference("test");
        profile.outputs = vec![OutputConfig::new(
            1,
            "RTMP 16:9",
            Canvas::landscape_1080p60(),
        )];
        let mut controller = StudioController::new(profile);
        assert!(matches!(
            controller.start_with_sinks(vec![(
                1,
                Box::new(CollectSink {
                    packets: Arc::new(Mutex::new(Vec::new()))
                })
            )]),
            Err(ControlError::SyntheticBlocked(_))
        ));
        controller.set_allow_synthetic(true);
        controller
            .start_with_sinks(vec![(
                1,
                Box::new(CollectSink {
                    packets: Arc::new(Mutex::new(Vec::new())),
                }),
            )])
            .unwrap();
        controller.stop_outputs().unwrap();

        // H.264-encoded synthetic capture is still blocked unless explicitly marked.
        let mut profile = StudioProfile::new("h264-synthetic");
        profile.outputs = vec![OutputConfig::new(
            1,
            "RTMP 16:9",
            Canvas::landscape_1080p60(),
        )];
        let mut controller = StudioController::new(profile);
        controller.set_synthetic_source(true);
        assert!(matches!(
            controller.start_with_sinks(vec![(
                1,
                Box::new(CollectSink {
                    packets: Arc::new(Mutex::new(Vec::new())),
                }),
            )]),
            Err(ControlError::SyntheticBlocked(_))
        ));
        // File/local destinations are never treated as external.
        let mut profile = StudioProfile::raw_reference("local");
        let mut output = OutputConfig::new(1, "local", Canvas::landscape_1080p60());
        output.transport = TransportKind::File;
        profile.outputs = vec![output];
        let mut controller = StudioController::new(profile);
        controller
            .start_with_sinks(vec![(
                1,
                Box::new(CollectSink {
                    packets: Arc::new(Mutex::new(Vec::new())),
                }),
            )])
            .unwrap();
        controller.stop_outputs().unwrap();
    }
}
