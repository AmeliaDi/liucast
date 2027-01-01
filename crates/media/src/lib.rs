mod recording_file;

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use liucast_codec::{AudioCodec, EncodedPacket, VideoCodec};
use liucast_container::{
    flv::{FlvMuxer, FlvTrack},
    fmp4::{Fmp4Muxer, Fmp4Track},
    ContainerError, Muxer, TrackSpec,
};
use liucast_core::{EncoderKind, StreamService, StreamTarget};
use liucast_mkv::{MkvMuxer, Track, TrackCodec, TrackKind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordingContainer {
    Mkv,
    Flv,
    Fmp4,
}

#[derive(Clone, Debug)]
pub struct RecordingConfig {
    pub output_path: PathBuf,
    pub container: RecordingContainer,
    pub video_codec: VideoCodec,
    pub audio_codec: AudioCodec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub sample_rate: u32,
    pub channels: u16,
    pub video_bitrate_kbps: u32,
    pub audio_bitrate_bps: u32,
    pub desktop_audio: bool,
    pub microphone: bool,
    pub encoder: EncoderKind,
}

impl RecordingConfig {
    pub fn new(output_path: impl Into<PathBuf>) -> Self {
        Self {
            output_path: output_path.into(),
            container: RecordingContainer::Mkv,
            video_codec: VideoCodec::RawRgba,
            audio_codec: AudioCodec::PcmS16Le,
            width: 1920,
            height: 1080,
            fps: 60,
            sample_rate: 48_000,
            channels: 2,
            video_bitrate_kbps: 6_000,
            audio_bitrate_bps: 160_000,
            desktop_audio: true,
            microphone: true,
            encoder: EncoderKind::X264,
        }
    }

    pub fn frame_period(&self) -> Duration {
        Duration::from_secs_f64(1.0 / f64::from(self.fps.max(1)))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordingSummary {
    pub output_path: PathBuf,
    pub bytes_written: u64,
    pub duration: Duration,
}

#[derive(Clone)]
pub struct StreamConfig {
    pub server_url: String,
    pub stream_key: String,
}

impl StreamConfig {
    pub fn new(
        server_url: impl Into<String>,
        stream_key: impl Into<String>,
    ) -> Result<Self, MediaError> {
        let config = Self {
            server_url: server_url.into(),
            stream_key: stream_key.into(),
        };
        let target = StreamTarget {
            service: StreamService::Custom,
            server_url: config.server_url.clone(),
            credential_id: "stream-key".into(),
        };
        target.validate().map_err(MediaError::Core)?;
        if config.stream_key.trim().is_empty() {
            return Err(MediaError::MissingStreamKey);
        }
        Ok(config)
    }
}

impl fmt::Debug for StreamConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamConfig")
            .field("server_url", &self.server_url)
            .field("stream_key", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StreamStats {
    pub bytes_sent: u64,
    pub connected: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecorderEvent {
    Error(String),
    EndOfStream,
    StreamError(String),
    StreamEnded,
}

#[derive(Debug)]
pub enum MediaError {
    AlreadyRecording,
    NotRecording,
    NotStreaming,
    MissingStreamKey,
    Core(liucast_core::CoreError),
    Io(String),
    Mkv(String),
    Codec(String),
    Container(String),
    Unsupported(&'static str),
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRecording => write!(f, "a recording is already active"),
            Self::NotRecording => write!(f, "no recording is active"),
            Self::NotStreaming => write!(f, "no stream is active"),
            Self::MissingStreamKey => write!(f, "a stream key is required"),
            Self::Core(error) => write!(f, "invalid stream configuration: {error}"),
            Self::Io(message) => write!(f, "media I/O error: {message}"),
            Self::Mkv(message) => write!(f, "MKV error: {message}"),
            Self::Codec(message) => write!(f, "codec error: {message}"),
            Self::Container(message) => write!(f, "container error: {message}"),
            Self::Unsupported(feature) => write!(f, "unsupported: {feature}"),
        }
    }
}

impl std::error::Error for MediaError {}

impl From<liucast_mkv::MkvError> for MediaError {
    fn from(error: liucast_mkv::MkvError) -> Self {
        Self::Mkv(error.to_string())
    }
}

impl From<liucast_codec::CodecError> for MediaError {
    fn from(error: liucast_codec::CodecError) -> Self {
        Self::Codec(error.to_string())
    }
}

impl From<ContainerError> for MediaError {
    fn from(error: ContainerError) -> Self {
        Self::Container(error.to_string())
    }
}

pub trait CaptureSource: Send {
    fn video_frame(&mut self, frame_index: u64) -> Vec<u8>;
    fn audio_frame(&mut self, frame_index: u64) -> Vec<u8>;
}

pub enum RecordingSource {
    Synthetic,
    Custom(Box<dyn CaptureSource>),
}

pub trait MediaSession {
    fn stop(&mut self) -> Result<RecordingSummary, MediaError>;
    fn bytes_written(&self) -> u64;
}

pub trait MediaBackend: Send {
    fn start(
        &mut self,
        config: &RecordingConfig,
        source: RecordingSource,
    ) -> Result<Box<dyn MediaSession>, MediaError>;
}

#[derive(Default)]
pub struct SyntheticBackend;

impl MediaBackend for SyntheticBackend {
    fn start(
        &mut self,
        config: &RecordingConfig,
        source: RecordingSource,
    ) -> Result<Box<dyn MediaSession>, MediaError> {
        if config.container != RecordingContainer::Mkv
            || config.video_codec != VideoCodec::RawRgba
            || config.audio_codec != AudioCodec::PcmS16Le
        {
            return Err(MediaError::Unsupported(
                "the synthetic recorder only writes raw video/PCM to MKV; use PacketRecorder with encoded packets",
            ));
        }
        let source: Box<dyn CaptureSource> = match source {
            RecordingSource::Synthetic => Box::new(SyntheticCapture::new(config)),
            RecordingSource::Custom(source) => source,
        };
        Ok(Box::new(SyntheticSession::start(config.clone(), source)?))
    }
}

#[derive(Clone, Debug)]
pub struct EncodedRecordingConfig {
    pub output_path: PathBuf,
    pub container: RecordingContainer,
    pub tracks: Vec<TrackSpec>,
}

pub struct PacketRecordingSession {
    output_path: PathBuf,
    muxer: Option<PacketMuxer>,
    started: Instant,
}

enum PacketMuxer {
    Mkv(MkvMuxer<Box<dyn std::io::Write + Send>>),
    Flv(FlvMuxer<Box<dyn std::io::Write + Send>>),
    Fmp4(Fmp4Muxer<Box<dyn std::io::Write + Send>>),
}

impl PacketMuxer {
    fn checkpoint(&mut self) -> Result<(), MediaError> {
        match self {
            Self::Mkv(muxer) => muxer.flush().map_err(MediaError::from),
            Self::Fmp4(_) | Self::Flv(_) => Err(MediaError::Unsupported(
                "checkpoint requires the streaming MKV container",
            )),
        }
    }

    fn write_packet(&mut self, packet: &EncodedPacket) -> Result<(), MediaError> {
        match self {
            Self::Mkv(muxer) => muxer.write_packet(packet).map_err(MediaError::from),
            Self::Flv(muxer) => Muxer::write_packet(muxer, packet).map_err(MediaError::from),
            Self::Fmp4(muxer) => Muxer::write_packet(muxer, packet).map_err(MediaError::from),
        }
    }

    fn bytes_written(&self) -> u64 {
        match self {
            Self::Mkv(muxer) => muxer.bytes_written(),
            Self::Flv(muxer) => Muxer::bytes_written(muxer),
            Self::Fmp4(muxer) => Muxer::bytes_written(muxer),
        }
    }

    fn finish(self) -> Result<Box<dyn std::io::Write + Send>, MediaError> {
        match self {
            Self::Mkv(muxer) => muxer.finish().map_err(MediaError::from),
            Self::Flv(muxer) => Muxer::finish(muxer).map_err(MediaError::from),
            Self::Fmp4(muxer) => Muxer::finish(muxer).map_err(MediaError::from),
        }
    }
}

impl PacketRecordingSession {
    pub fn start(config: EncodedRecordingConfig) -> Result<Self, MediaError> {
        if config.tracks.is_empty() {
            return Err(MediaError::Io(
                "encoded recording requires at least one track".into(),
            ));
        }
        if let Some(parent) = config.output_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| MediaError::Io(error.to_string()))?;
            }
        }
        let file = std::fs::File::create(&config.output_path)
            .map_err(|error| MediaError::Io(error.to_string()))?;
        let writer: Box<dyn std::io::Write + Send> = Box::new(recording_file::RecordingFile(file));
        let muxer: PacketMuxer = match config.container {
            RecordingContainer::Mkv => {
                let tracks = liucast_container::mkv_tracks(&config.tracks)?;
                PacketMuxer::Mkv(MkvMuxer::new(writer, tracks).map_err(ContainerError::from)?)
            }
            RecordingContainer::Flv => {
                let tracks = config
                    .tracks
                    .iter()
                    .map(|track| FlvTrack {
                        track_id: track.id,
                        config: track.config.clone(),
                    })
                    .collect();
                PacketMuxer::Flv(FlvMuxer::new(writer, tracks)?)
            }
            RecordingContainer::Fmp4 => {
                let tracks = config
                    .tracks
                    .iter()
                    .cloned()
                    .map(Fmp4Track::new)
                    .collect::<Result<Vec<_>, _>>()?;
                PacketMuxer::Fmp4(Fmp4Muxer::new(writer, tracks)?)
            }
        };
        Ok(Self {
            output_path: config.output_path,
            muxer: Some(muxer),
            started: Instant::now(),
        })
    }

    pub fn write_packet(&mut self, packet: &EncodedPacket) -> Result<(), MediaError> {
        self.muxer
            .as_mut()
            .ok_or(MediaError::NotRecording)?
            .write_packet(packet)
    }

    pub fn bytes_written(&self) -> u64 {
        self.muxer
            .as_ref()
            .map(|muxer| muxer.bytes_written())
            .unwrap_or(0)
    }

    /// Flushes complete MKV blocks and syncs file data without finalizing the session.
    pub fn checkpoint(&mut self) -> Result<(), MediaError> {
        self.muxer
            .as_mut()
            .ok_or(MediaError::NotRecording)?
            .checkpoint()
    }

    pub fn finish(mut self) -> Result<RecordingSummary, MediaError> {
        let muxer = self.muxer.take().ok_or(MediaError::NotRecording)?;
        let _ = muxer.finish()?;
        let bytes = std::fs::metadata(&self.output_path)
            .map_err(|error| MediaError::Io(error.to_string()))?
            .len();
        Ok(RecordingSummary {
            output_path: self.output_path,
            bytes_written: bytes,
            duration: self.started.elapsed(),
        })
    }
}

pub struct PacketRecorder {
    config: EncodedRecordingConfig,
    session: Option<PacketRecordingSession>,
}

impl PacketRecorder {
    pub fn new(config: EncodedRecordingConfig) -> Self {
        Self {
            config,
            session: None,
        }
    }

    pub fn start(&mut self) -> Result<(), MediaError> {
        if self.session.is_some() {
            return Err(MediaError::AlreadyRecording);
        }
        self.session = Some(PacketRecordingSession::start(self.config.clone())?);
        Ok(())
    }

    pub fn write_packet(&mut self, packet: &EncodedPacket) -> Result<(), MediaError> {
        self.session
            .as_mut()
            .ok_or(MediaError::NotRecording)?
            .write_packet(packet)
    }

    pub fn is_recording(&self) -> bool {
        self.session.is_some()
    }

    pub fn checkpoint(&mut self) -> Result<(), MediaError> {
        self.session
            .as_mut()
            .ok_or(MediaError::NotRecording)?
            .checkpoint()
    }

    pub fn bytes_written(&self) -> Option<u64> {
        self.session
            .as_ref()
            .map(PacketRecordingSession::bytes_written)
    }

    pub fn finish(&mut self) -> Result<RecordingSummary, MediaError> {
        self.session
            .take()
            .ok_or(MediaError::NotRecording)?
            .finish()
    }
}

impl Drop for PacketRecorder {
    fn drop(&mut self) {
        if let Some(session) = self.session.take() {
            if let Err(error) = session.finish() {
                liucast_log::error!("media", "recording finalization failed: {error}");
            }
        }
    }
}

pub struct Recorder {
    config: RecordingConfig,
    backend: Box<dyn MediaBackend>,
    active: Option<Box<dyn MediaSession>>,
}

impl Recorder {
    pub fn new(config: RecordingConfig) -> Self {
        Self {
            config,
            backend: Box::new(SyntheticBackend),
            active: None,
        }
    }

    pub fn with_backend(config: RecordingConfig, backend: Box<dyn MediaBackend>) -> Self {
        Self {
            config,
            backend,
            active: None,
        }
    }

    pub fn is_recording(&self) -> bool {
        self.active.is_some()
    }

    pub fn start(&mut self, source: RecordingSource) -> Result<(), MediaError> {
        if self.active.is_some() {
            return Err(MediaError::AlreadyRecording);
        }
        if let Some(parent) = self.config.output_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| MediaError::Io(error.to_string()))?;
            }
        }
        self.active = Some(self.backend.start(&self.config, source)?);
        Ok(())
    }

    pub fn stop(&mut self) -> Result<RecordingSummary, MediaError> {
        let mut active = self.active.take().ok_or(MediaError::NotRecording)?;
        active.stop()
    }

    pub fn start_stream(&mut self, _config: StreamConfig) -> Result<(), MediaError> {
        if self.active.is_none() {
            return Err(MediaError::NotRecording);
        }
        Err(MediaError::Unsupported(
            "portable RTMP media backend requires H.264/AAC encoders",
        ))
    }

    pub fn stop_stream(&mut self) -> Result<(), MediaError> {
        Err(MediaError::NotStreaming)
    }

    pub fn is_streaming(&self) -> bool {
        false
    }

    pub fn stream_stats(&self) -> Option<StreamStats> {
        None
    }

    pub fn poll_event(&self) -> Option<RecorderEvent> {
        None
    }

    pub fn bytes_written(&self) -> Option<u64> {
        self.active.as_ref().map(|active| active.bytes_written())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if let Some(mut active) = self.active.take() {
            let _ = active.stop();
        }
    }
}

struct SyntheticCapture {
    width: u32,
    height: u32,
    sample_rate: u32,
    channels: u16,
}

impl SyntheticCapture {
    fn new(config: &RecordingConfig) -> Self {
        Self {
            width: config.width,
            height: config.height,
            sample_rate: config.sample_rate,
            channels: config.channels,
        }
    }
}

impl CaptureSource for SyntheticCapture {
    // TODO(opt-hw): synthetic fill is allocation-bound; replace with a reusable
    // frame pool or SIMD memset-like generator when profiling real capture.
    fn video_frame(&mut self, frame_index: u64) -> Vec<u8> {
        let pixel = (frame_index.wrapping_mul(7) % 251) as u8;
        vec![pixel; self.width as usize * self.height as usize * 4]
    }

    fn audio_frame(&mut self, frame_index: u64) -> Vec<u8> {
        let samples = self.sample_rate as usize / 50;
        let mut bytes = Vec::with_capacity(samples * self.channels as usize * 2);
        for sample in 0..samples {
            let value = if (sample + frame_index as usize) % 48 < 24 {
                1024_i16
            } else {
                -1024_i16
            };
            for _ in 0..self.channels {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        bytes
    }
}

struct SyntheticSession {
    stop: Sender<()>,
    handle: Option<JoinHandle<Result<RecordingSummary, MediaError>>>,
    bytes_written: Arc<AtomicU64>,
}

impl SyntheticSession {
    // TODO(opt-hw): frame scheduling currently uses elapsed-time polling and
    // thread::sleep. A native monotonic timer/absolute sleep would reduce
    // jitter; measure before adding OS-specific scheduling code.
    fn start(
        config: RecordingConfig,
        mut source: Box<dyn CaptureSource>,
    ) -> Result<Self, MediaError> {
        let file = std::fs::File::create(&config.output_path)
            .map_err(|error| MediaError::Io(error.to_string()))?;
        let (stop_tx, stop_rx) = channel();
        let bytes_written = Arc::new(AtomicU64::new(0));
        let thread_bytes = Arc::clone(&bytes_written);
        let handle = thread::spawn(move || {
            let tracks = vec![
                Track {
                    id: 1,
                    kind: TrackKind::Video,
                    codec: TrackCodec::UncompressedVideo {
                        width: config.width,
                        height: config.height,
                    },
                    name: "screen".into(),
                },
                Track {
                    id: 2,
                    kind: TrackKind::Audio,
                    codec: TrackCodec::PcmS16Le {
                        sample_rate: config.sample_rate,
                        channels: config.channels,
                    },
                    name: "audio".into(),
                },
            ];
            let mut muxer = MkvMuxer::new(file, tracks)?;
            let started = Instant::now();
            let frame_period = config.frame_period();
            let audio_period = Duration::from_millis(20);
            let mut next_video = Duration::ZERO;
            let mut next_audio = Duration::ZERO;
            let mut video_index = 0_u64;
            let mut audio_index = 0_u64;

            loop {
                match stop_rx.try_recv() {
                    Ok(()) | Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
                let elapsed = started.elapsed();
                if elapsed >= next_video {
                    let frame = source.video_frame(video_index);
                    muxer.write_frame(1, elapsed.as_millis() as u64, true, &frame)?;
                    video_index += 1;
                    next_video += frame_period;
                }
                if elapsed >= next_audio {
                    let frame = source.audio_frame(audio_index);
                    muxer.write_frame(2, elapsed.as_millis() as u64, true, &frame)?;
                    audio_index += 1;
                    next_audio += audio_period;
                }
                thread_bytes.store(muxer.bytes_written(), Ordering::Relaxed);
                thread::sleep(Duration::from_millis(1));
            }

            let _ = muxer.finish()?;
            let bytes = std::fs::metadata(&config.output_path)
                .map_err(|error| MediaError::Io(error.to_string()))?
                .len();
            thread_bytes.store(bytes, Ordering::Relaxed);
            Ok(RecordingSummary {
                output_path: config.output_path,
                bytes_written: bytes,
                duration: started.elapsed(),
            })
        });

        Ok(Self {
            stop: stop_tx,
            handle: Some(handle),
            bytes_written,
        })
    }
}

impl MediaSession for SyntheticSession {
    fn stop(&mut self) -> Result<RecordingSummary, MediaError> {
        let _ = self.stop.send(());
        let handle = self
            .handle
            .take()
            .ok_or_else(|| MediaError::Io("recording thread missing".into()))?;
        handle
            .join()
            .map_err(|_| MediaError::Io("recording thread panicked".into()))?
    }

    // TODO(opt-hw): Relaxed is sufficient for a progress counter on all supported
    // architectures, but the Arc allocation and cache-line contention should be
    // revisited if many producers ever share this counter.
    fn bytes_written(&self) -> u64 {
        self.bytes_written.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_mkv::parse_mkv;

    fn test_config(path: impl Into<PathBuf>) -> RecordingConfig {
        let mut config = RecordingConfig::new(path);
        config.width = 16;
        config.height = 16;
        config.fps = 30;
        config.sample_rate = 8_000;
        config.channels = 1;
        config
    }

    #[test]
    fn synthetic_recording_writes_a_parseable_mkv() {
        let path = std::env::temp_dir().join(format!(
            "liucast-portable-{}-{}.mkv",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut recorder = Recorder::new(test_config(&path));
        recorder.start(RecordingSource::Synthetic).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let summary = recorder.stop().unwrap();
        assert!(summary.bytes_written > 1_000);
        assert_eq!(
            summary.bytes_written,
            std::fs::metadata(&path).unwrap().len()
        );
        assert!(!recorder.is_recording());

        let bytes = std::fs::read(&path).unwrap();
        let parsed = parse_mkv(&bytes).unwrap();
        assert_eq!(parsed.tracks.len(), 2);
        assert!(!parsed.blocks.is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn stream_requires_recording_and_reports_unsupported_codecs() {
        let path = std::env::temp_dir().join(format!(
            "liucast-stream-unsupported-{}-{}.mkv",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut recorder = Recorder::new(test_config(&path));
        let stream = StreamConfig::new("rtmp://localhost/live", "key").unwrap();
        assert!(matches!(
            recorder.start_stream(stream.clone()),
            Err(MediaError::NotRecording)
        ));

        recorder.start(RecordingSource::Synthetic).unwrap();
        assert!(matches!(
            recorder.start_stream(stream),
            Err(MediaError::Unsupported(_))
        ));
        assert!(recorder.is_recording());
        assert!(recorder.stop().unwrap().bytes_written > 0);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn dropping_recorder_finalizes_the_mkv() {
        let path = std::env::temp_dir().join(format!(
            "liucast-drop-{}-{}.mkv",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        {
            let mut recorder = Recorder::new(test_config(&path));
            recorder.start(RecordingSource::Synthetic).unwrap();
            std::thread::sleep(Duration::from_millis(60));
        }
        let bytes = std::fs::read(&path).unwrap();
        assert!(!parse_mkv(&bytes).unwrap().blocks.is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn unwritable_output_fails_before_recording_becomes_active() {
        let directory = std::env::temp_dir();
        let mut recorder = Recorder::new(test_config(directory));
        assert!(recorder.start(RecordingSource::Synthetic).is_err());
        assert!(!recorder.is_recording());
    }

    fn encoded_recording_fixture() -> (
        Vec<liucast_container::TrackSpec>,
        EncodedPacket,
        EncodedPacket,
    ) {
        use liucast_codec::{
            AudioCodec, AudioParameters, Codec, CodecConfig, FrameRate, VideoCodec, VideoParameters,
        };
        use liucast_container::TrackSpec;

        let video = CodecConfig::video(VideoParameters::new(
            VideoCodec::H264,
            16,
            16,
            FrameRate::fps(30),
        ))
        .unwrap();
        let audio = CodecConfig::audio(AudioParameters::new(AudioCodec::AacLc, 48_000, 2)).unwrap();
        let tracks = vec![
            TrackSpec::new(1, video.clone()).named("video"),
            TrackSpec::new(2, audio.clone()).named("audio"),
        ];
        let video_packet = EncodedPacket::new(
            Codec::Video(VideoCodec::H264),
            0,
            liucast_codec::bitstream::annexb_nal(&[0x65], &[0x88, 0x84]),
        )
        .with_track(1)
        .with_format(liucast_codec::BitstreamFormat::AnnexB)
        .with_keyframe(true)
        .with_timebase(1, 90_000)
        .with_duration(3_000);
        let adts = liucast_codec::audio::adts_header(audio.audio.as_ref().unwrap(), 3).unwrap();
        let mut adts_frame = adts;
        adts_frame.extend_from_slice(&[1, 2, 3]);
        let audio_packet = EncodedPacket::new(Codec::Audio(AudioCodec::AacLc), 0, adts_frame)
            .with_track(2)
            .with_format(liucast_codec::BitstreamFormat::AacAdts)
            .with_keyframe(true)
            .with_timebase(1, 48_000)
            .with_duration(1_024);

        (tracks, video_packet, audio_packet)
    }

    #[test]
    fn packet_recorder_writes_mkv_flv_and_fmp4() {
        use liucast_container::top_level_boxes;
        let (tracks, video_packet, audio_packet) = encoded_recording_fixture();

        for container in [
            RecordingContainer::Mkv,
            RecordingContainer::Flv,
            RecordingContainer::Fmp4,
        ] {
            let path = std::env::temp_dir().join(format!(
                "liucast-packet-{:?}-{}-{}.bin",
                container,
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let mut recorder = PacketRecorder::new(EncodedRecordingConfig {
                output_path: path.clone(),
                container,
                tracks: tracks.clone(),
            });
            assert!(matches!(
                recorder.checkpoint(),
                Err(MediaError::NotRecording)
            ));
            recorder.start().unwrap();
            recorder.write_packet(&video_packet).unwrap();
            recorder.write_packet(&audio_packet).unwrap();
            if container == RecordingContainer::Mkv {
                recorder.checkpoint().unwrap();
            } else {
                assert!(matches!(
                    recorder.checkpoint(),
                    Err(MediaError::Unsupported(_))
                ));
            }
            assert!(recorder.finish().unwrap().bytes_written > 0);
            assert!(matches!(
                recorder.checkpoint(),
                Err(MediaError::NotRecording)
            ));
            let bytes = std::fs::read(&path).unwrap();
            match container {
                RecordingContainer::Mkv => {
                    let parsed = liucast_mkv::parse_mkv(&bytes).unwrap();
                    assert_eq!(parsed.tracks[0].codec_id, "V_MPEG4/ISO/AVC");
                    assert_eq!(parsed.tracks[1].codec_id, "A_AAC");
                    assert_eq!(parsed.blocks.len(), 2);
                }

                RecordingContainer::Flv => {
                    assert_eq!(&bytes[..3], b"FLV");
                    assert!(bytes.windows(2).any(|window| window == [0xaf, 1]));
                }
                RecordingContainer::Fmp4 => {
                    let boxes = top_level_boxes(&bytes);
                    assert!(boxes.iter().any(|(kind, _)| kind == b"ftyp"));
                    assert!(boxes.iter().any(|(kind, _)| kind == b"moov"));
                    assert!(boxes.iter().any(|(kind, _)| kind == b"moof"));
                    assert!(boxes.iter().any(|(kind, _)| kind == b"mdat"));
                }
            }
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn mkv_checkpoint_recovers_audio_and_video_after_exit_without_drop() {
        const CHILD_PATH: &str = "LIUCAST_TEST_MKV_CHECKPOINT_CHILD_PATH";
        let (tracks, video, audio) = encoded_recording_fixture();
        if let Some(path) = std::env::var_os(CHILD_PATH) {
            let mut recorder = PacketRecorder::new(EncodedRecordingConfig {
                output_path: PathBuf::from(path),
                container: RecordingContainer::Mkv,
                tracks,
            });
            recorder.start().unwrap();
            for timestamp in [0, 33, 66] {
                for packet in [&video, &audio] {
                    let mut packet = packet.clone().with_timebase(1, 1000);
                    packet.pts = timestamp;
                    packet.dts = timestamp;
                    recorder.write_packet(&packet).unwrap();
                }
            }
            recorder.checkpoint().unwrap();
            std::process::exit(86);
        }
        let path = std::env::temp_dir().join(format!(
            "liucast-checkpoint-{}-{}.mkv",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::mkv_checkpoint_recovers_audio_and_video_after_exit_without_drop",
                "--nocapture",
            ])
            .env(CHILD_PATH, &path)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(86));
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let complete = liucast_mkv::parse_mkv(&bytes).unwrap();
        assert_eq!(complete.tracks.len(), 2);
        assert_eq!(complete.blocks.len(), 6);
        let interrupted_tail = liucast_mkv::parse_mkv(&bytes[..bytes.len() - 2]).unwrap();
        assert_eq!(interrupted_tail.tracks, complete.tracks);
        assert_eq!(interrupted_tail.blocks, complete.blocks[..5]);
    }

    #[test]
    fn stream_config_redacts_key() {
        let config = StreamConfig::new("rtmp://localhost/live", "secret").unwrap();
        assert!(!format!("{config:?}").contains("secret"));
    }
}
