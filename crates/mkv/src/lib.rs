use std::io::{self, Write};

use liucast_blood::EbmlTrackMedia;
use liucast_codec::{Codec, CodecConfig};
use liucast_encoding::{ByteReader, EncodingError};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MkvError {
    Io(String),
    Invalid(&'static str),
    Encoding(EncodingError),
    Blood(liucast_blood::BloodError),
}

impl std::fmt::Display for MkvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) => write!(f, "MKV I/O error: {message}"),
            Self::Invalid(message) => write!(f, "invalid MKV: {message}"),
            Self::Encoding(error) => write!(f, "MKV encoding error: {error:?}"),
            Self::Blood(error) => write!(f, "MKV EBML decoder: {error}"),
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
    bytes_written: u64,
}

impl<W: Write> MkvMuxer<W> {
    pub fn new(writer: W, tracks: Vec<Track>) -> Result<Self, MkvError> {
        let mut muxer = Self {
            writer,
            tracks,
            duration_ms: 0,
            bytes_written: 0,
        };
        muxer.write_header()?;
        Ok(muxer)
    }

    pub fn write_frame(
        &mut self,
        track_id: u64,
        timestamp_ms: u64,
        keyframe: bool,
        data: &[u8],
    ) -> Result<(), MkvError> {
        self.write_frame_with_duration(track_id, timestamp_ms, 0, keyframe, data)
    }

    /// Writes one block as its own cluster immediately, so an interrupted
    /// recording keeps every block already written in a parseable prefix.
    /// `duration_ms` only feeds [`MkvMuxer::duration_ms`]; the Matroska
    /// `Duration` header is omitted because streaming output cannot be
    /// patched at [`MkvMuxer::finish`].
    pub fn write_frame_with_duration(
        &mut self,
        track_id: u64,
        timestamp_ms: u64,
        duration_ms: u64,
        keyframe: bool,
        data: &[u8],
    ) -> Result<(), MkvError> {
        let mut prefix = [0; 42];
        let prefix_len = liucast_blood::ebml_cluster_prefix(
            data.len(),
            track_id,
            timestamp_ms,
            keyframe,
            &mut prefix,
        )
        .map_err(|error| match error {
            liucast_blood::BloodError::BloodStatus(16) => MkvError::Invalid("EBML size too large"),
            error => MkvError::Blood(error),
        })?;
        let mut cluster = Vec::with_capacity(prefix_len + data.len());
        cluster.extend_from_slice(&prefix[..prefix_len]);
        cluster.extend_from_slice(data);
        self.writer.write_all(&cluster)?;
        self.bytes_written += cluster.len() as u64;
        self.duration_ms = self
            .duration_ms
            .max(timestamp_ms.saturating_add(duration_ms));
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

    pub fn flush(&mut self) -> Result<(), MkvError> {
        self.writer.flush()?;
        Ok(())
    }

    /// Presentation duration tracked from block durations. The Matroska
    /// `Duration` element is not written because the segment is streamed with
    /// an unknown size and never seeking back to patch headers.
    pub fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    pub fn finish(mut self) -> Result<W, MkvError> {
        self.writer.flush()?;
        Ok(self.writer)
    }

    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    fn write_header(&mut self) -> Result<(), MkvError> {
        // Duration is optional and cannot be patched without seeking; readers
        // (ffprobe, parse_mkv) report it as unset.
        let header = liucast_blood::ebml_streaming_header().map_err(MkvError::Blood)?;

        let mut tracks_payload = Vec::new();
        for track in &self.tracks {
            let media = track
                .codec
                .video_dimensions()
                .map(|(width, height)| EbmlTrackMedia::Video {
                    width,
                    height,
                    rgba: matches!(track.codec, TrackCodec::UncompressedVideo { .. }),
                })
                .or_else(|| {
                    track
                        .codec
                        .audio_parameters()
                        .map(|(sample_rate, channels)| EbmlTrackMedia::Audio {
                            sample_rate,
                            channels,
                            pcm_s16le: matches!(track.codec, TrackCodec::PcmS16Le { .. }),
                        })
                });
            let mut bytes = [0; 46];
            let len = match media {
                Some(media) => {
                    liucast_blood::ebml_track_media(media, &mut bytes).map_err(MkvError::Blood)?
                }
                None => 0,
            };
            liucast_blood::ebml_append_track_entry(
                &mut tracks_payload,
                track.id,
                track.kind == TrackKind::Audio,
                &track.name,
                track.codec.codec_id(),
                track.codec.codec_private().unwrap_or_default(),
                &bytes[..len],
            )
            .map_err(map_element_error)?;
        }
        let tracks = make_element(0x1654ae6b, &tracks_payload)?;

        self.writer.write_all(&header)?;
        self.writer.write_all(&tracks)?;
        self.bytes_written += (header.len() + tracks.len()) as u64;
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

    // Top-level scan. A recording interrupted by a power loss can end in the
    // middle of any element; everything fully written before the cut is
    // returned instead of failing the whole file.
    while reader.remaining() > 0 {
        let Some((id, payload, complete)) = next_bounded_element(&mut reader)? else {
            break;
        };
        if id == 0x18538067 {
            parse_segment(payload, &mut tracks, &mut blocks, &mut duration_ms)?;
        }
        if !complete {
            break;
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
        let Some((id, payload, complete)) = next_bounded_element(&mut reader)? else {
            break;
        };
        match id {
            // A truncated cluster still yields the blocks fully written before
            // the cut; the incomplete tail block is skipped.
            0x1f43b675 => parse_cluster(payload, blocks)?,
            0x1549a966 if complete => parse_info(payload, duration_ms)?,
            0x1654ae6b if complete => parse_tracks(payload, tracks)?,
            _ => {}
        }
        if !complete {
            break;
        }
    }
    Ok(())
}

fn parse_info(payload: &[u8], duration_ms: &mut u64) -> Result<(), MkvError> {
    let mut reader = ByteReader::new(payload);
    let mut timecode_scale_ns = 1_000_000_u64;
    let mut duration_ticks = None;
    while reader.remaining() > 0 {
        let Some((id, value)) = next_element(&mut reader)? else {
            break;
        };
        match id {
            0x2ad7b1 => {
                if let Some(scale) = liucast_blood::ebml_uint(value).map_err(MkvError::Blood)? {
                    timecode_scale_ns = scale;
                }
            }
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
        let Some((id, payload)) = next_element(&mut reader)? else {
            break;
        };
        if id != 0xae {
            continue;
        }
        let mut entry = ByteReader::new(payload);
        let mut track_id = 0;
        let mut kind = TrackKind::Video;
        let mut codec_id = String::new();
        let mut codec_private = Vec::new();
        while entry.remaining() > 0 {
            let Some((field, value)) = next_element(&mut entry)? else {
                break;
            };
            match field {
                0xd7 => {
                    track_id = liucast_blood::ebml_uint(value)
                        .map_err(MkvError::Blood)?
                        .ok_or(MkvError::Invalid("integer too large"))?;
                }
                0x83 => {
                    kind = match liucast_blood::ebml_track_kind(value) {
                        Ok(liucast_blood::EbmlTrackKind::Video) => TrackKind::Video,
                        Ok(liucast_blood::EbmlTrackKind::Audio) => TrackKind::Audio,
                        Err(liucast_blood::BloodError::BloodStatus(26)) => {
                            return Err(MkvError::Invalid("integer too large"));
                        }
                        Err(liucast_blood::BloodError::BloodStatus(27)) => {
                            return Err(MkvError::Invalid("unknown track type"));
                        }
                        Err(error) => return Err(MkvError::Blood(error)),
                    };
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
        let Some((id, value)) = next_element(&mut reader)? else {
            break;
        };
        match id {
            0xe7 => {
                if let Some(timecode) = liucast_blood::ebml_uint(value).map_err(MkvError::Blood)? {
                    cluster_timecode = timecode;
                }
            }
            0xa3 => {
                let Some(block) =
                    liucast_blood::ebml_block(value, cluster_timecode).map_err(MkvError::Blood)?
                else {
                    continue;
                };
                blocks.push(MkvBlock {
                    track_id: block.track_id,
                    timestamp_ms: block.timestamp_ms,
                    keyframe: block.keyframe,
                    data: value[block.payload_offset..].to_vec(),
                });
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
struct EbmlSize {
    value: usize,
    unknown: bool,
}

#[cfg(test)]
fn next_header(reader: &mut ByteReader<'_>) -> Result<Option<(u32, EbmlSize)>, MkvError> {
    let Some((header, width)) =
        liucast_blood::ebml_header(reader.remaining_bytes()).map_err(MkvError::Blood)?
    else {
        return Ok(None);
    };
    reader.read_bytes(width)?;
    let value =
        usize::try_from(header.size).map_err(|_| MkvError::Invalid("EBML element too large"))?;
    Ok(Some((
        header.id,
        EbmlSize {
            value,
            unknown: header.unknown_size,
        },
    )))
}

fn next_element<'a>(reader: &mut ByteReader<'a>) -> Result<Option<(u32, &'a [u8])>, MkvError> {
    Ok(next_bounded_element(reader)?
        .and_then(|(id, payload, complete)| complete.then_some((id, payload))))
}

type BoundedElement<'a> = (u32, &'a [u8], bool);

fn next_bounded_element<'a>(
    reader: &mut ByteReader<'a>,
) -> Result<Option<BoundedElement<'a>>, MkvError> {
    let Some(element) =
        liucast_blood::ebml_read_element(reader.remaining_bytes()).map_err(MkvError::Blood)?
    else {
        return Ok(None);
    };
    reader.read_bytes(element.header_len)?;
    Ok(Some((
        element.id,
        reader.read_bytes(element.payload_len)?,
        element.complete,
    )))
}

fn make_element(id: u32, payload: &[u8]) -> Result<Vec<u8>, MkvError> {
    let mut output = Vec::new();
    write_element_into(&mut output, id, payload)?;
    Ok(output)
}

fn write_element_into(output: &mut Vec<u8>, id: u32, payload: &[u8]) -> Result<(), MkvError> {
    let mut prefix = [0; 12];
    let len = element_prefix(id, Some(payload.len() as u64), &mut prefix)?;
    output.extend_from_slice(&prefix[..len]);
    output.extend_from_slice(payload);
    Ok(())
}

fn element_prefix(id: u32, size: Option<u64>, prefix: &mut [u8; 12]) -> Result<usize, MkvError> {
    liucast_blood::ebml_element_prefix(id, size, prefix).map_err(map_element_error)
}

fn map_element_error(error: liucast_blood::BloodError) -> MkvError {
    match error {
        liucast_blood::BloodError::BloodStatus(16) => MkvError::Invalid("EBML size too large"),
        liucast_blood::BloodError::BloodStatus(17) => MkvError::Invalid("zero EBML id"),
        error => MkvError::Blood(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_scalars_preserve_wide_ids_and_reject_invalid_types() {
        let tracks = |field: u32, value: &[u8]| {
            let entry = make_element(field, value).unwrap();
            let mut tracks = Vec::new();
            parse_tracks(&make_element(0xae, &entry).unwrap(), &mut tracks)?;
            Ok::<_, MkvError>(tracks)
        };
        assert_eq!(tracks(0xd7, &[0xff; 8]).unwrap()[0].id, u64::MAX);
        assert_eq!(tracks(0xd7, &[]).unwrap()[0].id, 0);
        assert!(matches!(
            tracks(0x83, &[0, 2]).unwrap()[0].kind,
            TrackKind::Audio
        ));
        assert!(matches!(
            tracks(0x83, &[3]),
            Err(MkvError::Invalid("unknown track type"))
        ));
        for field in [0xd7, 0x83] {
            assert!(matches!(
                tracks(field, &[0; 9]),
                Err(MkvError::Invalid("integer too large"))
            ));
        }
    }

    #[test]
    fn bounded_elements_distinguish_exact_truncated_and_unknown_lengths() {
        for (bytes, payload, complete) in [
            (&[0xa3, 0x81, 0x42, 0xec, 0x80][..], &[0x42][..], true),
            (&[0xa3, 0x82, 0x42][..], &[0x42][..], false),
            (&[0xa3, 0xff, 0x42][..], &[0x42][..], false),
            (&[0xa3, 0x80][..], &[][..], true),
        ] {
            let mut reader = ByteReader::new(bytes);
            assert_eq!(
                next_bounded_element(&mut reader).unwrap(),
                Some((0xa3, payload, complete))
            );
            assert_eq!(reader.remaining(), bytes.len() - 2 - payload.len());
        }
        let mut incomplete_header = ByteReader::new(&[0xa3, 0x40]);
        assert!(next_bounded_element(&mut incomplete_header)
            .unwrap()
            .is_none());
        assert_eq!(incomplete_header.remaining(), 2);
    }

    #[test]
    fn track_entry_preserves_bytes_across_vint_widths() {
        let name = "á".repeat(64);
        let private = [0xa5; 127];
        let fixed = [
            0xd7, 0x88, 0, 0, 0, 0, 0, 0, 1, 2, 0x73, 0xc5, 0x88, 0, 0, 0, 0, 0, 0, 1, 2, 0x83,
            0x81, 1, 0x9c, 0x81, 0,
        ];
        for (bytes, prefix) in [
            (&[][..], [0xae, 0x40, 0xa4]),
            (&private[..], [0xae, 0x41, 0x27]),
        ] {
            let mut actual = Vec::new();
            liucast_blood::ebml_append_track_entry(
                &mut actual,
                258,
                false,
                &name,
                "AVC",
                bytes,
                &[],
            )
            .unwrap();
            let mut expected = prefix.to_vec();
            expected.extend(fixed);
            expected.extend([0x53, 0x6e, 0x40, 0x80]);
            expected.extend(name.as_bytes());
            expected.extend([0x86, 0x83, b'A', b'V', b'C']);
            if !bytes.is_empty() {
                expected.extend([0x63, 0xa2, 0x40, 0x7f]);
                expected.extend(bytes);
            }
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn media_children_match_original_matroska_bytes() {
        let cases = [
            (EbmlTrackMedia::Video { width: 1920, height: 1080, rgba: false }, "e097b0880000000000000780ba8800000000000004389a8100"),
            (EbmlTrackMedia::Video { width: 1920, height: 1080, rgba: true }, "e0aab0880000000000000780ba8800000000000004389a81002eb524845247424155b08855b1810055b98102"),
            (EbmlTrackMedia::Audio { sample_rate: 48000, channels: 2, pcm_s16le: false }, "e18eb58840e77000000000009f820002"),
            (EbmlTrackMedia::Audio { sample_rate: 48000, channels: 2, pcm_s16le: true }, "e193b58840e77000000000009f8200026264820010"),
        ];
        for (media, expected) in cases {
            let mut bytes = [0; 46];
            let len = liucast_blood::ebml_track_media(media, &mut bytes).unwrap();
            let actual: String = bytes[..len]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn muxer_starts_with_the_original_streaming_document_prefix() {
        let muxer = MkvMuxer::new(Vec::new(), Vec::new()).unwrap();
        let bytes = muxer.finish().unwrap();
        let expected = concat!(
            "1a45dfa3cd",
            "4286880000000000000001",
            "42f7880000000000000001",
            "42f2880000000000000004",
            "42f3880000000000000008",
            "4282886d6174726f736b61",
            "4287880000000000000004",
            "4285880000000000000002",
            "1853806701ffffffffffffff",
            "1549a966a0",
            "2ad7b18800000000000f4240",
            "4d80874c697543617374",
            "5741874c697543617374",
            "1654ae6b80",
        );
        let actual: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(actual, expected);
    }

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
        assert_eq!(summary.duration_ms, 0);
        // Raw RGBA tracks carry ColourSpace so demuxers pick a pixel format.
        assert!(bytes
            .windows(8)
            .any(|w| w == [0x2e, 0xb5, 0x24, 0x84, b'R', b'G', b'B', b'A']));
    }

    #[test]
    fn duration_tracks_block_durations_in_streaming_segment() {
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
        assert_eq!(muxer.duration_ms(), 80);
        let bytes = muxer.finish().unwrap();
        let summary = parse_mkv(&bytes).unwrap();
        // Streaming segments carry no Duration element; readers use block
        // timestamps instead of relying on a header that cannot be patched.
        assert_eq!(summary.duration_ms, 0);
        assert_eq!(summary.blocks.len(), 2);
        assert_eq!(summary.blocks[1].timestamp_ms, 40);
        // The Segment must use the unknown-size marker so clusters can follow
        // immediately and a truncated file stays parseable.
        let segment = bytes
            .windows(4)
            .position(|window| window == [0x18, 0x53, 0x80, 0x67])
            .expect("Segment element present");
        assert_eq!(
            &bytes[segment + 4..segment + 12],
            &[0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]
        );
        assert!(!bytes.windows(2).any(|window| window == [0x44, 0x89]));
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
        assert_eq!(summary.duration_ms, 0);
    }

    #[test]
    fn truncated_mkv_keeps_every_complete_block() {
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
        let payload = [0x42_u8; 32];
        for index in 0..8_u64 {
            muxer
                .write_frame(1, index * 33, index == 0, &payload)
                .unwrap();
        }
        let bytes = muxer.finish().unwrap();
        let full = parse_mkv(&bytes).unwrap();
        assert_eq!(full.blocks.len(), 8);
        // Every byte boundary between clusters is a valid stopping point: the
        // blocks written before the cut must still parse.
        for cut in (0..=bytes.len()).step_by(7) {
            let prefix = &bytes[..cut];
            let parsed = parse_mkv(prefix).expect("prefix must parse");
            assert!(parsed.tracks.len() <= 1, "cut at {cut}");
            assert!(parsed.blocks.len() <= 8);
            for (index, block) in parsed.blocks.iter().enumerate() {
                assert_eq!(block.track_id, 1);
                assert_eq!(block.timestamp_ms, index as u64 * 33);
                assert_eq!(block.data.len(), payload.len());
            }
        }
        // Cutting right before the first cluster leaves zero blocks but a
        // valid track table — the worst case for an interrupted start.
        let first_cluster = bytes
            .windows(4)
            .position(|window| window == [0x1f, 0x43, 0xb6, 0x75])
            .expect("Cluster element present");
        let header_only = &bytes[..first_cluster];
        let parsed = parse_mkv(header_only).expect("header prefix parses");
        assert_eq!(parsed.tracks.len(), 1);
        assert!(parsed.blocks.is_empty());
    }

    #[test]
    fn ebml_size_round_trip_boundaries() {
        for size in [0_u64, 1, 126, 127, 128, 16_382, 16_383, 2_097_150] {
            let mut encoded = [0; 12];
            let len = element_prefix(0xa3, Some(size), &mut encoded).unwrap();
            let mut reader = ByteReader::new(&encoded[..len]);
            let (id, parsed) = next_header(&mut reader).unwrap().unwrap();
            assert_eq!(id, 0xa3);
            assert_eq!(reader.position(), len);
            assert!(!parsed.unknown);
            assert_eq!(parsed.value as u64, size);
        }
        let unknown = [
            0x18, 0x53, 0x80, 0x67, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        ];
        let mut encoded = [0; 12];
        let len = element_prefix(0x18538067, None, &mut encoded).unwrap();
        assert_eq!(&encoded[..len], &unknown);
        assert_eq!(
            element_prefix(0, Some(0), &mut encoded),
            Err(MkvError::Invalid("zero EBML id"))
        );
        assert_eq!(
            element_prefix(0xa3, Some((1 << 56) - 1), &mut encoded),
            Err(MkvError::Invalid("EBML size too large"))
        );
        assert_eq!(encoded, unknown);
        for cut in 0..unknown.len() {
            let mut reader = ByteReader::new(&unknown[..cut]);
            assert!(next_header(&mut reader).unwrap().is_none());
            assert_eq!(reader.position(), 0);
        }
        let (id, parsed) = next_header(&mut ByteReader::new(&unknown))
            .unwrap()
            .unwrap();
        assert_eq!(id, 0x18538067);
        assert!(parsed.unknown);
        assert_eq!(parsed.value as u64, (1_u64 << 56) - 1);
        assert_eq!(
            liucast_blood::ebml_track(&[0x40, 0x80, 0xaa]).unwrap(),
            Some((128, 2))
        );
        assert_eq!(liucast_blood::ebml_track(&[0x40]).unwrap(), None);
    }

    #[test]
    fn cluster_writer_preserves_wire_format_across_vint_boundaries() {
        let mut muxer = MkvMuxer::new(Vec::new(), Vec::new()).unwrap();
        let start = muxer.bytes_written() as usize;
        let timestamp = 0x0102_0304_0506_0708_u64;
        let payload = [0xa5; 122];
        muxer.write_frame(127, timestamp, true, &payload).unwrap();
        let bytes = muxer.finish().unwrap();
        let (prefix, actual_payload) = bytes[start..].split_at(24);
        assert_eq!(
            prefix,
            [
                0x1f, 0x43, 0xb6, 0x75, 0x40, 0x8c, 0xe7, 0x88, 1, 2, 3, 4, 5, 6, 7, 8, 0xa3, 0x40,
                0x7f, 0x40, 0x7f, 0, 0, 0x80,
            ]
        );
        assert_eq!(actual_payload, payload);
        let mut prefix = [0x5a; 42];
        assert_eq!(
            liucast_blood::ebml_cluster_prefix(0, (1 << 56) - 1, 0, false, &mut prefix),
            Err(liucast_blood::BloodError::BloodStatus(16))
        );
        assert_eq!(prefix, [0x5a; 42]);
    }

    #[test]
    fn simple_block_preserves_payload_and_saturates_relative_timecodes() {
        let mut cluster = Vec::new();
        write_element_into(&mut cluster, 0xe7, &[0, 10]).unwrap();
        write_element_into(
            &mut cluster,
            0xa3,
            &[0x40, 0x80, 0xff, 0xfb, 0x80, 0xde, 0xad],
        )
        .unwrap();
        write_element_into(&mut cluster, 0xa3, &[0x81, 0x80, 0, 0, 0x42]).unwrap();
        write_element_into(&mut cluster, 0xa3, &[0x81, 0, 0]).unwrap();
        write_element_into(&mut cluster, 0xe7, &u64::MAX.to_be_bytes()).unwrap();
        write_element_into(&mut cluster, 0xa3, &[0x81, 0, 1, 0x80, 0x99]).unwrap();
        let mut blocks = Vec::new();
        parse_cluster(&cluster, &mut blocks).unwrap();
        assert_eq!(blocks.len(), 3);
        assert_eq!(
            (
                blocks[0].track_id,
                blocks[0].timestamp_ms,
                blocks[0].keyframe
            ),
            (128, 5, true)
        );
        assert_eq!(blocks[0].data, [0xde, 0xad]);
        assert_eq!((blocks[1].timestamp_ms, blocks[1].keyframe), (0, false));
        assert_eq!(blocks[2].timestamp_ms, u64::MAX);
    }
}

#[cfg(test)]
mod fuzz_tests {
    use super::*;

    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0 >> 16
        }

        fn bytes(&mut self, len: usize) -> Vec<u8> {
            (0..len).map(|_| self.next() as u8).collect()
        }
    }

    fn sample_mkv() -> Vec<u8> {
        let tracks = vec![
            Track {
                id: 1,
                kind: TrackKind::Video,
                codec: TrackCodec::UncompressedVideo {
                    width: 4,
                    height: 4,
                },
                name: "video".into(),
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
        for index in 0..6_u64 {
            muxer
                .write_frame(1, index * 33, index == 0, &[0x42; 64])
                .unwrap();
            muxer
                .write_frame(2, index * 33, true, &[0x11; 320])
                .unwrap();
        }
        muxer.finish().unwrap()
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut rng = Lcg(0xfeed_face_1234_5678);
        for _ in 0..3_000 {
            let len = (rng.next() % 80) as usize;
            let data = rng.bytes(len);
            let _ = parse_mkv(&data);
        }
    }

    #[test]
    fn bit_flips_in_valid_mkv_never_panic() {
        let valid = sample_mkv();
        let mut rng = Lcg(0x0123_4567_89ab_cdef);
        for _ in 0..800 {
            let mut mutated = valid.clone();
            let index = (rng.next() as usize) % mutated.len();
            mutated[index] ^= 1 << (rng.next() % 8);
            let _ = parse_mkv(&mutated);
        }
    }

    #[test]
    fn sampled_truncations_never_panic() {
        let valid = sample_mkv();
        for cut in (0..=valid.len()).step_by(13) {
            let parsed = parse_mkv(&valid[..cut]);
            if let Ok(summary) = parsed {
                assert!(summary.tracks.len() <= 2);
                assert!(summary.blocks.len() <= 12);
            }
        }
    }

    #[test]
    fn pathological_ebml_sizes_and_ids_never_panic() {
        // EBML header with hostile size vints and unknown hierarchies.
        let cases: Vec<Vec<u8>> = vec![
            vec![0x1a, 0x45, 0xdf, 0xa3, 0xff],
            vec![
                0x1a, 0x45, 0xdf, 0xa3, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            ],
            vec![
                0x18, 0x53, 0x80, 0x67, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            ],
            vec![0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            vec![0xff; 32],
            vec![
                0x1f, 0x43, 0xb6, 0x75, 0x8f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            ],
        ];
        for data in cases {
            let _ = parse_mkv(&data);
        }
        // All-ones and all-zeros bodies of several lengths.
        for len in [0_usize, 1, 2, 3, 7, 8, 9, 15, 16, 64, 256] {
            let _ = parse_mkv(&vec![0_u8; len]);
            let _ = parse_mkv(&vec![0xff_u8; len]);
        }
    }
}
