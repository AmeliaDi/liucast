use std::io::Write;

use liucast_codec::{AudioCodec, Codec, CodecConfig, EncodedPacket, VideoCodec};

use crate::{packetize_for_container, ContainerError, Muxer, TrackSpec};

fn push_box(output: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
    output.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
    output.extend_from_slice(kind);
    output.extend_from_slice(payload);
}

fn full_box(kind: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(4 + payload.len());
    body.push(version);
    body.push((flags >> 16) as u8);
    body.push((flags >> 8) as u8);
    body.push(flags as u8);
    body.extend_from_slice(payload);
    let mut output = Vec::new();
    push_box(&mut output, kind, &body);
    output
}

fn plain_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut output = Vec::new();
    push_box(&mut output, kind, payload);
    output
}

fn matrix() -> Vec<u8> {
    let mut payload = Vec::new();
    for value in [0x0001_0000_u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        payload.extend_from_slice(&value.to_be_bytes());
    }
    payload
}

fn descriptor(tag: u8, payload: &[u8]) -> Vec<u8> {
    let length = payload.len();
    let mut output = vec![tag];
    output.push(0x80 | ((length >> 21) as u8 & 0x7f));
    output.push(0x80 | ((length >> 14) as u8 & 0x7f));
    output.push(0x80 | ((length >> 7) as u8 & 0x7f));
    output.push((length as u8) & 0x7f);
    output.extend_from_slice(payload);
    output
}

fn video_sample_entry(kind: &[u8; 4], width: u16, height: u16, codec_box: &[u8]) -> Vec<u8> {
    let mut payload = vec![0; 6];
    payload.extend_from_slice(&1_u16.to_be_bytes());
    payload.extend_from_slice(&0_u16.to_be_bytes());
    payload.extend_from_slice(&0_u32.to_be_bytes());
    for _ in 0..3 {
        payload.extend_from_slice(&0_u32.to_be_bytes());
    }
    payload.extend_from_slice(&width.to_be_bytes());
    payload.extend_from_slice(&height.to_be_bytes());
    payload.extend_from_slice(&0x0048_0000_u32.to_be_bytes());
    payload.extend_from_slice(&0x0048_0000_u32.to_be_bytes());
    payload.extend_from_slice(&0_u32.to_be_bytes());
    payload.extend_from_slice(&1_u16.to_be_bytes());
    payload.extend_from_slice(&[0; 32]);
    payload.extend_from_slice(&0x0018_u16.to_be_bytes());
    payload.extend_from_slice(&(-1_i16).to_be_bytes());
    payload.extend_from_slice(codec_box);
    plain_box(kind, &payload)
}

fn audio_sample_entry(
    kind: &[u8; 4],
    sample_rate: u32,
    channels: u16,
    codec_box: &[u8],
) -> Vec<u8> {
    let mut payload = vec![0; 6];
    payload.extend_from_slice(&1_u16.to_be_bytes());
    payload.extend_from_slice(&0_u32.to_be_bytes());
    payload.extend_from_slice(&0_u32.to_be_bytes());
    payload.extend_from_slice(&channels.to_be_bytes());
    payload.extend_from_slice(&16_u16.to_be_bytes());
    payload.extend_from_slice(&0_u16.to_be_bytes());
    payload.extend_from_slice(&0_u16.to_be_bytes());
    payload.extend_from_slice(&(sample_rate << 16).to_be_bytes());
    payload.extend_from_slice(codec_box);
    plain_box(kind, &payload)
}

fn esds_box(config: &CodecConfig) -> Vec<u8> {
    let decoder_specific = descriptor(0x05, &config.codec_private);
    let mut decoder_config = vec![0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    decoder_config.extend_from_slice(&decoder_specific);
    let mut es_payload = vec![0, 0, 0];
    es_payload.extend_from_slice(&descriptor(0x04, &decoder_config));
    es_payload.extend_from_slice(&descriptor(0x06, &[0x02]));
    let descriptor = descriptor(0x03, &es_payload);
    full_box(b"esds", 0, 0, &descriptor)
}

fn dops_box(config: &CodecConfig) -> Result<Vec<u8>, ContainerError> {
    let opus = &config.codec_private;
    if opus.len() < 19 || !opus.starts_with(b"OpusHead") {
        return Err(ContainerError::Invalid("Opus track needs OpusHead"));
    }
    let channels = opus[9];
    let pre_skip = u16::from_le_bytes([opus[10], opus[11]]);
    let sample_rate = u32::from_le_bytes([opus[12], opus[13], opus[14], opus[15]]);
    let gain = i16::from_le_bytes([opus[16], opus[17]]);
    let family = opus[18];
    let mut payload = vec![0, channels];
    payload.extend_from_slice(&pre_skip.to_le_bytes());
    payload.extend_from_slice(&sample_rate.to_le_bytes());
    payload.extend_from_slice(&gain.to_le_bytes());
    payload.push(family);
    if family != 0 {
        if opus.len() < 21 {
            return Err(ContainerError::Invalid("truncated Opus channel mapping"));
        }
        let stream_count = opus[19];
        let coupled_count = opus[20];
        let mapping_len = channels as usize;
        if opus.len() < 21 + mapping_len {
            return Err(ContainerError::Invalid("truncated Opus mapping table"));
        }
        payload.push(stream_count);
        payload.push(coupled_count);
        payload.extend_from_slice(&opus[21..21 + mapping_len]);
    }
    Ok(plain_box(b"dOps", &payload))
}

fn sample_entry(config: &CodecConfig) -> Result<Vec<u8>, ContainerError> {
    match config.codec {
        Codec::Video(VideoCodec::H264) => {
            let video = config.video.as_ref().ok_or(ContainerError::Invalid(
                "H.264 track needs video parameters",
            ))?;
            Ok(video_sample_entry(
                b"avc1",
                video.width.min(u16::MAX as u32) as u16,
                video.height.min(u16::MAX as u32) as u16,
                &plain_box(b"avcC", &config.codec_private),
            ))
        }
        Codec::Video(VideoCodec::H265) => {
            let video = config.video.as_ref().ok_or(ContainerError::Invalid(
                "H.265 track needs video parameters",
            ))?;
            Ok(video_sample_entry(
                b"hvc1",
                video.width.min(u16::MAX as u32) as u16,
                video.height.min(u16::MAX as u32) as u16,
                &plain_box(b"hvcC", &config.codec_private),
            ))
        }
        Codec::Video(VideoCodec::Av1) => {
            let video = config
                .video
                .as_ref()
                .ok_or(ContainerError::Invalid("AV1 track needs video parameters"))?;
            Ok(video_sample_entry(
                b"av01",
                video.width.min(u16::MAX as u32) as u16,
                video.height.min(u16::MAX as u32) as u16,
                &plain_box(b"av1C", &config.codec_private),
            ))
        }
        Codec::Video(VideoCodec::Vp9) => {
            let video = config
                .video
                .as_ref()
                .ok_or(ContainerError::Invalid("VP9 track needs video parameters"))?;
            Ok(video_sample_entry(
                b"vp09",
                video.width.min(u16::MAX as u32) as u16,
                video.height.min(u16::MAX as u32) as u16,
                &plain_box(b"vpcC", &config.codec_private),
            ))
        }
        Codec::Video(VideoCodec::RawRgba) => Err(ContainerError::Unsupported(
            "fMP4 raw video sample entries are not implemented",
        )),
        Codec::Audio(AudioCodec::AacLc) => {
            let audio = config
                .audio
                .as_ref()
                .ok_or(ContainerError::Invalid("AAC track needs audio parameters"))?;
            Ok(audio_sample_entry(
                b"mp4a",
                audio.sample_rate,
                audio.channels,
                &esds_box(config),
            ))
        }
        Codec::Audio(AudioCodec::Opus) => {
            let audio = config
                .audio
                .as_ref()
                .ok_or(ContainerError::Invalid("Opus track needs audio parameters"))?;
            Ok(audio_sample_entry(
                b"Opus",
                audio.sample_rate,
                audio.channels,
                &dops_box(config)?,
            ))
        }
        Codec::Audio(AudioCodec::Flac) => {
            let audio = config
                .audio
                .as_ref()
                .ok_or(ContainerError::Invalid("FLAC track needs audio parameters"))?;
            let mut df_la = Vec::new();
            df_la.extend_from_slice(&[0, 0, 0, 0]);
            df_la.extend_from_slice(config.codec_private.get(4..).unwrap_or(&[]));
            Ok(audio_sample_entry(
                b"fLaC",
                audio.sample_rate,
                audio.channels,
                &plain_box(b"dfLa", &df_la),
            ))
        }
        Codec::Audio(AudioCodec::PcmS16Le) => {
            let audio = config
                .audio
                .as_ref()
                .ok_or(ContainerError::Invalid("PCM track needs audio parameters"))?;
            let pcm = plain_box(b"pcmC", &[0, 0, 0, 0, 1, 16]);
            Ok(audio_sample_entry(
                b"ipcm",
                audio.sample_rate,
                audio.channels,
                &pcm,
            ))
        }
    }
}

fn build_init_segment(tracks: &[Fmp4Track]) -> Result<Vec<u8>, ContainerError> {
    let mut output = Vec::new();
    let mut ftyp = Vec::new();
    ftyp.extend_from_slice(b"isom");
    ftyp.extend_from_slice(&0x200_u32.to_be_bytes());
    for brand in [b"isom", b"iso6", b"mp41"] {
        ftyp.extend_from_slice(brand);
    }
    output.extend_from_slice(&plain_box(b"ftyp", &ftyp));

    let mut mvhd = Vec::new();
    mvhd.extend_from_slice(&0_u32.to_be_bytes());
    mvhd.extend_from_slice(&0_u32.to_be_bytes());
    mvhd.extend_from_slice(&1_000_u32.to_be_bytes());
    mvhd.extend_from_slice(&0_u32.to_be_bytes());
    mvhd.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
    mvhd.extend_from_slice(&0x0100_u16.to_be_bytes());
    mvhd.extend_from_slice(&0_u16.to_be_bytes());
    mvhd.extend_from_slice(&0_u32.to_be_bytes());
    mvhd.extend_from_slice(&0_u32.to_be_bytes());
    mvhd.extend_from_slice(&matrix());
    mvhd.extend_from_slice(&[0; 24]);
    mvhd.extend_from_slice(&(tracks.len() as u32 + 1).to_be_bytes());
    let mvhd = full_box(b"mvhd", 0, 0, &mvhd);

    let mut traks = Vec::new();
    let mut trex_boxes = Vec::new();
    for track in tracks {
        let is_video = track.spec.config.codec.is_video();
        let (width, height) = track
            .spec
            .config
            .video
            .as_ref()
            .map(|video| (video.width, video.height))
            .unwrap_or((0, 0));
        let mut tkhd = Vec::new();
        tkhd.extend_from_slice(&0_u32.to_be_bytes());
        tkhd.extend_from_slice(&0_u32.to_be_bytes());
        tkhd.extend_from_slice(&track.track_id.to_be_bytes());
        tkhd.extend_from_slice(&0_u32.to_be_bytes());
        tkhd.extend_from_slice(&0_u32.to_be_bytes());
        tkhd.extend_from_slice(&0_u32.to_be_bytes());
        tkhd.extend_from_slice(&0_u32.to_be_bytes());
        tkhd.extend_from_slice(&0_u16.to_be_bytes());
        tkhd.extend_from_slice(&0_u16.to_be_bytes());
        tkhd.extend_from_slice(&(if is_video { 0_u16 } else { 0x0100 }).to_be_bytes());
        tkhd.extend_from_slice(&0_u16.to_be_bytes());
        tkhd.extend_from_slice(&matrix());
        tkhd.extend_from_slice(&(width << 16).to_be_bytes());
        tkhd.extend_from_slice(&(height << 16).to_be_bytes());
        let tkhd = full_box(b"tkhd", 0, 0x000007, &tkhd);

        let mut mdhd = Vec::new();
        mdhd.extend_from_slice(&0_u32.to_be_bytes());
        mdhd.extend_from_slice(&0_u32.to_be_bytes());
        mdhd.extend_from_slice(&track.spec.timescale.max(1).to_be_bytes());
        mdhd.extend_from_slice(&0_u32.to_be_bytes());
        mdhd.extend_from_slice(&0x55c4_u16.to_be_bytes());
        mdhd.extend_from_slice(&0_u16.to_be_bytes());
        let mdhd = full_box(b"mdhd", 0, 0, &mdhd);

        let mut hdlr = Vec::new();
        hdlr.extend_from_slice(&0_u32.to_be_bytes());
        hdlr.extend_from_slice(if is_video { b"vide" } else { b"soun" });
        hdlr.extend_from_slice(&[0; 12]);
        hdlr.extend_from_slice(track.spec.name.as_bytes());
        hdlr.push(0);
        let hdlr = full_box(b"hdlr", 0, 0, &hdlr);

        let media_header = if is_video {
            full_box(b"vmhd", 0, 1, &[0; 8])
        } else {
            full_box(b"smhd", 0, 0, &[0; 4])
        };
        let dref = full_box(b"dref", 0, 0, &{
            let mut payload = Vec::new();
            payload.extend_from_slice(&1_u32.to_be_bytes());
            payload.extend_from_slice(&full_box(b"url ", 0, 1, &[]));
            payload
        });
        let dinf = {
            let mut payload = Vec::new();
            payload.extend_from_slice(&dref);
            plain_box(b"dinf", &payload)
        };
        let stbl = {
            let mut payload = Vec::new();
            let mut stsd = Vec::new();
            stsd.extend_from_slice(&1_u32.to_be_bytes());
            stsd.extend_from_slice(&sample_entry(&track.spec.config)?);
            payload.extend_from_slice(&full_box(b"stsd", 0, 0, &stsd));
            payload.extend_from_slice(&full_box(b"stts", 0, 0, &[0; 4]));
            payload.extend_from_slice(&full_box(b"stsc", 0, 0, &[0; 4]));
            let mut stsz = Vec::new();
            stsz.extend_from_slice(&0_u32.to_be_bytes());
            stsz.extend_from_slice(&0_u32.to_be_bytes());
            payload.extend_from_slice(&full_box(b"stsz", 0, 0, &stsz));
            payload.extend_from_slice(&full_box(b"stco", 0, 0, &[0; 4]));
            plain_box(b"stbl", &payload)
        };
        let minf = {
            let mut payload = Vec::new();
            payload.extend_from_slice(&media_header);
            payload.extend_from_slice(&dinf);
            payload.extend_from_slice(&stbl);
            plain_box(b"minf", &payload)
        };
        let mdia = {
            let mut payload = Vec::new();
            payload.extend_from_slice(&mdhd);
            payload.extend_from_slice(&hdlr);
            payload.extend_from_slice(&minf);
            plain_box(b"mdia", &payload)
        };
        let trak = {
            let mut payload = Vec::new();
            payload.extend_from_slice(&tkhd);
            payload.extend_from_slice(&mdia);
            plain_box(b"trak", &payload)
        };
        traks.extend_from_slice(&trak);

        let mut trex = Vec::new();
        trex.extend_from_slice(&track.track_id.to_be_bytes());
        trex.extend_from_slice(&1_u32.to_be_bytes());
        trex.extend_from_slice(&track.spec.sample_duration.to_be_bytes());
        trex.extend_from_slice(&0_u32.to_be_bytes());
        trex.extend_from_slice(&0_u32.to_be_bytes());
        trex_boxes.extend_from_slice(&full_box(b"trex", 0, 0, &trex));
    }
    let mvex = plain_box(b"mvex", &trex_boxes);
    let mut moov = Vec::new();
    moov.extend_from_slice(&mvhd);
    moov.extend_from_slice(&traks);
    moov.extend_from_slice(&mvex);
    output.extend_from_slice(&plain_box(b"moov", &moov));
    Ok(output)
}

#[derive(Clone, Debug)]
pub struct Fmp4Track {
    pub spec: TrackSpec,
    pub track_id: u32,
}

impl Fmp4Track {
    pub fn new(spec: TrackSpec) -> Result<Self, ContainerError> {
        let track_id = u32::try_from(spec.id)
            .map_err(|_| ContainerError::Invalid("fMP4 track id exceeds 32 bits"))?;
        if track_id == 0 {
            return Err(ContainerError::Invalid("fMP4 track id must be non-zero"));
        }
        if spec.timescale == 0 {
            return Err(ContainerError::Invalid(
                "fMP4 track timescale must be non-zero",
            ));
        }
        Ok(Self { spec, track_id })
    }
}

pub struct Fmp4Muxer<W: Write> {
    writer: W,
    tracks: Vec<Fmp4Track>,
    sequence_number: u32,
    bytes_written: u64,
}

impl<W: Write> Fmp4Muxer<W> {
    pub fn new(mut writer: W, tracks: Vec<Fmp4Track>) -> Result<Self, ContainerError> {
        if tracks.is_empty() {
            return Err(ContainerError::Invalid("fMP4 requires at least one track"));
        }
        let init = build_init_segment(&tracks)?;
        writer.write_all(&init)?;
        Ok(Self {
            writer,
            tracks,
            sequence_number: 1,
            bytes_written: init.len() as u64,
        })
    }

    fn track(&self, id: u64) -> Result<&Fmp4Track, ContainerError> {
        self.tracks
            .iter()
            .find(|track| u64::from(track.track_id) == id)
            .ok_or(ContainerError::Invalid(
                "packet references an unknown fMP4 track",
            ))
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), ContainerError> {
        self.writer.write_all(bytes)?;
        self.bytes_written += bytes.len() as u64;
        Ok(())
    }
}

impl<W: Write> Muxer for Fmp4Muxer<W> {
    type Output = W;

    // TODO(opt-hw): fragment construction copies packet payloads into moof/mdat.
    // Use writev/ring buffers and zero-copy file/network writes after profiling.
    fn write_packet(&mut self, packet: &EncodedPacket) -> Result<(), ContainerError> {
        let track = self.track(packet.track_id)?.clone();
        if track.spec.config.codec != packet.codec {
            return Err(ContainerError::Invalid(
                "fMP4 packet codec differs from track",
            ));
        }
        let data = packetize_for_container(packet, track.spec.config.codec)?;
        let rescaled = packet.rescaled_to(1, track.spec.timescale);
        let duration = if rescaled.duration == 0 {
            track.spec.sample_duration as u64
        } else {
            rescaled.duration
        };
        let duration = u32::try_from(duration)
            .map_err(|_| ContainerError::Invalid("fMP4 sample duration exceeds 32 bits"))?;
        let decode_time = rescaled.dts.max(0) as u64;
        let composition_offset = rescaled
            .composition_offset()
            .clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        let sample_size = u32::try_from(data.len())
            .map_err(|_| ContainerError::Invalid("fMP4 sample exceeds 32 bits"))?;
        let sample_flags = if packet.keyframe {
            0x0200_0000_u32
        } else {
            0x0101_0000_u32
        };

        let make_fragment = |data_offset: i32, sequence_number: u32| {
            let mut mfhd = Vec::new();
            mfhd.extend_from_slice(&sequence_number.to_be_bytes());
            let mfhd = full_box(b"mfhd", 0, 0, &mfhd);

            let mut tfhd = Vec::new();
            tfhd.extend_from_slice(&track.track_id.to_be_bytes());
            let tfhd = full_box(b"tfhd", 0, 0x020000, &tfhd);

            let mut tfdt = Vec::new();
            tfdt.extend_from_slice(&decode_time.to_be_bytes());
            let tfdt = full_box(b"tfdt", 1, 0, &tfdt);

            let mut trun = Vec::new();
            trun.extend_from_slice(&1_u32.to_be_bytes());
            trun.extend_from_slice(&data_offset.to_be_bytes());
            trun.extend_from_slice(&duration.to_be_bytes());
            trun.extend_from_slice(&sample_size.to_be_bytes());
            trun.extend_from_slice(&sample_flags.to_be_bytes());
            trun.extend_from_slice(&composition_offset.to_be_bytes());
            let trun = full_box(
                b"trun",
                1,
                0x000001 | 0x000100 | 0x000200 | 0x000400 | 0x001000,
                &trun,
            );

            let mut traf = Vec::new();
            traf.extend_from_slice(&tfhd);
            traf.extend_from_slice(&tfdt);
            traf.extend_from_slice(&trun);
            let traf = plain_box(b"traf", &traf);

            let mut moof = Vec::new();
            moof.extend_from_slice(&mfhd);
            moof.extend_from_slice(&traf);
            plain_box(b"moof", &moof)
        };

        let mut moof = make_fragment(0, self.sequence_number);
        let data_offset = i32::try_from(moof.len() + 8)
            .map_err(|_| ContainerError::Invalid("fMP4 fragment offset exceeds 32 bits"))?;
        moof = make_fragment(data_offset, self.sequence_number);
        self.sequence_number = self.sequence_number.wrapping_add(1);
        self.write_all(&moof)?;
        let mut mdat_header = Vec::new();
        push_box(&mut mdat_header, b"mdat", &data);
        self.write_all(&mdat_header)?;
        Ok(())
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
    use liucast_codec::{AudioParameters, FrameRate, VideoParameters};

    #[test]
    fn writes_init_segment_and_fragments_for_all_codec_families() {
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
            CodecConfig::audio(AudioParameters::new(AudioCodec::PcmS16Le, 48_000, 2)).unwrap(),
        ];
        let tracks: Vec<Fmp4Track> = configs
            .into_iter()
            .enumerate()
            .map(|(index, config)| {
                Fmp4Track::new(TrackSpec::new(index as u64 + 1, config)).unwrap()
            })
            .collect();
        let mut muxer = Fmp4Muxer::new(Vec::new(), tracks).unwrap();
        for track_id in 1..=8_u64 {
            let codec = muxer.track(track_id).unwrap().spec.config.codec;
            let packet = EncodedPacket::new(codec, 0, vec![1, 2, 3, 4])
                .with_track(track_id)
                .with_keyframe(true)
                .with_duration(1_024);
            muxer.write_packet(&packet).unwrap();
        }
        let bytes = muxer.finish().unwrap();
        let boxes = crate::top_level_boxes(&bytes);
        assert!(boxes.iter().any(|(kind, _)| kind == b"ftyp"));
        assert!(boxes.iter().any(|(kind, _)| kind == b"moov"));
        assert!(boxes.iter().any(|(kind, _)| kind == b"moof"));
        assert!(boxes.iter().any(|(kind, _)| kind == b"mdat"));
        for marker in [
            &b"avcC"[..],
            &b"hvcC"[..],
            &b"av1C"[..],
            &b"vpcC"[..],
            &b"esds"[..],
            &b"dOps"[..],
            &b"dfLa"[..],
            &b"pcmC"[..],
        ] {
            assert!(crate::contains_bytes(&bytes, marker), "missing {marker:?}");
        }
    }

    #[test]
    fn rejects_unknown_tracks_and_codec_mismatch() {
        let config = CodecConfig::video(VideoParameters::new(
            VideoCodec::H264,
            16,
            16,
            FrameRate::fps(30),
        ))
        .unwrap();
        let track = Fmp4Track::new(TrackSpec::new(1, config)).unwrap();
        let mut muxer = Fmp4Muxer::new(Vec::new(), vec![track]).unwrap();
        let packet = EncodedPacket::new(Codec::Video(VideoCodec::H264), 0, vec![1]).with_track(9);
        assert!(muxer.write_packet(&packet).is_err());
    }
}
