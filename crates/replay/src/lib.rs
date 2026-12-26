use std::collections::VecDeque;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use liucast_codec::EncodedPacket;
use liucast_container::TrackSpec;
use liucast_media::{EncodedRecordingConfig, PacketRecorder, RecordingContainer, RecordingSummary};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplayConfig {
    pub max_duration: Duration,
    pub max_bytes: usize,
    pub start_on_keyframe: bool,
}

impl Default for ReplayConfig {
    fn default() -> Self {
        Self {
            max_duration: Duration::from_secs(30),
            max_bytes: 64 * 1024 * 1024,
            start_on_keyframe: true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplaySummary {
    pub recording: RecordingSummary,
    pub packets: usize,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug)]
pub enum ReplayError {
    InvalidConfig(String),
    Empty,
    NoKeyframe,
    Media(String),
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(f, "invalid replay configuration: {message}"),
            Self::Empty => write!(f, "replay buffer is empty"),
            Self::NoKeyframe => write!(f, "replay buffer has no video keyframe"),
            Self::Media(message) => write!(f, "replay export error: {message}"),
        }
    }
}

impl std::error::Error for ReplayError {}

pub struct PacketRingBuffer {
    config: ReplayConfig,
    tracks: Vec<TrackSpec>,
    packets: VecDeque<EncodedPacket>,
    bytes: usize,
}

impl PacketRingBuffer {
    pub fn new(config: ReplayConfig, tracks: Vec<TrackSpec>) -> Result<Self, ReplayError> {
        if tracks.is_empty() {
            return Err(ReplayError::InvalidConfig(
                "at least one track is required".into(),
            ));
        }
        if config.max_bytes == 0 {
            return Err(ReplayError::InvalidConfig(
                "max_bytes must be non-zero".into(),
            ));
        }
        if config.max_duration.is_zero() {
            return Err(ReplayError::InvalidConfig(
                "max_duration must be non-zero".into(),
            ));
        }
        Ok(Self {
            config,
            tracks,
            packets: VecDeque::new(),
            bytes: 0,
        })
    }

    pub fn config(&self) -> &ReplayConfig {
        &self.config
    }

    pub fn tracks(&self) -> &[TrackSpec] {
        &self.tracks
    }

    pub fn len(&self) -> usize {
        self.packets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.packets.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn packets(&self) -> &VecDeque<EncodedPacket> {
        &self.packets
    }

    pub fn clear(&mut self) {
        self.packets.clear();
        self.bytes = 0;
    }

    // TODO(opt-hw): this VecDeque copies packet payloads on eviction/export.
    // Evaluate a preallocated SPSC ring of Arc<[u8]> or memory-mapped segments.
    pub fn push(&mut self, packet: EncodedPacket) -> Result<(), ReplayError> {
        packet
            .validate()
            .map_err(|error| ReplayError::InvalidConfig(error.to_string()))?;
        self.bytes = self.bytes.saturating_add(packet.data.len());
        self.packets.push_back(packet);
        self.evict();
        Ok(())
    }

    pub fn clip_packets(
        &self,
        duration: Option<Duration>,
    ) -> Result<Vec<EncodedPacket>, ReplayError> {
        if self.packets.is_empty() {
            return Err(ReplayError::Empty);
        }
        let end_ms = self
            .packets
            .iter()
            .map(|packet| packet.pts_ms())
            .max()
            .unwrap_or(0);
        let start_ms = duration
            .map(|duration| end_ms.saturating_sub(duration.as_millis() as u64))
            .unwrap_or(0);
        let mut start_index = self
            .packets
            .iter()
            .position(|packet| packet.pts_ms() >= start_ms)
            .unwrap_or(0);
        let has_video = self.packets.iter().any(|packet| packet.codec.is_video());
        if self.config.start_on_keyframe && has_video {
            let keyframe = self
                .packets
                .iter()
                .enumerate()
                .take(start_index + 1)
                .filter(|(_, packet)| packet.codec.is_video() && packet.keyframe)
                .map(|(index, _)| index)
                .next_back()
                .or_else(|| {
                    self.packets
                        .iter()
                        .enumerate()
                        .skip(start_index)
                        .find(|(_, packet)| packet.codec.is_video() && packet.keyframe)
                        .map(|(index, _)| index)
                })
                .ok_or(ReplayError::NoKeyframe)?;
            start_index = keyframe;
        }
        Ok(self.packets.iter().skip(start_index).cloned().collect())
    }

    pub fn export_clip(
        &self,
        output_path: impl Into<PathBuf>,
        container: RecordingContainer,
        duration: Option<Duration>,
    ) -> Result<ReplaySummary, ReplayError> {
        let packets = self.clip_packets(duration)?;
        let start_ms = packets.first().map(|packet| packet.pts_ms()).unwrap_or(0);
        let end_ms = packets.last().map(|packet| packet.pts_ms()).unwrap_or(0);
        let mut recorder = PacketRecorder::new(EncodedRecordingConfig {
            output_path: output_path.into(),
            container,
            tracks: self.tracks.clone(),
        });
        recorder
            .start()
            .map_err(|error| ReplayError::Media(error.to_string()))?;
        for packet in &packets {
            recorder
                .write_packet(packet)
                .map_err(|error| ReplayError::Media(error.to_string()))?;
        }
        let recording = recorder
            .finish()
            .map_err(|error| ReplayError::Media(error.to_string()))?;
        Ok(ReplaySummary {
            recording,
            packets: packets.len(),
            start_ms,
            end_ms,
        })
    }

    fn evict(&mut self) {
        while !self.packets.is_empty()
            && (self.bytes > self.config.max_bytes || self.duration() > self.config.max_duration)
        {
            if let Some(packet) = self.packets.pop_front() {
                self.bytes = self.bytes.saturating_sub(packet.data.len());
            }
        }
        if self.config.start_on_keyframe {
            let has_video = self.packets.iter().any(|packet| packet.codec.is_video());
            if has_video {
                if let Some(index) = self
                    .packets
                    .iter()
                    .position(|packet| packet.codec.is_video() && packet.keyframe)
                {
                    if index > 0 {
                        for packet in self.packets.drain(..index) {
                            self.bytes = self.bytes.saturating_sub(packet.data.len());
                        }
                    }
                }
            }
        }
    }

    fn duration(&self) -> Duration {
        let Some(first) = self.packets.front() else {
            return Duration::ZERO;
        };
        let Some(last) = self.packets.back() else {
            return Duration::ZERO;
        };
        Duration::from_millis(last.pts_ms().saturating_sub(first.pts_ms()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_codec::{
        AudioCodec, AudioParameters, BitstreamFormat, Codec, CodecConfig, FrameRate, VideoCodec,
        VideoParameters,
    };

    fn tracks() -> Vec<TrackSpec> {
        let video = CodecConfig::video(VideoParameters::new(
            VideoCodec::H264,
            16,
            16,
            FrameRate::fps(30),
        ))
        .unwrap();
        let audio = CodecConfig::audio(AudioParameters::new(AudioCodec::AacLc, 48_000, 2)).unwrap();
        vec![TrackSpec::new(1, video), TrackSpec::new(2, audio)]
    }

    fn video_packet(pts: i64, keyframe: bool) -> EncodedPacket {
        EncodedPacket::new(Codec::Video(VideoCodec::H264), pts, vec![0x55; 256])
            .with_track(1)
            .with_timebase(1, 90_000)
            .with_keyframe(keyframe)
            .with_format(BitstreamFormat::Avcc)
    }

    fn audio_packet(pts: i64) -> EncodedPacket {
        EncodedPacket::new(Codec::Audio(AudioCodec::AacLc), pts, vec![0x22; 128])
            .with_track(2)
            .with_timebase(1, 48_000)
            .with_format(BitstreamFormat::AacRaw)
            .with_keyframe(true)
    }

    #[test]
    fn ring_buffer_evicts_old_packets_and_keeps_keyframe_aligned_clips() {
        let mut replay = PacketRingBuffer::new(
            ReplayConfig {
                max_duration: Duration::from_millis(2_000),
                max_bytes: 1_000_000,
                start_on_keyframe: true,
            },
            tracks(),
        )
        .unwrap();
        for index in 0..30_i64 {
            replay
                .push(video_packet(index * 9_000, index % 10 == 0))
                .unwrap();
            replay.push(audio_packet(index * 4_800)).unwrap();
        }
        assert!(replay.len() < 60);
        assert!(
            replay
                .packets()
                .iter()
                .find(|packet| packet.codec.is_video())
                .unwrap()
                .keyframe
        );
        let clip = replay
            .clip_packets(Some(Duration::from_millis(1_500)))
            .unwrap();
        assert!(
            clip.iter()
                .find(|packet| packet.codec.is_video())
                .unwrap()
                .keyframe
        );
    }

    #[test]
    fn export_writes_a_parseable_mkv_clip() {
        let path = std::env::temp_dir().join(format!(
            "liucast-replay-{}-{}.mkv",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut replay = PacketRingBuffer::new(ReplayConfig::default(), tracks()).unwrap();
        replay.push(video_packet(0, true)).unwrap();
        replay.push(audio_packet(0)).unwrap();
        replay.push(video_packet(3_000, false)).unwrap();
        let summary = replay
            .export_clip(&path, RecordingContainer::Mkv, None)
            .unwrap();
        assert!(summary.recording.bytes_written > 0);
        assert_eq!(summary.packets, 3);
        let bytes = std::fs::read(&path).unwrap();
        let parsed = liucast_mkv::parse_mkv(&bytes).unwrap();
        assert_eq!(parsed.tracks.len(), 2);
        assert_eq!(parsed.blocks.len(), 3);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn empty_or_keyframe_less_buffers_are_rejected_for_clips() {
        let mut replay = PacketRingBuffer::new(ReplayConfig::default(), tracks()).unwrap();
        assert!(matches!(replay.clip_packets(None), Err(ReplayError::Empty)));
        replay.push(video_packet(0, false)).unwrap();
        assert!(matches!(
            replay.clip_packets(None),
            Err(ReplayError::NoKeyframe)
        ));
    }
}
