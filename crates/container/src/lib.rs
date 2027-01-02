pub mod flv;
pub mod fmp4;

use std::io;

use liucast_codec::{Codec, CodecConfig, EncodedPacket};
use liucast_mkv::{MkvMuxer, Track, TrackCodec, TrackKind};

#[derive(Debug)]
pub enum ContainerError {
    Io(String),
    Invalid(&'static str),
    Codec(liucast_codec::CodecError),
    Mkv(String),
    Blood(liucast_blood::BloodError),
    Unsupported(&'static str),
}

impl std::fmt::Display for ContainerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) => write!(f, "container I/O error: {message}"),
            Self::Invalid(message) => write!(f, "invalid container input: {message}"),
            Self::Codec(error) => write!(f, "codec error: {error}"),
            Self::Mkv(message) => write!(f, "MKV error: {message}"),
            Self::Blood(error) => write!(f, "container Blood error: {error}"),
            Self::Unsupported(feature) => write!(f, "unsupported container feature: {feature}"),
        }
    }
}

impl std::error::Error for ContainerError {}

impl From<io::Error> for ContainerError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

impl From<liucast_codec::CodecError> for ContainerError {
    fn from(error: liucast_codec::CodecError) -> Self {
        Self::Codec(error)
    }
}

impl From<liucast_mkv::MkvError> for ContainerError {
    fn from(error: liucast_mkv::MkvError) -> Self {
        Self::Mkv(error.to_string())
    }
}

#[derive(Clone, Debug)]
pub struct TrackSpec {
    pub id: u64,
    pub config: CodecConfig,
    pub name: String,
    pub timescale: u32,
    pub sample_duration: u32,
}

impl TrackSpec {
    pub fn new(id: u64, config: CodecConfig) -> Self {
        let (timescale, sample_duration) = match (&config.video, &config.audio) {
            (Some(video), _) => (
                90_000,
                if video.frame_rate.numerator == 0 {
                    0
                } else {
                    90_000 * video.frame_rate.denominator / video.frame_rate.numerator.max(1)
                },
            ),
            (_, Some(audio)) => (audio.sample_rate.max(1), 1_024),
            _ => (1_000, 0),
        };
        Self {
            id,
            config,
            name: String::new(),
            timescale,
            sample_duration,
        }
    }

    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }
}

pub trait Muxer {
    type Output;

    fn write_packet(&mut self, packet: &EncodedPacket) -> Result<(), ContainerError>;
    fn finish(self) -> Result<Self::Output, ContainerError>;
    fn bytes_written(&self) -> u64;
}

pub fn mkv_tracks(specs: &[TrackSpec]) -> Result<Vec<Track>, ContainerError> {
    specs
        .iter()
        .map(|spec| {
            let codec = TrackCodec::from_config(&spec.config).ok_or(ContainerError::Invalid(
                "track codec parameters are incomplete",
            ))?;
            let kind = if spec.config.codec.is_video() {
                TrackKind::Video
            } else {
                TrackKind::Audio
            };
            Ok(Track {
                id: spec.id,
                kind,
                codec,
                name: spec.name.clone(),
            })
        })
        .collect()
}

impl<W: io::Write> Muxer for MkvMuxer<W> {
    type Output = W;

    fn write_packet(&mut self, packet: &EncodedPacket) -> Result<(), ContainerError> {
        MkvMuxer::write_packet(self, packet).map_err(ContainerError::from)
    }

    fn finish(self) -> Result<Self::Output, ContainerError> {
        MkvMuxer::finish(self).map_err(ContainerError::from)
    }

    fn bytes_written(&self) -> u64 {
        MkvMuxer::bytes_written(self)
    }
}

// TODO(opt-hw): Annex-B/ADTS conversion copies whole frames. Add reusable
// length-prefix buffers and SIMD start-code/ADTS scanning for large frames.
pub fn packetize_for_container(
    packet: &EncodedPacket,
    target: Codec,
) -> Result<Vec<u8>, ContainerError> {
    if packet.codec != target {
        return Err(ContainerError::Invalid("packet codec does not match track"));
    }
    match (packet.codec, packet.format) {
        (Codec::Video(liucast_codec::VideoCodec::H264), liucast_codec::BitstreamFormat::AnnexB) => {
            Ok(liucast_codec::bitstream::annexb_to_length_prefixed(
                &packet.data,
                4,
            )?)
        }
        (Codec::Video(liucast_codec::VideoCodec::H265), liucast_codec::BitstreamFormat::AnnexB) => {
            Ok(liucast_codec::bitstream::annexb_to_length_prefixed(
                &packet.data,
                4,
            )?)
        }
        (
            Codec::Audio(liucast_codec::AudioCodec::AacLc),
            liucast_codec::BitstreamFormat::AacAdts,
        ) => Ok(liucast_codec::audio::adts_payload(&packet.data)?),
        _ => Ok(packet.data.clone()),
    }
}

pub fn top_level_boxes(data: &[u8]) -> Vec<([u8; 4], usize)> {
    let mut boxes = Vec::new();
    let mut offset = 0;
    while offset + 8 <= data.len() {
        // Historical scanner: size 0 and size < 8 stop the walk. Keep that
        // contract even though `mp4_box` treats outer size 0 as "to EOF".
        let size32 = u32::from_be_bytes([
            data[offset],
            data[offset + 1],
            data[offset + 2],
            data[offset + 3],
        ]);
        if size32 < 8 {
            break;
        }
        match liucast_blood::mp4_box(&data[offset..], false) {
            Ok(liucast_blood::Mp4Box::Complete { kind, header, size })
                if header == 8 && size >= 8 && offset + size <= data.len() =>
            {
                boxes.push((kind, size));
                offset += size;
            }
            _ => break,
        }
    }
    boxes
}

pub fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len().max(1))
        .any(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_codec::{Codec, FrameRate, VideoCodec, VideoParameters};

    #[test]
    fn mkv_multiplexes_all_supported_codec_families() {
        use liucast_codec::{AudioCodec, AudioParameters, FrameRate, VideoCodec, VideoParameters};

        let configs = [
            CodecConfig::video(VideoParameters::new(
                VideoCodec::H264,
                64,
                36,
                FrameRate::fps(30),
            ))
            .unwrap(),
            CodecConfig::video(VideoParameters::new(
                VideoCodec::H265,
                64,
                36,
                FrameRate::fps(30),
            ))
            .unwrap(),
            CodecConfig::video(VideoParameters::new(
                VideoCodec::Av1,
                64,
                36,
                FrameRate::fps(30),
            ))
            .unwrap(),
            CodecConfig::video(VideoParameters::new(
                VideoCodec::Vp9,
                64,
                36,
                FrameRate::fps(30),
            ))
            .unwrap(),
            CodecConfig::audio(AudioParameters::new(AudioCodec::AacLc, 48_000, 2)).unwrap(),
            CodecConfig::audio(AudioParameters::new(AudioCodec::Opus, 48_000, 2)).unwrap(),
            CodecConfig::audio(AudioParameters::new(AudioCodec::Flac, 48_000, 2)).unwrap(),
        ];
        let specs: Vec<TrackSpec> = configs
            .iter()
            .cloned()
            .enumerate()
            .map(|(index, config)| TrackSpec::new(index as u64 + 1, config))
            .collect();
        let tracks = mkv_tracks(&specs).unwrap();
        let mut muxer = MkvMuxer::new(Vec::new(), tracks).unwrap();
        for (index, config) in configs.iter().enumerate() {
            let packet = EncodedPacket::new(config.codec, 0, vec![index as u8 + 1])
                .with_track(index as u64 + 1)
                .with_keyframe(true);
            Muxer::write_packet(&mut muxer, &packet).unwrap();
        }
        let bytes = Muxer::finish(muxer).unwrap();
        let parsed = liucast_mkv::parse_mkv(&bytes).unwrap();
        let codec_ids: Vec<&str> = parsed
            .tracks
            .iter()
            .map(|track| track.codec_id.as_str())
            .collect();
        assert_eq!(
            codec_ids,
            [
                "V_MPEG4/ISO/AVC",
                "V_MPEGH/ISO/HEVC",
                "V_AV1",
                "V_VP9",
                "A_AAC",
                "A_OPUS",
                "A_FLAC"
            ]
        );
        assert!(parsed
            .tracks
            .iter()
            .all(|track| !track.codec_private.is_empty()));
        assert_eq!(parsed.blocks.len(), 7);
    }

    #[test]
    fn top_level_boxes_stops_on_truncated_or_undersized_headers() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&16_u32.to_be_bytes());
        bytes.extend_from_slice(b"ftyp");
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend_from_slice(&12_u32.to_be_bytes());
        bytes.extend_from_slice(b"mdat");
        bytes.extend_from_slice(&[1, 2, 3, 4]);
        assert_eq!(
            top_level_boxes(&bytes),
            vec![(*b"ftyp", 16), (*b"mdat", 12)]
        );

        let mut truncated = bytes.clone();
        truncated.extend_from_slice(&[0, 0, 0, 20]);
        truncated.extend_from_slice(b"moof");
        truncated.extend_from_slice(&[0; 4]);
        assert_eq!(
            top_level_boxes(&truncated),
            vec![(*b"ftyp", 16), (*b"mdat", 12)]
        );

        let mut undersize = bytes.clone();
        undersize.extend_from_slice(&4_u32.to_be_bytes());
        undersize.extend_from_slice(b"free");
        assert_eq!(
            top_level_boxes(&undersize),
            vec![(*b"ftyp", 16), (*b"mdat", 12)]
        );

        let mut open_ended = bytes.clone();
        open_ended.extend_from_slice(&0_u32.to_be_bytes());
        open_ended.extend_from_slice(b"mdat");
        open_ended.extend_from_slice(&[9; 8]);
        assert_eq!(
            top_level_boxes(&open_ended),
            vec![(*b"ftyp", 16), (*b"mdat", 12)]
        );
        assert!(top_level_boxes(&[0, 0, 0, 8, b'f', b'r']).is_empty());
    }

    #[test]
    fn track_spec_derives_media_timescales() {
        let video = CodecConfig::video(VideoParameters::new(
            VideoCodec::H264,
            1920,
            1080,
            FrameRate::fps(60),
        ))
        .unwrap();
        let track = TrackSpec::new(1, video);
        assert_eq!(track.timescale, 90_000);
        assert_eq!(track.sample_duration, 1_500);
        assert_eq!(track.config.codec, Codec::Video(VideoCodec::H264));
    }
}
