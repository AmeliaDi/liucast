use std::io::{self, Write};

use liucast_codec::{Codec, CodecConfig};
use liucast_encoding::{ByteReader, EncodingError};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MkvError {
    Io(String),
    Invalid(&'static str),
    Encoding(EncodingError),
}

impl std::fmt::Display for MkvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) => write!(f, "MKV I/O error: {message}"),
            Self::Invalid(message) => write!(f, "invalid MKV: {message}"),
            Self::Encoding(error) => write!(f, "MKV encoding error: {error:?}"),
        }
    }
}

impl std::error::Error for MkvError {}

impl From<io::Error> for MkvError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

impl From<EncodingError> for MkvError {
    fn from(error: EncodingError) -> Self {
        Self::Encoding(error)
    }
}

impl From<liucast_codec::CodecError> for MkvError {
    fn from(error: liucast_codec::CodecError) -> Self {
        Self::Invalid(match error {
            liucast_codec::CodecError::Invalid(message)
            | liucast_codec::CodecError::Unsupported(message)
            | liucast_codec::CodecError::InvalidBitstream(message) => message,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrackKind {
    Video,
    Audio,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TrackCodec {
    UncompressedVideo {
        width: u32,
        height: u32,
    },
    PcmS16Le {
        sample_rate: u32,
        channels: u16,
    },
    H264 {
        width: u32,
        height: u32,
        codec_private: Vec<u8>,
    },
    H265 {
        width: u32,
        height: u32,
        codec_private: Vec<u8>,
    },
    Av1 {
        width: u32,
        height: u32,
        codec_private: Vec<u8>,
    },
    Vp9 {
        width: u32,
        height: u32,
        codec_private: Vec<u8>,
    },
    Aac {
        sample_rate: u32,
        channels: u16,
        codec_private: Vec<u8>,
    },
    Opus {
        sample_rate: u32,
        channels: u16,
        codec_private: Vec<u8>,
    },
    Flac {
        sample_rate: u32,
        channels: u16,
        codec_private: Vec<u8>,
    },
}

impl TrackCodec {
    pub fn from_config(config: &CodecConfig) -> Option<Self> {
        let private = config.codec_private.clone();
        Some(match config.codec {
            Codec::Video(_) => {
                let video = config.video.as_ref()?;
                match video.codec {
                    liucast_codec::VideoCodec::H264 => Self::H264 {
                        width: video.width,
                        height: video.height,
                        codec_private: private,
                    },
                    liucast_codec::VideoCodec::H265 => Self::H265 {
                        width: video.width,
                        height: video.height,
                        codec_private: private,
                    },
                    liucast_codec::VideoCodec::Av1 => Self::Av1 {
                        width: video.width,
                        height: video.height,
                        codec_private: private,
                    },
                    liucast_codec::VideoCodec::Vp9 => Self::Vp9 {
                        width: video.width,
                        height: video.height,
                        codec_private: private,
                    },
                    liucast_codec::VideoCodec::RawRgba => Self::UncompressedVideo {
                        width: video.width,
                        height: video.height,
                    },
                }
            }
            Codec::Audio(_) => {
                let audio = config.audio.as_ref()?;
                match audio.codec {
                    liucast_codec::AudioCodec::AacLc => Self::Aac {
                        sample_rate: audio.sample_rate,
                        channels: audio.channels,
                        codec_private: private,
                    },
                    liucast_codec::AudioCodec::Opus => Self::Opus {
                        sample_rate: audio.sample_rate,
                        channels: audio.channels,
                        codec_private: private,
                    },
                    liucast_codec::AudioCodec::Flac => Self::Flac {
                        sample_rate: audio.sample_rate,
                        channels: audio.channels,
                        codec_private: private,
                    },
                    liucast_codec::AudioCodec::PcmS16Le => Self::PcmS16Le {
                        sample_rate: audio.sample_rate,
                        channels: audio.channels,
                    },
                }
            }
        })
    }

    fn codec(&self) -> Codec {
        match self {
            Self::UncompressedVideo { .. } => Codec::Video(liucast_codec::VideoCodec::RawRgba),
            Self::PcmS16Le { .. } => Codec::Audio(liucast_codec::AudioCodec::PcmS16Le),
            Self::H264 { .. } => Codec::Video(liucast_codec::VideoCodec::H264),
            Self::H265 { .. } => Codec::Video(liucast_codec::VideoCodec::H265),
            Self::Av1 { .. } => Codec::Video(liucast_codec::VideoCodec::Av1),
            Self::Vp9 { .. } => Codec::Video(liucast_codec::VideoCodec::Vp9),
            Self::Aac { .. } => Codec::Audio(liucast_codec::AudioCodec::AacLc),
            Self::Opus { .. } => Codec::Audio(liucast_codec::AudioCodec::Opus),
            Self::Flac { .. } => Codec::Audio(liucast_codec::AudioCodec::Flac),
        }
    }

    fn codec_id(&self) -> &'static str {
        match self {
            Self::UncompressedVideo { .. } => "V_UNCOMPRESSED",
            Self::PcmS16Le { .. } => "A_PCM/INT/LIT",
            Self::H264 { .. } => "V_MPEG4/ISO/AVC",
            Self::H265 { .. } => "V_MPEGH/ISO/HEVC",
            Self::Av1 { .. } => "V_AV1",
            Self::Vp9 { .. } => "V_VP9",
            Self::Aac { .. } => "A_AAC",
            Self::Opus { .. } => "A_OPUS",
            Self::Flac { .. } => "A_FLAC",
        }
    }

    fn codec_private(&self) -> Option<&[u8]> {
        match self {
            Self::H264 { codec_private, .. }
            | Self::H265 { codec_private, .. }
            | Self::Av1 { codec_private, .. }
            | Self::Vp9 { codec_private, .. }
            | Self::Aac { codec_private, .. }
            | Self::Opus { codec_private, .. }
            | Self::Flac { codec_private, .. } => Some(codec_private),
            Self::UncompressedVideo { .. } | Self::PcmS16Le { .. } => None,
        }
    }

    fn video_dimensions(&self) -> Option<(u32, u32)> {
        match self {
            Self::UncompressedVideo { width, height }
            | Self::H264 { width, height, .. }
            | Self::H265 { width, height, .. }
            | Self::Av1 { width, height, .. }
            | Self::Vp9 { width, height, .. } => Some((*width, *height)),
            _ => None,
        }
    }

    fn audio_parameters(&self) -> Option<(u32, u16)> {
        match self {
            Self::PcmS16Le {
                sample_rate,
                channels,
            }
            | Self::Aac {
                sample_rate,
                channels,
                ..
            }
            | Self::Opus {
                sample_rate,
                channels,
                ..
            }
            | Self::Flac {
                sample_rate,
                channels,
                ..
            } => Some((*sample_rate, *channels)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: u64,
    pub kind: TrackKind,
    pub codec: TrackCodec,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MkvBlock {
    pub track_id: u64,
    pub timestamp_ms: u64,
    pub keyframe: bool,
    pub data: Vec<u8>,
}

pub struct MkvMuxer<W: Write> {
    writer: W,
    tracks: Vec<Track>,
    duration_ms: u64,
    duration_offset: Option<usize>,
    segment_prefix: Vec<u8>,
    clusters: Vec<u8>,
    bytes_written: u64,
}

impl<W: Write> MkvMuxer<W> {
    pub fn new(writer: W, tracks: Vec<Track>) -> Result<Self, MkvError> {
        let mut muxer = Self {
            writer,
            tracks,
            duration_ms: 0,
            duration_offset: None,
            segment_prefix: Vec::new(),
            clusters: Vec::new(),
            bytes_written: 0,
        };
        muxer.write_header()?;
        Ok(muxer)
    }

    // TODO(opt-hw): one cluster per frame and full-segment buffering cause copies
    // and memory growth. Use sized/reused cluster buffers and streaming output
    // before considering SIMD EBML varint encoding.
    pub fn write_frame(
        &mut self,
        track_id: u64,
        timestamp_ms: u64,
        keyframe: bool,
        data: &[u8],
    ) -> Result<(), MkvError> {
        self.write_frame_with_duration(track_id, timestamp_ms, 0, keyframe, data)
    }

    /// Writes a block and extends the segment duration by the block duration.
    /// `duration_ms` is the presentation duration of the block in milliseconds.
    pub fn write_frame_with_duration(
        &mut self,
        track_id: u64,
        timestamp_ms: u64,
        duration_ms: u64,
        keyframe: bool,
        data: &[u8],
    ) -> Result<(), MkvError> {
        self.duration_ms = self
            .duration_ms
            .max(timestamp_ms.saturating_add(duration_ms));
        let mut block_payload = Vec::new();
        write_ebml_size_into(&mut block_payload, track_id)?;
        block_payload.extend_from_slice(&0_i16.to_be_bytes());
        block_payload.push(if keyframe { 0x80 } else { 0x00 });
        block_payload.extend_from_slice(data);

        let mut cluster = Vec::new();
        write_element_into(&mut cluster, 0xe7, &timestamp_ms.to_be_bytes())?;
        write_element_into(&mut cluster, 0xa3, &block_payload)?;
        write_element_into(&mut self.clusters, 0x1f43b675, &cluster)?;
        self.bytes_written += cluster.len() as u64;
        Ok(())
    }

    pub fn write_packet(&mut self, packet: &liucast_codec::EncodedPacket) -> Result<(), MkvError> {
        let track = self
            .tracks
            .iter()
            .find(|track| track.id == packet.track_id)
            .ok_or(MkvError::Invalid("packet references an unknown track"))?;
        if track.codec.codec() != packet.codec {
            return Err(MkvError::Invalid("packet codec does not match track codec"));
        }
        let data = match (packet.codec, packet.format) {
            (
                Codec::Video(liucast_codec::VideoCodec::H264),
                liucast_codec::BitstreamFormat::AnnexB,
            ) => liucast_codec::bitstream::annexb_to_length_prefixed(&packet.data, 4)?,
            (
                Codec::Video(liucast_codec::VideoCodec::H265),
                liucast_codec::BitstreamFormat::AnnexB,
            ) => liucast_codec::bitstream::annexb_to_length_prefixed(&packet.data, 4)?,
            (
                Codec::Audio(liucast_codec::AudioCodec::AacLc),
                liucast_codec::BitstreamFormat::AacAdts,
            ) => liucast_codec::audio::adts_payload(&packet.data)?,
            _ => packet.data.clone(),
        };
        let duration_ms = packet.timestamp_ms(packet.duration.min(i64::MAX as u64) as i64);
        self.write_frame_with_duration(
            packet.track_id,
            packet.pts_ms(),
            duration_ms,
            packet.keyframe,
            &data,
        )
    }

    pub fn finish(mut self) -> Result<W, MkvError> {
        let duration_offset = self.duration_offset;
        let mut segment = self.segment_prefix;
        if let Some(offset) = duration_offset {
            let slot = segment
                .get_mut(offset..offset + 8)
                .ok_or(MkvError::Invalid(
                    "duration placeholder offset out of range",
                ))?;
            slot.copy_from_slice(&(self.duration_ms as f64).to_be_bytes());
        }
        segment.extend_from_slice(&self.clusters);
        let mut segment_element = Vec::new();
        write_element_into(&mut segment_element, 0x18538067, &segment)?;
        self.writer.write_all(&segment_element)?;
        self.writer.flush()?;
        Ok(self.writer)
    }

    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    fn write_header(&mut self) -> Result<(), MkvError> {
        let mut ebml_payload = Vec::new();
        for payload in [
            make_element(0x4286, &1_u64.to_be_bytes())?,
            make_element(0x42f7, &1_u64.to_be_bytes())?,
            make_element(0x42f2, &4_u64.to_be_bytes())?,
            make_element(0x42f3, &8_u64.to_be_bytes())?,
            make_element(0x4282, b"matroska")?,
            make_element(0x4287, &4_u64.to_be_bytes())?,
            make_element(0x4285, &2_u64.to_be_bytes())?,
        ] {
            ebml_payload.extend_from_slice(&payload);
        }
        let ebml = make_element(0x1a45dfa3, &ebml_payload)?;
        self.writer.write_all(&ebml)?;

        let mut info_payload = Vec::new();
        write_element_into(&mut info_payload, 0x2ad7b1, &1_000_000_u64.to_be_bytes())?;
        write_element_into(&mut info_payload, 0x4d80, b"LiuCast")?;
        write_element_into(&mut info_payload, 0x5741, b"LiuCast")?;
        // Duration (0x4489) is patched in finish() once the segment end is known.
        // 0x4489 is a 2-byte ID and the 8-byte payload always uses a 1-byte size.
        let duration_payload_in_payload = info_payload.len() + 3;
        write_element_into(&mut info_payload, 0x4489, &0_f64.to_be_bytes())?;
        let mut info = Vec::new();
        write_id(&mut info, 0x1549a966)?;
        write_ebml_size_into(&mut info, info_payload.len() as u64)?;
        let duration_offset = info.len() + duration_payload_in_payload;
        info.extend_from_slice(&info_payload);

        let mut tracks_payload = Vec::new();
        for track in &self.tracks {
            let mut entry = Vec::new();
            write_element_into(&mut entry, 0xd7, &track.id.to_be_bytes())?;
            write_element_into(&mut entry, 0x73c5, &track.id.to_be_bytes())?;
            write_element_into(
                &mut entry,
                0x83,
                &[match track.kind {
                    TrackKind::Video => 1,
                    TrackKind::Audio => 2,
                }],
            )?;
            write_element_into(&mut entry, 0x9c, &[0])?;
            write_element_into(&mut entry, 0x536e, track.name.as_bytes())?;
            write_element_into(&mut entry, 0x86, track.codec.codec_id().as_bytes())?;
            if let Some(private) = track.codec.codec_private() {
                if !private.is_empty() {
                    write_element_into(&mut entry, 0x63a2, private)?;
                }
            }
            if let Some((width, height)) = track.codec.video_dimensions() {
                let mut video = Vec::new();
                write_element_into(&mut video, 0xb0, &u64::from(width).to_be_bytes())?;
                write_element_into(&mut video, 0xba, &u64::from(height).to_be_bytes())?;
                write_element_into(&mut video, 0x9a, &[0])?;
                if matches!(track.codec, TrackCodec::UncompressedVideo { .. }) {
                    // ffmpeg/Matroska identify raw RGBA through ColourSpace.
                    write_element_into(&mut video, 0x2eb524, b"RGBA")?;
                    let mut colour = Vec::new();
                    write_element_into(&mut colour, 0x55b1, &[0])?; // matrix: identity
                    write_element_into(&mut colour, 0x55b9, &[2])?; // range: full
                    write_element_into(&mut video, 0x55b0, &colour)?;
                }
                write_element_into(&mut entry, 0xe0, &video)?;
            } else if let Some((sample_rate, channels)) = track.codec.audio_parameters() {
                let mut audio = Vec::new();
                write_element_into(&mut audio, 0xb5, &(sample_rate as f64).to_be_bytes())?;
                write_element_into(&mut audio, 0x9f, &channels.to_be_bytes())?;
                if matches!(track.codec, TrackCodec::PcmS16Le { .. }) {
                    write_element_into(&mut audio, 0x6264, &16_u16.to_be_bytes())?;
                }
                write_element_into(&mut entry, 0xe1, &audio)?;
            }
            write_element_into(&mut tracks_payload, 0xae, &entry)?;
        }
        let tracks = make_element(0x1654ae6b, &tracks_payload)?;

        let mut segment = Vec::new();
        segment.extend_from_slice(&info);
        segment.extend_from_slice(&tracks);
        self.duration_offset = Some(duration_offset);
        self.segment_prefix = segment;
        self.bytes_written += (ebml.len() + self.segment_prefix.len()) as u64;
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MkvTrackInfo {
    pub id: u64,
    pub kind: TrackKind,
    pub codec_id: String,
    pub codec_private: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MkvSummary {
    pub tracks: Vec<MkvTrackInfo>,
    pub blocks: Vec<MkvBlock>,
    /// Segment Duration in milliseconds, or 0 when the file leaves it unset.
    pub duration_ms: u64,
}

pub fn parse_mkv(data: &[u8]) -> Result<MkvSummary, MkvError> {
    let mut reader = ByteReader::new(data);
    let mut tracks = Vec::new();
    let mut blocks = Vec::new();
    let mut duration_ms = 0_u64;

    while reader.remaining() > 0 {
        let (id, payload) = read_element(&mut reader)?;
        if id == 0x18538067 {
            parse_segment(payload, &mut tracks, &mut blocks, &mut duration_ms)?;
        }
    }

    Ok(MkvSummary {
        tracks,
        blocks,
        duration_ms,
    })
}

fn parse_segment(
    payload: &[u8],
    tracks: &mut Vec<MkvTrackInfo>,
    blocks: &mut Vec<MkvBlock>,
    duration_ms: &mut u64,
) -> Result<(), MkvError> {
    let mut reader = ByteReader::new(payload);
    while reader.remaining() > 0 {
        let (id, payload) = read_element(&mut reader)?;
        match id {
            0x1549a966 => parse_info(payload, duration_ms)?,
            0x1654ae6b => parse_tracks(payload, tracks)?,
            0x1f43b675 => parse_cluster(payload, blocks)?,
            _ => {}
        }
    }
    Ok(())
}

fn parse_info(payload: &[u8], duration_ms: &mut u64) -> Result<(), MkvError> {
    let mut reader = ByteReader::new(payload);
    let mut timecode_scale_ns = 1_000_000_u64;
    let mut duration_ticks = None;
    while reader.remaining() > 0 {
        let (id, value) = read_element(&mut reader)?;
        match id {
            0x2ad7b1 => timecode_scale_ns = read_uint(value)?,
            0x4489 => duration_ticks = read_float(value),
            _ => {}
        }
    }
    if let Some(ticks) = duration_ticks {
        let millis = ticks * timecode_scale_ns as f64 / 1_000_000.0;
        if millis.is_finite() && millis > 0.0 {
            *duration_ms = millis.round().min(u64::MAX as f64) as u64;
        }
    }
    Ok(())
}

fn read_float(value: &[u8]) -> Option<f64> {
    match value.len() {
        4 => Some(f64::from(f32::from_bits(u32::from_be_bytes([
            value[0], value[1], value[2], value[3],
        ])))),
        8 => Some(f64::from_bits(u64::from_be_bytes([
            value[0], value[1], value[2], value[3], value[4], value[5], value[6], value[7],
        ]))),
        _ => None,
    }
}

fn parse_tracks(payload: &[u8], tracks: &mut Vec<MkvTrackInfo>) -> Result<(), MkvError> {
    let mut reader = ByteReader::new(payload);
    while reader.remaining() > 0 {
        let (id, payload) = read_element(&mut reader)?;
        if id != 0xae {
            continue;
        }
        let mut entry = ByteReader::new(payload);
        let mut track_id = 0;
        let mut kind = TrackKind::Video;
        let mut codec_id = String::new();
        let mut codec_private = Vec::new();
        while entry.remaining() > 0 {
            let (field, value) = read_element(&mut entry)?;
            match field {
                0xd7 => track_id = read_uint(value)?,
                0x83 => {
                    kind = match read_uint(value)? {
                        1 => TrackKind::Video,
                        2 => TrackKind::Audio,
                        _ => return Err(MkvError::Invalid("unknown track type")),
                    }
                }
                0x86 => {
                    codec_id = String::from_utf8(value.to_vec())
                        .map_err(|_| MkvError::Invalid("codec id is not UTF-8"))?;
                }
                0x63a2 => codec_private = value.to_vec(),
                _ => {}
            }
        }
        tracks.push(MkvTrackInfo {
            id: track_id,
            kind,
            codec_id,
            codec_private,
        });
    }
    Ok(())
}

fn parse_cluster(payload: &[u8], blocks: &mut Vec<MkvBlock>) -> Result<(), MkvError> {
    let mut reader = ByteReader::new(payload);
    let mut cluster_timecode = 0_u64;
    while reader.remaining() > 0 {
        let (id, value) = read_element(&mut reader)?;
        match id {
            0xe7 => cluster_timecode = read_uint(value)?,
            0xa3 => {
                let mut block = ByteReader::new(value);
                let track_id = read_ebml_vint(&mut block)?;
                let relative = block.read_u16_be()? as i16;
                let flags = block.read_u8()?;
                let data = block.read_bytes(block.remaining())?.to_vec();
                let timestamp_ms = if relative < 0 {
                    cluster_timecode.saturating_sub(relative.unsigned_abs() as u64)
                } else {
                    cluster_timecode.saturating_add(relative as u64)
                };
                blocks.push(MkvBlock {
                    track_id,
                    timestamp_ms,
                    keyframe: flags & 0x80 != 0,
                    data,
                });
            }
            _ => {}
        }
    }
    Ok(())
}

// TODO(opt-hw): parser walks every EBML element byte-wise; add buffered
// element skipping and structural-byte scanning if profiling demands it.
fn read_element<'a>(reader: &mut ByteReader<'a>) -> Result<(u32, &'a [u8]), MkvError> {
    let id = read_ebml_id(reader)?;
    let size = read_ebml_size(reader)?;
    let payload = reader.read_bytes(size)?;
    Ok((id, payload))
}

fn read_ebml_id(reader: &mut ByteReader<'_>) -> Result<u32, MkvError> {
    let first = reader.read_u8()?;
    let length = if first & 0x80 != 0 {
        1
    } else if first & 0x40 != 0 {
        2
    } else if first & 0x20 != 0 {
        3
    } else if first & 0x10 != 0 {
        4
    } else {
        return Err(MkvError::Invalid("unsupported EBML id length"));
    };
    let mut id = u32::from(first);
    for _ in 1..length {
        id = (id << 8) | u32::from(reader.read_u8()?);
    }
    Ok(id)
}

fn read_ebml_size(reader: &mut ByteReader<'_>) -> Result<usize, MkvError> {
    let first = reader.read_u8()?;
    let (length, mask) = if first & 0x80 != 0 {
        (1, 0x7f)
    } else if first & 0x40 != 0 {
        (2, 0x3f)
    } else if first & 0x20 != 0 {
        (3, 0x1f)
    } else if first & 0x10 != 0 {
        (4, 0x0f)
    } else if first & 0x08 != 0 {
        (5, 0x07)
    } else if first & 0x04 != 0 {
        (6, 0x03)
    } else if first & 0x02 != 0 {
        (7, 0x01)
    } else if first & 0x01 != 0 {
        (8, 0x00)
    } else {
        return Err(MkvError::Invalid("invalid EBML size"));
    };
    let mut value = u64::from(first & mask);
    for _ in 1..length {
        value = (value << 8) | u64::from(reader.read_u8()?);
    }
    usize::try_from(value).map_err(|_| MkvError::Invalid("EBML element too large"))
}

fn read_ebml_vint(reader: &mut ByteReader<'_>) -> Result<u64, MkvError> {
    let first = reader.read_u8()?;
    let (length, mask) = if first & 0x80 != 0 {
        (1, 0x7f)
    } else if first & 0x40 != 0 {
        (2, 0x3f)
    } else if first & 0x20 != 0 {
        (3, 0x1f)
    } else if first & 0x10 != 0 {
        (4, 0x0f)
    } else if first & 0x08 != 0 {
        (5, 0x07)
    } else if first & 0x04 != 0 {
        (6, 0x03)
    } else if first & 0x02 != 0 {
        (7, 0x01)
    } else if first & 0x01 != 0 {
        (8, 0x00)
    } else {
        return Err(MkvError::Invalid("invalid EBML vint"));
    };
    let mut value = u64::from(first & mask);
    for _ in 1..length {
        value = (value << 8) | u64::from(reader.read_u8()?);
    }
    Ok(value)
}

fn read_uint(value: &[u8]) -> Result<u64, MkvError> {
    if value.len() > 8 {
        return Err(MkvError::Invalid("integer too large"));
    }
    let mut result = 0_u64;
    for byte in value {
        result = (result << 8) | u64::from(*byte);
    }
    Ok(result)
}

fn make_element(id: u32, payload: &[u8]) -> Result<Vec<u8>, MkvError> {
    let mut output = Vec::new();
    write_element_into(&mut output, id, payload)?;
    Ok(output)
}

fn write_element_into(output: &mut Vec<u8>, id: u32, payload: &[u8]) -> Result<(), MkvError> {
    write_id(output, id)?;
    write_ebml_size_into(output, payload.len() as u64)?;
    output.extend_from_slice(payload);
    Ok(())
}

fn write_id(output: &mut Vec<u8>, id: u32) -> Result<(), MkvError> {
    let bytes = id.to_be_bytes();
    let first = bytes
        .iter()
        .position(|byte| *byte != 0)
        .ok_or(MkvError::Invalid("zero EBML id"))?;
    output.extend_from_slice(&bytes[first..]);
    Ok(())
}

fn write_ebml_size_into(output: &mut Vec<u8>, size: u64) -> Result<(), MkvError> {
    for length in 1..=8 {
        let bits = 7 * length;
        if size < (1_u64 << bits) - 1 {
            let marker = 1_u64 << bits;
            let value = size | marker;
            let bytes = value.to_be_bytes();
            output.extend_from_slice(&bytes[8 - length..]);
            return Ok(());
        }
    }
    Err(MkvError::Invalid("EBML size too large"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_parses_video_and_audio_tracks() {
        let tracks = vec![
            Track {
                id: 1,
                kind: TrackKind::Video,
                codec: TrackCodec::UncompressedVideo {
                    width: 4,
                    height: 4,
                },
                name: "screen".into(),
            },
            Track {
                id: 2,
                kind: TrackKind::Audio,
                codec: TrackCodec::PcmS16Le {
                    sample_rate: 48_000,
                    channels: 2,
                },
                name: "audio".into(),
            },
        ];
        let mut muxer = MkvMuxer::new(Vec::new(), tracks).unwrap();
        muxer.write_frame(1, 0, true, &[0x55; 4 * 4 * 4]).unwrap();
        muxer.write_frame(2, 0, true, &[0x00; 1920]).unwrap();
        muxer.write_frame(1, 33, true, &[0x66; 4 * 4 * 4]).unwrap();
        let bytes = muxer.finish().unwrap();
        assert!(bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]));

        let summary = parse_mkv(&bytes).unwrap();
        assert_eq!(summary.tracks.len(), 2);
        assert_eq!(summary.tracks[0].codec_id, "V_UNCOMPRESSED");
        assert_eq!(summary.tracks[1].codec_id, "A_PCM/INT/LIT");
        assert_eq!(summary.blocks.len(), 3);
        assert_eq!(summary.blocks[0].track_id, 1);
        assert_eq!(summary.blocks[0].timestamp_ms, 0);
        assert_eq!(summary.blocks[2].timestamp_ms, 33);
        assert!(summary.blocks[0].keyframe);
        assert_eq!(summary.blocks[0].data.len(), 64);
        assert_eq!(summary.duration_ms, 33);
        // Raw RGBA tracks carry ColourSpace so demuxers pick a pixel format.
        assert!(bytes
            .windows(8)
            .any(|w| w == [0x2e, 0xb5, 0x24, 0x84, b'R', b'G', b'B', b'A']));
    }

    #[test]
    fn duration_tracks_block_durations_and_is_patched_at_finish() {
        let tracks = vec![Track {
            id: 1,
            kind: TrackKind::Video,
            codec: TrackCodec::UncompressedVideo {
                width: 2,
                height: 2,
            },
            name: "video".into(),
        }];
        let mut muxer = MkvMuxer::new(Vec::new(), tracks).unwrap();
        muxer
            .write_frame_with_duration(1, 0, 40, true, &[0x11; 16])
            .unwrap();
        muxer
            .write_frame_with_duration(1, 40, 40, false, &[0x22; 16])
            .unwrap();
        let bytes = muxer.finish().unwrap();
        let summary = parse_mkv(&bytes).unwrap();
        assert_eq!(summary.duration_ms, 80);
        // The header placeholder must not survive as a zeroed Duration.
        let info = bytes
            .windows(2)
            .position(|w| w == [0x44, 0x89])
            .expect("Duration element present");
        let payload = &bytes[info + 3..info + 11];
        assert_eq!(
            f64::from_bits(u64::from_be_bytes(payload.try_into().unwrap())),
            80.0
        );
    }

    #[test]
    fn compressed_tracks_write_codec_private_and_packets() {
        use liucast_codec::bitstream::annexb_nal;
        use liucast_codec::{
            AudioCodec, AudioParameters, Codec, EncodedPacket, FrameRate, VideoCodec,
            VideoParameters,
        };

        let video = CodecConfig::video(VideoParameters::new(
            VideoCodec::H264,
            16,
            16,
            FrameRate::fps(30),
        ))
        .unwrap();
        let audio = CodecConfig::audio(AudioParameters::new(AudioCodec::AacLc, 48_000, 2)).unwrap();
        let tracks = vec![
            Track {
                id: 1,
                kind: TrackKind::Video,
                codec: TrackCodec::from_config(&video).unwrap(),
                name: "video".into(),
            },
            Track {
                id: 2,
                kind: TrackKind::Audio,
                codec: TrackCodec::from_config(&audio).unwrap(),
                name: "audio".into(),
            },
        ];
        let mut muxer = MkvMuxer::new(Vec::new(), tracks).unwrap();
        let mut packet = EncodedPacket::new(
            Codec::Video(VideoCodec::H264),
            0,
            annexb_nal(&[0x65], &[0x88, 0x84]),
        )
        .with_track(1)
        .with_format(liucast_codec::BitstreamFormat::AnnexB)
        .with_keyframe(true)
        .with_duration(33);
        packet.timebase_num = 1;
        packet.timebase_den = 1_000;
        muxer.write_packet(&packet).unwrap();
        let mut audio_packet =
            EncodedPacket::new(Codec::Audio(AudioCodec::AacLc), 20, vec![0x11, 0x22])
                .with_track(2)
                .with_format(liucast_codec::BitstreamFormat::AacRaw)
                .with_duration(20);
        audio_packet.timebase_num = 1;
        audio_packet.timebase_den = 1_000;
        muxer.write_packet(&audio_packet).unwrap();
        let bytes = muxer.finish().unwrap();
        let summary = parse_mkv(&bytes).unwrap();
        assert_eq!(summary.tracks[0].codec_id, "V_MPEG4/ISO/AVC");
        assert_eq!(summary.tracks[0].codec_private, video.codec_private);
        assert_eq!(summary.tracks[1].codec_id, "A_AAC");
        assert_eq!(summary.blocks[0].data[0..4], [0, 0, 0, 3]);
        assert_eq!(summary.duration_ms, 40);
    }

    #[test]
    fn ebml_size_round_trip_boundaries() {
        for size in [0_u64, 1, 126, 127, 128, 16_382, 16_383, 2_097_150] {
            let mut encoded = Vec::new();
            write_ebml_size_into(&mut encoded, size).unwrap();
            let mut reader = ByteReader::new(&encoded);
            assert_eq!(read_ebml_size(&mut reader).unwrap() as u64, size);
        }
    }
}
