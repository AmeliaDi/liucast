mod native;
#[cfg(target_os = "linux")]
mod vaapi;

#[cfg(target_os = "linux")]
pub use vaapi::{
    VaapiBackend, VaapiCapabilities, VaapiEntrypoint, VaapiProfileCapabilities, VaapiSmokeReport,
};

use std::fmt;

use liucast_codec::{
    AudioCodec, AudioParameters, Codec, EncodedPacket, VideoCodec, VideoParameters,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum EncoderBackendKind {
    Software,
    Vaapi,
    VulkanVideo,
    V4l2M2m,
    MediaFoundation,
    Dxgi,
    Nvenc,
    Amf,
    Qsv,
    VideoToolbox,
}

impl EncoderBackendKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Software => "software",
            Self::Vaapi => "vaapi",
            Self::VulkanVideo => "vulkan-video",
            Self::V4l2M2m => "v4l2-m2m",
            Self::MediaFoundation => "media-foundation",
            Self::Dxgi => "dxgi",
            Self::Nvenc => "nvenc",
            Self::Amf => "amf",
            Self::Qsv => "qsv",
            Self::VideoToolbox => "videotoolbox",
        }
    }

    pub const fn is_hardware(self) -> bool {
        !matches!(self, Self::Software)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Availability {
    /// A real session can be opened and used.
    Live,
    /// Runtime or hardware entry points were found, but session support is not
    /// implemented in this build.
    Detected,
    /// A protocol/session contract exists for this platform without a local
    /// runtime claim.
    Contract,
    /// Platform backend is planned but not implemented.
    Pending,
    /// The runtime or hardware was not found.
    Unavailable,
}

impl Availability {
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Live)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncoderBackendInfo {
    pub kind: EncoderBackendKind,
    pub name: String,
    pub hardware: bool,
    pub supported_codecs: Vec<Codec>,
    pub availability: Availability,
    pub reason: String,
}

impl EncoderBackendInfo {
    pub fn supports(&self, codec: Codec) -> bool {
        self.supported_codecs.contains(&codec)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RateControl {
    Cbr { bitrate_kbps: u32 },
    Vbr { target_kbps: u32, max_kbps: u32 },
    Cqp { i: u8, p: u8, b: u8 },
    Lossless,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncoderSettings {
    pub video: Option<VideoParameters>,
    pub audio: Option<AudioParameters>,
    pub rate_control: RateControl,
    pub keyframe_interval: u32,
    pub max_b_frames: u8,
    pub low_latency: bool,
    /// Color space and transfer metadata forwarded to the encoder's parameter
    /// sets (VUI/AV1 `color_config`) and to the RGB->NV12 conversion. `None`
    /// means the historical BT.709 studio-range default.
    pub color: Option<liucast_video::ColorInfo>,
    /// Ordered Bayer dither and switchable subtle noise applied during the
    /// RGB->NV12 conversion (bit-identical to `liucast-video`'s plane pass,
    /// fused into the SIMD converter instead of a second full-frame pass).
    /// `PixelEffects::NONE` disables both.
    pub effects: liucast_video::PixelEffects,
}

impl EncoderSettings {
    pub fn new(video: Option<VideoParameters>, audio: Option<AudioParameters>) -> Self {
        let bitrate_kbps = video
            .as_ref()
            .map(|video| video.bitrate_kbps)
            .unwrap_or(6_000);
        Self {
            video,
            audio,
            rate_control: RateControl::Cbr { bitrate_kbps },
            keyframe_interval: 60,
            max_b_frames: 0,
            low_latency: true,
            color: None,
            effects: liucast_video::PixelEffects::NONE,
        }
    }

    pub fn required_codecs(&self) -> Vec<Codec> {
        let mut codecs = Vec::new();
        if let Some(video) = &self.video {
            codecs.push(Codec::Video(video.codec));
        }
        if let Some(audio) = &self.audio {
            codecs.push(Codec::Audio(audio.codec));
        }
        codecs
    }

    pub fn validate(&self) -> Result<(), EncoderError> {
        if self.video.is_none() && self.audio.is_none() {
            return Err(EncoderError::InvalidConfig(
                "at least one audio or video stream is required".into(),
            ));
        }
        if let Some(video) = &self.video {
            if video.width == 0 || video.height == 0 {
                return Err(EncoderError::InvalidConfig(
                    "video dimensions must be non-zero".into(),
                ));
            }
            if video.frame_rate.numerator == 0 || video.frame_rate.denominator == 0 {
                return Err(EncoderError::InvalidConfig(
                    "video frame rate must be non-zero".into(),
                ));
            }
            if video.profile.codec() != video.codec {
                return Err(EncoderError::InvalidConfig(
                    "video profile does not match codec".into(),
                ));
            }
        }
        if let Some(audio) = &self.audio {
            if audio.sample_rate == 0 || audio.channels == 0 {
                return Err(EncoderError::InvalidConfig(
                    "audio rate and channels must be non-zero".into(),
                ));
            }
        }
        match self.rate_control {
            RateControl::Cbr { bitrate_kbps: 0 } => {
                return Err(EncoderError::InvalidConfig(
                    "CBR bitrate must be non-zero".into(),
                ))
            }
            RateControl::Vbr {
                target_kbps,
                max_kbps,
            } if target_kbps == 0 || max_kbps < target_kbps => {
                return Err(EncoderError::InvalidConfig(
                    "VBR requires 0 < target <= max".into(),
                ))
            }
            RateControl::Cqp { i, p, b } if i > 51 || p > 51 || b > 51 => {
                return Err(EncoderError::InvalidConfig(
                    "CQP values must be <= 51".into(),
                ))
            }
            _ => {}
        }
        Ok(())
    }
}

pub use liucast_codec::{
    AudioSampleFormat, PixelFormat, RawAudioBuffer as AudioBuffer, RawVideoFrame as VideoFrame,
};

#[derive(Debug)]
pub enum EncoderError {
    InvalidConfig(String),
    UnsupportedCodec {
        backend: EncoderBackendKind,
        codec: Codec,
    },
    NoLiveBackend {
        reason: String,
    },
    NotLive {
        backend: EncoderBackendKind,
        reason: String,
    },
    Backend(String),
}

impl fmt::Display for EncoderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(f, "invalid encoder configuration: {message}"),
            Self::UnsupportedCodec { backend, codec } => {
                write!(f, "{} does not support {}", backend.name(), codec.name())
            }
            Self::NoLiveBackend { reason } => write!(f, "no live encoder backend: {reason}"),
            Self::NotLive { backend, reason } => {
                write!(f, "{} is not live: {reason}", backend.name())
            }
            Self::Backend(message) => write!(f, "encoder backend error: {message}"),
        }
    }
}

impl std::error::Error for EncoderError {}

pub trait EncoderSession: Send {
    fn backend(&self) -> EncoderBackendKind;
    fn encode_video(&mut self, frame: &VideoFrame) -> Result<Vec<EncodedPacket>, EncoderError>;
    fn encode_audio(&mut self, audio: &AudioBuffer) -> Result<Vec<EncodedPacket>, EncoderError>;
    fn flush(&mut self) -> Result<Vec<EncodedPacket>, EncoderError>;
}

pub trait EncoderBackend: Send + Sync {
    fn info(&self) -> EncoderBackendInfo;
    fn open(&self, settings: &EncoderSettings) -> Result<Box<dyn EncoderSession>, EncoderError>;
}

#[derive(Default)]
pub struct SoftwareBackend;

impl EncoderBackend for SoftwareBackend {
    fn info(&self) -> EncoderBackendInfo {
        EncoderBackendInfo {
            kind: EncoderBackendKind::Software,
            name: "LiuCast internal software/reference".into(),
            hardware: false,
            supported_codecs: vec![
                Codec::Video(VideoCodec::RawRgba),
                Codec::Audio(AudioCodec::PcmS16Le),
                Codec::Audio(AudioCodec::AacLc),
            ],
            availability: Availability::Live,
            reason:
                "RAW video, PCM passthrough and AAC-LC encoding are live; other compressed codecs need a native backend"
                    .into(),
        }
    }

    fn open(&self, settings: &EncoderSettings) -> Result<Box<dyn EncoderSession>, EncoderError> {
        settings.validate()?;
        for codec in settings.required_codecs() {
            if !self.info().supports(codec) {
                return Err(EncoderError::UnsupportedCodec {
                    backend: EncoderBackendKind::Software,
                    codec,
                });
            }
        }
        let aac = match &settings.audio {
            Some(audio) if audio.codec == AudioCodec::AacLc => Some(
                liucast_codec::aac::AacLcEncoder::new(audio.clone())
                    .map_err(|error| EncoderError::InvalidConfig(error.to_string()))?,
            ),
            _ => None,
        };
        Ok(Box::new(SoftwareSession {
            video: settings.video.clone(),
            audio: settings.audio.clone(),
            aac,
        }))
    }
}

struct SoftwareSession {
    video: Option<VideoParameters>,
    audio: Option<AudioParameters>,
    aac: Option<liucast_codec::aac::AacLcEncoder>,
}

impl EncoderSession for SoftwareSession {
    fn backend(&self) -> EncoderBackendKind {
        EncoderBackendKind::Software
    }

    // TODO(opt-hw): this reference path copies every RGBA row. Add a frame pool and
    // evaluate AVX2/SSE2 (x64) and NEON (ARM64) packing plus zero-copy GPU surfaces.
    fn encode_video(&mut self, frame: &VideoFrame) -> Result<Vec<EncodedPacket>, EncoderError> {
        let Some(settings) = &self.video else {
            return Err(EncoderError::InvalidConfig(
                "video was not configured for this session".into(),
            ));
        };
        if settings.codec != VideoCodec::RawRgba || frame.format != PixelFormat::Rgba8 {
            return Err(EncoderError::UnsupportedCodec {
                backend: EncoderBackendKind::Software,
                codec: Codec::Video(settings.codec),
            });
        }
        let row_bytes = frame.width as usize * 4;
        if frame.stride < row_bytes
            || frame
                .stride
                .checked_mul(frame.height as usize)
                .is_none_or(|needed| frame.data.len() < needed)
        {
            return Err(EncoderError::InvalidConfig(
                "RGBA frame buffer is smaller than stride × height".into(),
            ));
        }
        let mut packed = Vec::with_capacity(row_bytes * frame.height as usize);
        for row in 0..frame.height as usize {
            let start = row * frame.stride;
            packed.extend_from_slice(&frame.data[start..start + row_bytes]);
        }
        let mut packet = EncodedPacket::new(Codec::Video(VideoCodec::RawRgba), frame.pts, packed)
            .with_dts(frame.dts)
            .with_timebase(frame.timebase_num, frame.timebase_den)
            .with_format(liucast_codec::BitstreamFormat::Unknown)
            .with_keyframe(true);
        packet.track_id = 1;
        Ok(vec![packet])
    }

    fn encode_audio(&mut self, audio: &AudioBuffer) -> Result<Vec<EncodedPacket>, EncoderError> {
        let Some(settings) = &self.audio else {
            return Err(EncoderError::InvalidConfig(
                "audio was not configured for this session".into(),
            ));
        };
        if let Some(encoder) = self.aac.as_mut() {
            if audio.format != AudioSampleFormat::PcmS16Le {
                return Err(EncoderError::UnsupportedCodec {
                    backend: EncoderBackendKind::Software,
                    codec: Codec::Audio(settings.codec),
                });
            }
            if audio.sample_rate != settings.sample_rate || audio.channels != settings.channels {
                return Err(EncoderError::InvalidConfig(format!(
                    "AAC-LC expects {} Hz/{} ch PCM, got {} Hz/{} ch",
                    settings.sample_rate, settings.channels, audio.sample_rate, audio.channels
                )));
            }
            // TODO(opt-hw): the encoder copies every PCM block into its FIFO and
            // rebuilds the frame ~20 times per gain/filler search; see the
            // SIMD/zero-copy notes in crates/codec/src/aac.rs.
            let frames = encoder
                .encode_s16le(
                    &audio.data,
                    audio.pts,
                    audio.timebase_num,
                    audio.timebase_den,
                )
                .map_err(|error| EncoderError::Backend(error.to_string()))?;
            return Ok(frames
                .into_iter()
                .map(|frame| aac_packet(frame, settings))
                .collect());
        }
        if settings.codec != AudioCodec::PcmS16Le || audio.format != AudioSampleFormat::PcmS16Le {
            return Err(EncoderError::UnsupportedCodec {
                backend: EncoderBackendKind::Software,
                codec: Codec::Audio(settings.codec),
            });
        }
        let frames = audio.data.len() / (usize::from(settings.channels.max(1)) * 2);
        let duration = if audio.timebase_num == 0 || audio.timebase_den == 0 {
            0
        } else {
            let ticks = frames as u128 * u128::from(audio.timebase_den)
                / (u128::from(settings.sample_rate.max(1)) * u128::from(audio.timebase_num));
            ticks.min(u128::from(u64::MAX)) as u64
        };
        let mut packet = EncodedPacket::new(
            Codec::Audio(AudioCodec::PcmS16Le),
            audio.pts,
            audio.data.clone(),
        )
        .with_timebase(audio.timebase_num, audio.timebase_den)
        .with_duration(duration)
        .with_format(liucast_codec::BitstreamFormat::PcmS16Le)
        .with_keyframe(true);
        packet.track_id = 2;
        Ok(vec![packet])
    }

    fn flush(&mut self) -> Result<Vec<EncodedPacket>, EncoderError> {
        let Some(encoder) = self.aac.as_mut() else {
            return Ok(Vec::new());
        };
        let Some(settings) = &self.audio else {
            return Ok(Vec::new());
        };
        let frames = encoder
            .flush()
            .map_err(|error| EncoderError::Backend(error.to_string()))?;
        Ok(frames
            .into_iter()
            .map(|frame| aac_packet(frame, settings))
            .collect())
    }
}

fn aac_packet(frame: liucast_codec::AacFrame, settings: &AudioParameters) -> EncodedPacket {
    let duration = if frame.timebase_num == 0 || frame.timebase_den == 0 {
        0
    } else {
        let samples = u128::from(frame.samples);
        let ticks = samples * u128::from(frame.timebase_den)
            / (u128::from(settings.sample_rate.max(1)) * u128::from(frame.timebase_num));
        ticks.min(u128::from(u64::MAX)) as u64
    };
    let mut packet = EncodedPacket::new(Codec::Audio(AudioCodec::AacLc), frame.pts, frame.adts)
        .with_timebase(frame.timebase_num, frame.timebase_den)
        .with_duration(duration)
        .with_format(liucast_codec::BitstreamFormat::AacAdts)
        .with_keyframe(true);
    packet.track_id = 2;
    packet
}

pub(crate) struct NativeProbeBackend {
    pub(crate) info: EncoderBackendInfo,
}

impl EncoderBackend for NativeProbeBackend {
    fn info(&self) -> EncoderBackendInfo {
        self.info.clone()
    }

    fn open(&self, _settings: &EncoderSettings) -> Result<Box<dyn EncoderSession>, EncoderError> {
        Err(EncoderError::NotLive {
            backend: self.info.kind,
            reason: self.info.reason.clone(),
        })
    }
}

pub struct EncoderPlan {
    pub selected: EncoderBackendInfo,
    pub fallbacks: Vec<EncoderBackendInfo>,
    pub live: bool,
}

pub struct OpenEncoder {
    pub info: EncoderBackendInfo,
    pub session: Box<dyn EncoderSession>,
}

pub struct EncoderRegistry {
    backends: Vec<Box<dyn EncoderBackend>>,
}

impl Default for EncoderRegistry {
    fn default() -> Self {
        Self::platform()
    }
}

impl EncoderRegistry {
    pub fn new(backends: Vec<Box<dyn EncoderBackend>>) -> Self {
        Self { backends }
    }

    pub fn platform() -> Self {
        let mut backends: Vec<Box<dyn EncoderBackend>> = native::backends();
        backends.push(Box::new(SoftwareBackend));
        Self { backends }
    }

    pub fn backends(&self) -> Vec<EncoderBackendInfo> {
        self.backends.iter().map(|backend| backend.info()).collect()
    }

    pub fn plan(
        &self,
        settings: &EncoderSettings,
        preference: Option<EncoderBackendKind>,
        allow_contract: bool,
    ) -> Result<EncoderPlan, EncoderError> {
        settings.validate()?;
        let required = settings.required_codecs();
        let mut candidates: Vec<(usize, EncoderBackendInfo)> = self
            .backends
            .iter()
            .enumerate()
            .map(|(index, backend)| (index, backend.info()))
            .filter(|(_, info)| {
                required.iter().all(|codec| info.supports(*codec))
                    && (info.availability.is_live()
                        || (allow_contract
                            && matches!(
                                info.availability,
                                Availability::Detected | Availability::Contract
                            )))
            })
            .collect();
        if candidates.is_empty() {
            return Err(EncoderError::NoLiveBackend {
                reason: format!(
                    "no backend supports {}",
                    required
                        .iter()
                        .map(|codec| codec.name())
                        .collect::<Vec<_>>()
                        .join("+")
                ),
            });
        }
        candidates.sort_by_key(|(index, info)| {
            let availability = match info.availability {
                Availability::Live => 0,
                Availability::Detected => 1,
                Availability::Contract => 2,
                Availability::Pending => 3,
                Availability::Unavailable => 4,
            };
            (
                if info.availability.is_live() { 0 } else { 1 },
                if preference == Some(info.kind) { 0 } else { 1 },
                availability,
                if info.hardware { 0 } else { 1 },
                *index,
            )
        });
        let live = candidates
            .iter()
            .any(|(_, info)| info.availability.is_live());
        let selected = candidates[0].1.clone();
        if !live && !allow_contract {
            return Err(EncoderError::NoLiveBackend {
                reason: format!(
                    "best candidate {} is {:?}: {}",
                    selected.kind.name(),
                    selected.availability,
                    selected.reason
                ),
            });
        }
        let live = selected.availability.is_live();
        Ok(EncoderPlan {
            selected,
            fallbacks: candidates
                .into_iter()
                .skip(1)
                .map(|(_, info)| info)
                .collect(),
            live,
        })
    }

    pub fn open(
        &self,
        settings: &EncoderSettings,
        preference: Option<EncoderBackendKind>,
    ) -> Result<OpenEncoder, EncoderError> {
        settings.validate()?;
        let required = settings.required_codecs();
        let mut candidates: Vec<(usize, EncoderBackendInfo)> = self
            .backends
            .iter()
            .enumerate()
            .map(|(index, backend)| (index, backend.info()))
            .filter(|(_, info)| {
                info.availability.is_live() && required.iter().all(|codec| info.supports(*codec))
            })
            .collect();
        candidates.sort_by_key(|(index, info)| {
            (
                if preference == Some(info.kind) { 0 } else { 1 },
                if info.hardware { 0 } else { 1 },
                *index,
            )
        });
        if candidates.is_empty() {
            return Err(EncoderError::NoLiveBackend {
                reason: "no live backend supports the requested codecs".into(),
            });
        }
        let mut errors = Vec::new();
        for (index, info) in candidates {
            match self.backends[index].open(settings) {
                Ok(session) => return Ok(OpenEncoder { info, session }),
                Err(error) => errors.push(format!("{}: {error}", info.kind.name())),
            }
        }
        Err(EncoderError::NoLiveBackend {
            reason: errors.join("; "),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_codec::{FrameRate, VideoProfile};

    struct FailingBackend;

    impl EncoderBackend for FailingBackend {
        fn info(&self) -> EncoderBackendInfo {
            EncoderBackendInfo {
                kind: EncoderBackendKind::Nvenc,
                name: "failing test hardware".into(),
                hardware: true,
                supported_codecs: vec![Codec::Video(VideoCodec::RawRgba)],
                availability: Availability::Live,
                reason: "test backend".into(),
            }
        }

        fn open(
            &self,
            _settings: &EncoderSettings,
        ) -> Result<Box<dyn EncoderSession>, EncoderError> {
            Err(EncoderError::Backend("injected failure".into()))
        }
    }

    fn raw_settings() -> EncoderSettings {
        EncoderSettings::new(
            Some(VideoParameters::new(
                VideoCodec::RawRgba,
                2,
                2,
                FrameRate::fps(30),
            )),
            Some(AudioParameters::new(AudioCodec::PcmS16Le, 48_000, 1)),
        )
    }

    #[test]
    fn registry_exposes_platform_backends_with_honest_states() {
        let registry = EncoderRegistry::platform();
        let infos = registry.backends();
        assert!(infos
            .iter()
            .any(|info| info.kind == EncoderBackendKind::Software
                && info.availability == Availability::Live));
        assert!(infos.iter().any(|info| info.hardware));
        for info in &infos {
            assert!(!info.name.is_empty());
            assert!(!info.reason.is_empty());
        }
    }

    #[test]
    fn software_raw_and_pcm_sessions_are_end_to_end() {
        let registry = EncoderRegistry::new(vec![Box::new(SoftwareBackend)]);
        let settings = raw_settings();
        let mut opened = registry.open(&settings, None).unwrap();
        let frame = VideoFrame {
            width: 2,
            height: 2,
            format: PixelFormat::Rgba8,
            stride: 8,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 30,
            data: vec![7; 16],
        };
        let packets = opened.session.encode_video(&frame).unwrap();
        assert_eq!(packets[0].codec, Codec::Video(VideoCodec::RawRgba));
        assert_eq!(packets[0].data, vec![7; 16]);
        let audio = AudioBuffer {
            sample_rate: 48_000,
            channels: 1,
            format: AudioSampleFormat::PcmS16Le,
            pts: 0,
            timebase_num: 1,
            timebase_den: 48_000,
            data: vec![0; 32],
        };
        assert_eq!(
            opened.session.encode_audio(&audio).unwrap()[0].codec,
            Codec::Audio(AudioCodec::PcmS16Le)
        );
        // 32 PCM bytes = 16 mono samples at 48 kHz -> 16 ticks in a 1/48000 timebase.
        assert_eq!(opened.session.encode_audio(&audio).unwrap()[0].duration, 16);
    }

    #[test]
    fn fallback_skips_failed_hardware_and_uses_live_software() {
        let registry =
            EncoderRegistry::new(vec![Box::new(FailingBackend), Box::new(SoftwareBackend)]);
        let opened = registry.open(&raw_settings(), None).unwrap();
        assert_eq!(opened.info.kind, EncoderBackendKind::Software);
    }

    #[test]
    fn software_aac_lc_session_is_end_to_end() {
        let registry = EncoderRegistry::new(vec![Box::new(SoftwareBackend)]);
        let audio = AudioParameters {
            codec: AudioCodec::AacLc,
            sample_rate: 48_000,
            channels: 2,
            bitrate_bps: 128_000,
        };
        let settings = EncoderSettings::new(None, Some(audio.clone()));
        let mut opened = registry.open(&settings, None).unwrap();
        assert_eq!(opened.info.kind, EncoderBackendKind::Software);
        let mut packets = Vec::new();
        for buffer in 0..25_u32 {
            let mut data = Vec::with_capacity(960 * 4);
            for sample in 0..960_u32 {
                let value: i16 = if (sample < 480) == (buffer % 2 == 0) {
                    1_000
                } else {
                    -1_000
                };
                data.extend_from_slice(&value.to_le_bytes());
                data.extend_from_slice(&value.to_le_bytes());
            }
            let buffer = AudioBuffer {
                sample_rate: 48_000,
                channels: 2,
                format: AudioSampleFormat::PcmS16Le,
                pts: i64::from(buffer) * 960,
                timebase_num: 1,
                timebase_den: 48_000,
                data,
            };
            packets.extend(opened.session.encode_audio(&buffer).unwrap());
        }
        let flushed = opened.session.flush().unwrap();
        assert_eq!(flushed.len(), 1);
        packets.extend(flushed);
        assert!(opened.session.flush().unwrap().is_empty());
        assert_eq!(packets.len(), 24);
        let mut total_samples = 0_u32;
        for (index, packet) in packets.iter().enumerate() {
            assert_eq!(packet.codec, Codec::Audio(AudioCodec::AacLc));
            assert_eq!(packet.track_id, 2);
            assert_eq!(packet.format, liucast_codec::BitstreamFormat::AacAdts);
            assert!(packet.keyframe);
            assert_eq!(&packet.data[..2], &[0xff, 0xf1]);
            assert!(packet.data.len() <= 341 + 7);
            assert_eq!(packet.duration, 1024);
            assert_eq!(packet.pts, index as i64 * 1024);
            assert_eq!(packet.timebase_den, 48_000);
            total_samples += 1024;
        }
        // 24000 input samples -> 23 full frames + 1 zero-padded flush frame.
        assert_eq!(total_samples, 24 * 1024);
    }

    #[test]
    fn software_aac_lc_accepts_mono_and_44100_and_rejects_bad_input() {
        let registry = EncoderRegistry::new(vec![Box::new(SoftwareBackend)]);
        for (rate, channels, bitrate) in [(48_000, 1, 64_000), (44_100, 2, 128_000)] {
            let audio = AudioParameters {
                codec: AudioCodec::AacLc,
                sample_rate: rate,
                channels,
                bitrate_bps: bitrate,
            };
            let settings = EncoderSettings::new(None, Some(audio));
            let mut opened = registry.open(&settings, None).unwrap();
            let buffer = AudioBuffer {
                sample_rate: rate,
                channels,
                format: AudioSampleFormat::PcmS16Le,
                pts: 0,
                timebase_num: 1,
                timebase_den: rate,
                data: vec![0; 1024 * usize::from(channels) * 2],
            };
            let packets = opened.session.encode_audio(&buffer).unwrap();
            assert_eq!(packets.len(), 1);
            assert_eq!(packets[0].codec, Codec::Audio(AudioCodec::AacLc));
            // Sample rate mismatch must be rejected instead of producing wrong rate audio.
            let wrong_rate = AudioBuffer {
                sample_rate: 22_050,
                ..buffer
            };
            assert!(opened.session.encode_audio(&wrong_rate).is_err());
        }
        // H.264 + AAC still has no live backend (no software H.264).
        let video = VideoParameters::new(VideoCodec::H264, 1280, 720, FrameRate::fps(30));
        let audio = AudioParameters::new(AudioCodec::AacLc, 48_000, 2);
        let settings = EncoderSettings::new(Some(video), Some(audio));
        assert!(matches!(
            registry.open(&settings, None),
            Err(EncoderError::NoLiveBackend { .. })
        ));
        // Opus stays contract-only.
        let opus = EncoderSettings::new(
            None,
            Some(AudioParameters::new(AudioCodec::Opus, 48_000, 2)),
        );
        assert!(matches!(
            registry.open(&opus, None),
            Err(EncoderError::NoLiveBackend { .. })
        ));
    }

    #[test]
    fn plans_reject_compressed_codecs_without_a_live_backend() {
        let registry = EncoderRegistry::new(vec![Box::new(SoftwareBackend)]);
        let settings = EncoderSettings::new(
            Some(VideoParameters {
                codec: VideoCodec::H264,
                width: 1280,
                height: 720,
                frame_rate: FrameRate::fps(30),
                profile: VideoProfile::H264High,
                level: 41,
                bit_depth: 8,
                chroma: liucast_codec::ChromaSubsampling::Yuv420,
                bitrate_kbps: 4_000,
                max_b_frames: 0,
            }),
            None,
        );
        assert!(matches!(
            registry.plan(&settings, None, false),
            Err(EncoderError::NoLiveBackend { .. })
        ));
    }
}
