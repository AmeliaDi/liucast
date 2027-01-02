use std::io::Write;

use liucast_codec::{AudioCodec, Codec, CodecConfig, EncodedPacket, VideoCodec};

use crate::{packetize_for_container, ContainerError, Muxer};

#[derive(Clone, Debug)]
pub struct FlvTrack {
    pub track_id: u64,
    pub config: CodecConfig,
}

pub struct FlvMuxer<W: Write> {
    writer: W,
    codecs: Vec<(u64, Codec)>,
    bytes_written: u64,
}

impl<W: Write> FlvMuxer<W> {
    pub fn new(mut writer: W, tracks: Vec<FlvTrack>) -> Result<Self, ContainerError> {
        if tracks.is_empty() {
            return Err(ContainerError::Invalid("FLV requires at least one track"));
        }
        let mut has_audio = false;
        let mut has_video = false;
        for track in &tracks {
            match track.config.codec {
                Codec::Video(VideoCodec::H264) => has_video = true,
                Codec::Audio(AudioCodec::AacLc) => has_audio = true,
                _ => {
                    return Err(ContainerError::Unsupported(
                        "FLV output currently supports H.264 and AAC-LC",
                    ))
                }
            }
        }
        let mut header = vec![b'F', b'L', b'V', 1, 0, 0, 0, 0, 9, 0, 0, 0, 0];
        if has_audio {
            header[4] |= 0x04;
        }
        if has_video {
            header[4] |= 0x01;
        }
        writer.write_all(&header)?;
        let mut muxer = Self {
            writer,
            codecs: tracks
                .iter()
                .map(|track| (track.track_id, track.config.codec))
                .collect(),
            bytes_written: header.len() as u64,
        };
        for track in &tracks {
            match track.config.codec {
                Codec::Video(VideoCodec::H264) => {
                    if track.config.codec_private.is_empty() {
                        return Err(ContainerError::Invalid("H.264 FLV track needs avcC"));
                    }
                    let mut body = vec![0x17, 0, 0, 0, 0];
                    body.extend_from_slice(&track.config.codec_private);
                    muxer.write_tag(9, 0, &body)?;
                }
                Codec::Audio(AudioCodec::AacLc) => {
                    if track.config.codec_private.is_empty() {
                        return Err(ContainerError::Invalid("AAC FLV track needs ASC"));
                    }
                    let mut body = vec![0xaf, 0];
                    body.extend_from_slice(&track.config.codec_private);
                    muxer.write_tag(8, 0, &body)?;
                }
                _ => unreachable!("unsupported tracks were rejected above"),
            }
        }
        Ok(muxer)
    }

    fn write_tag(
        &mut self,
        tag_type: u8,
        timestamp: u32,
        body: &[u8],
    ) -> Result<(), ContainerError> {
        if body.len() > 0xff_ffff {
            return Err(ContainerError::Invalid("FLV tag exceeds 24-bit size"));
        }
        let size = body.len();
        let mut header = Vec::with_capacity(11);
        header.push(tag_type);
        header.push((size >> 16) as u8);
        header.push((size >> 8) as u8);
        header.push(size as u8);
        header.push((timestamp >> 16) as u8);
        header.push((timestamp >> 8) as u8);
        header.push(timestamp as u8);
        header.push((timestamp >> 24) as u8);
        header.extend_from_slice(&[0, 0, 0]);
        self.writer.write_all(&header)?;
        self.writer.write_all(body)?;
        let previous_size = (11 + size) as u32;
        self.writer.write_all(&previous_size.to_be_bytes())?;
        self.bytes_written += (11 + size + 4) as u64;
        Ok(())
    }
}

impl<W: Write> Muxer for FlvMuxer<W> {
    type Output = W;

    // TODO(opt-hw): FLV tag construction copies AVCC/AAC payloads. Reuse scratch
    // buffers and batch writes before considering SIMD bitstream filters.
    fn write_packet(&mut self, packet: &EncodedPacket) -> Result<(), ContainerError> {
        let codec = self
            .codecs
            .iter()
            .find(|(id, _)| *id == packet.track_id)
            .map(|(_, codec)| *codec)
            .ok_or(ContainerError::Invalid(
                "packet references an unknown FLV track",
            ))?;
        if codec != packet.codec {
            return Err(ContainerError::Invalid(
                "FLV packet codec differs from track",
            ));
        }
        let timestamp = packet.pts_ms() as u32;
        match codec {
            Codec::Video(VideoCodec::H264) => {
                let data = packetize_for_container(packet, codec)?;
                let composition = (packet.pts_ms() as i64 - packet.dts_ms() as i64)
                    .clamp(-0x80_0000, 0x7f_ffff) as i32;
                let frame_type = if packet.keyframe { 1 } else { 2 };
                let mut body = Vec::with_capacity(5 + data.len());
                body.push((frame_type << 4) | 7);
                body.push(1);
                body.push((composition >> 16) as u8);
                body.push((composition >> 8) as u8);
                body.push(composition as u8);
                body.extend_from_slice(&data);
                self.write_tag(9, timestamp, &body)
            }
            Codec::Audio(AudioCodec::AacLc) => {
                let data = packetize_for_container(packet, codec)?;
                let mut body = Vec::with_capacity(2 + data.len());
                body.push(0xaf);
                body.push(1);
                body.extend_from_slice(&data);
                self.write_tag(8, timestamp, &body)
            }
            _ => Err(ContainerError::Unsupported("FLV codec")),
        }
    }

    fn finish(mut self) -> Result<Self::Output, ContainerError> {
        self.writer.flush()?;
        Ok(self.writer)
    }

    fn bytes_written(&self) -> u64 {
        self.bytes_written
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_codec::bitstream::annexb_nal;
    use liucast_codec::{
        AudioCodec, AudioParameters, CodecConfig, FrameRate, VideoCodec, VideoParameters,
    };

    #[test]
    fn writes_flv_header_sequence_headers_and_media_tags() {
        let video = CodecConfig::video(VideoParameters::new(
            VideoCodec::H264,
            64,
            36,
            FrameRate::fps(30),
        ))
        .unwrap();
        let avc_private_len = video.codec_private.len();
        let audio = CodecConfig::audio(AudioParameters::new(AudioCodec::AacLc, 48_000, 2)).unwrap();
        let mut muxer = FlvMuxer::new(
            Vec::new(),
            vec![
                FlvTrack {
                    track_id: 1,
                    config: video,
                },
                FlvTrack {
                    track_id: 2,
                    config: audio,
                },
            ],
        )
        .unwrap();
        let video_packet = EncodedPacket::new(
            Codec::Video(VideoCodec::H264),
            0,
            annexb_nal(&[0x65], &[0x88]),
        )
        .with_track(1)
        .with_format(liucast_codec::BitstreamFormat::AnnexB)
        .with_keyframe(true);
        muxer.write_packet(&video_packet).unwrap();
        let audio_packet = EncodedPacket::new(Codec::Audio(AudioCodec::AacLc), 0, vec![1, 2, 3])
            .with_track(2)
            .with_format(liucast_codec::BitstreamFormat::AacRaw);
        muxer.write_packet(&audio_packet).unwrap();
        let bytes = muxer.finish().unwrap();
        assert_eq!(&bytes[..3], b"FLV");
        assert_eq!(
            &bytes[..13],
            &[b'F', b'L', b'V', 1, 0x05, 0, 0, 0, 9, 0, 0, 0, 0]
        );
        let avc_body = 5 + avc_private_len;
        assert_eq!(
            &bytes[13..24],
            &[
                9,
                (avc_body >> 16) as u8,
                (avc_body >> 8) as u8,
                avc_body as u8,
                0,
                0,
                0,
                0,
                0,
                0,
                0
            ]
        );
        assert!(bytes.windows(3).any(|window| window == [0x17, 0, 0]));
        assert!(bytes.windows(2).any(|window| window == [0xaf, 0]));
        assert!(bytes.windows(2).any(|window| window == [0xaf, 1]));
        assert!(bytes.len() > 100);
    }

    #[test]
    fn rejects_unsupported_flv_codecs_instead_of_mislabeling_them() {
        let config = CodecConfig::audio(AudioParameters::new(AudioCodec::Opus, 48_000, 2)).unwrap();
        assert!(FlvMuxer::new(
            Vec::new(),
            vec![FlvTrack {
                track_id: 1,
                config
            }]
        )
        .is_err());
    }
}
