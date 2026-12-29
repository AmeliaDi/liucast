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
    // ISO/IEC 14496-12 VisualSampleEntry: 8-byte SampleEntry header,
    // pre_defined(2) + reserved(2) + pre_defined[3](12), width/height(4),
    // resolutions(8), reserved(4), frame_count(2), compressorname(32),
    // depth(2), pre_defined(-1)(2) = 78 bytes before child boxes.
    let mut payload = vec![0; 6];
    payload.extend_from_slice(&1_u16.to_be_bytes());
    payload.extend_from_slice(&0_u16.to_be_bytes());
    payload.extend_from_slice(&0_u16.to_be_bytes());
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
    pending: Vec<Vec<Fmp4Sample>>,
    sequence_number: u32,
    bytes_written: u64,
}

#[derive(Clone, Debug)]
struct Fmp4Sample {
    decode_time: u64,
    duration: u32,
    size: u32,
    sample_flags: u32,
    composition_offset: i32,
    data: Vec<u8>,
}

impl<W: Write> Fmp4Muxer<W> {
    pub fn new(mut writer: W, tracks: Vec<Fmp4Track>) -> Result<Self, ContainerError> {
        if tracks.is_empty() {
            return Err(ContainerError::Invalid("fMP4 requires at least one track"));
        }
        let init = build_init_segment(&tracks)?;
        writer.write_all(&init)?;
        writer.flush()?;
        Ok(Self {
            writer,
            pending: vec![Vec::new(); tracks.len()],
            tracks,
            sequence_number: 1,
            bytes_written: init.len() as u64,
        })
    }

    #[cfg(test)]
    fn track(&self, id: u64) -> Result<&Fmp4Track, ContainerError> {
        self.tracks
            .iter()
            .find(|track| u64::from(track.track_id) == id)
            .ok_or(ContainerError::Invalid(
                "packet references an unknown fMP4 track",
            ))
    }

    fn track_index(&self, id: u64) -> Result<usize, ContainerError> {
        self.tracks
            .iter()
            .position(|track| u64::from(track.track_id) == id)
            .ok_or(ContainerError::Invalid(
                "packet references an unknown fMP4 track",
            ))
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), ContainerError> {
        self.writer.write_all(bytes)?;
        self.bytes_written += bytes.len() as u64;
        Ok(())
    }

    fn has_pending(&self) -> bool {
        self.pending.iter().any(|samples| !samples.is_empty())
    }

    /// Writes every buffered sample as one keyframe-aligned fragment
    /// (`moof` + `mdat`) and flushes the underlying writer. Returns the number
    /// of bytes written, or `0` when there is nothing pending.
    ///
    /// A fragment is self-contained after the init segment, so a recording
    /// interrupted at any point after this returns keeps every earlier
    /// fragment readable.
    // TODO(opt-hw): samples are copied once into `packetize_for_container`
    // buffers and then written one by one; switch to `write_vectored`/`io_uring`
    // and reuse sample buffers when profiling shows muxing on the critical path.
    pub fn flush_fragment(&mut self) -> Result<u64, ContainerError> {
        if !self.has_pending() {
            return Ok(0);
        }
        let mut mfhd_payload = Vec::with_capacity(4);
        mfhd_payload.extend_from_slice(&self.sequence_number.to_be_bytes());
        let mfhd = full_box(b"mfhd", 0, 0, &mfhd_payload);

        // Compute the exact `moof` size first so every `trun::data_offset` can
        // point at its samples inside `mdat` without a second serialization pass.
        let mut traf_sizes = Vec::with_capacity(self.tracks.len());
        for samples in &self.pending {
            if samples.is_empty() {
                continue;
            }
            let has_offsets = samples.iter().any(|sample| sample.composition_offset != 0);
            let per_sample = if has_offsets { 16 } else { 12 };
            let trun_size = 8 + 4 + 4 + 4 + samples.len() * per_sample;
            // traf header + tfhd (16) + tfdt (20) + trun
            traf_sizes.push(8 + 16 + 20 + trun_size);
        }
        let traf_total: usize = traf_sizes.iter().sum();
        let moof_size = 8 + mfhd.len() + traf_total;
        // Offset of the first sample inside `mdat` relative to the start of
        // `moof`. Tracked as `usize` and narrowed per `trun` so large
        // fragments fail cleanly instead of overflowing an intermediate.
        let mut data_offset = moof_size + 8;

        let mut moof_body = Vec::with_capacity(moof_size - 8);
        moof_body.extend_from_slice(&mfhd);
        let mut mdat_payload = 0_usize;
        for (track_index, samples) in self.pending.iter().enumerate() {
            if samples.is_empty() {
                continue;
            }
            let track = &self.tracks[track_index];
            let mut tfhd_payload = Vec::with_capacity(4);
            tfhd_payload.extend_from_slice(&track.track_id.to_be_bytes());
            let tfhd = full_box(b"tfhd", 0, 0x020000, &tfhd_payload);

            let mut tfdt_payload = Vec::with_capacity(8);
            tfdt_payload.extend_from_slice(&samples[0].decode_time.to_be_bytes());
            let tfdt = full_box(b"tfdt", 1, 0, &tfdt_payload);

            let has_offsets = samples.iter().any(|sample| sample.composition_offset != 0);
            let mut trun_flags = 0x000001 | 0x000100 | 0x000200 | 0x000400;
            if has_offsets {
                trun_flags |= 0x000800;
            }
            let trun_offset = i32::try_from(data_offset)
                .map_err(|_| ContainerError::Invalid("fMP4 fragment offset exceeds 32 bits"))?;
            let mut trun_payload = Vec::with_capacity(12 + samples.len() * 16);
            trun_payload.extend_from_slice(&(samples.len() as u32).to_be_bytes());
            trun_payload.extend_from_slice(&trun_offset.to_be_bytes());
            for sample in samples {
                trun_payload.extend_from_slice(&sample.duration.to_be_bytes());
                trun_payload.extend_from_slice(&sample.size.to_be_bytes());
                trun_payload.extend_from_slice(&sample.sample_flags.to_be_bytes());
                if has_offsets {
                    trun_payload.extend_from_slice(&sample.composition_offset.to_be_bytes());
                }
                data_offset = data_offset.checked_add(sample.size as usize).ok_or(
                    ContainerError::Invalid("fMP4 fragment offset exceeds 32 bits"),
                )?;
                mdat_payload += sample.size as usize;
            }
            let trun = full_box(b"trun", u8::from(has_offsets), trun_flags, &trun_payload);
            let mut traf_body = Vec::with_capacity(16 + 20 + trun.len());
            traf_body.extend_from_slice(&tfhd);
            traf_body.extend_from_slice(&tfdt);
            traf_body.extend_from_slice(&trun);
            moof_body.extend_from_slice(&plain_box(b"traf", &traf_body));
        }
        let moof = plain_box(b"moof", &moof_body);
        if moof.len() != moof_size {
            return Err(ContainerError::Invalid(
                "fMP4 moof size calculation diverged",
            ));
        }

        let mdat_total = u32::try_from(mdat_payload + 8)
            .map_err(|_| ContainerError::Invalid("fMP4 mdat exceeds 32 bits"))?;
        self.write_all(&moof)?;
        let mut mdat_header = [0_u8; 8];
        mdat_header[0..4].copy_from_slice(&mdat_total.to_be_bytes());
        mdat_header[4..8].copy_from_slice(b"mdat");
        self.write_all(&mdat_header)?;
        // Take every buffered sample out so the borrow checker stays happy
        // while `write_all` borrows `self` mutably.
        let pending = std::mem::take(&mut self.pending);
        for samples in &pending {
            for sample in samples {
                self.write_all(&sample.data)?;
            }
        }
        self.pending = vec![Vec::new(); self.tracks.len()];
        // Flush per fragment: the bytes written so far must survive a crash
        // that happens while the next GOP is still being assembled.
        self.writer.flush()?;
        self.sequence_number = self.sequence_number.wrapping_add(1);
        Ok((moof.len() + 8 + mdat_payload) as u64)
    }
}

impl<W: Write> Muxer for Fmp4Muxer<W> {
    type Output = W;

    // Keep packets grouped into keyframe-aligned fragments: a fragment is
    // emitted lazily when the next video keyframe arrives or at `finish`.
    fn write_packet(&mut self, packet: &EncodedPacket) -> Result<(), ContainerError> {
        let track_index = self.track_index(packet.track_id)?;
        let track = self.tracks[track_index].clone();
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
        let size = u32::try_from(data.len())
            .map_err(|_| ContainerError::Invalid("fMP4 sample exceeds 32 bits"))?;
        let sample_flags = if packet.keyframe {
            0x0200_0000_u32
        } else {
            0x0101_0000_u32
        };
        // A video keyframe closes the previous GOP so every fragment after the
        // init segment starts with an IDR/sync sample.
        if track.spec.config.codec.is_video() && packet.keyframe && self.has_pending() {
            self.flush_fragment()?;
        }
        self.pending[track_index].push(Fmp4Sample {
            decode_time,
            duration,
            size,
            sample_flags,
            composition_offset,
            data,
        });
        Ok(())
    }

    fn finish(mut self) -> Result<Self::Output, ContainerError> {
        self.flush_fragment()?;
        self.writer.flush()?;
        Ok(self.writer)
    }

    fn bytes_written(&self) -> u64 {
        self.bytes_written
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fmp4SampleInfo {
    pub track_id: u32,
    pub decode_time: u64,
    pub duration: u32,
    pub size: u32,
    pub sample_flags: u32,
    pub composition_offset: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fmp4FragmentInfo {
    pub sequence_number: u32,
    pub moof_offset: usize,
    pub mdat_payload_len: usize,
    pub samples: Vec<Fmp4SampleInfo>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fmp4Summary {
    pub has_ftyp: bool,
    pub has_moov: bool,
    /// `true` when the input ended mid-box or with a `moof` missing its
    /// `mdat`; every fragment in `fragments` is fully complete.
    pub truncated: bool,
    pub fragments: Vec<Fmp4FragmentInfo>,
}

/// Parses a fragmented MP4 file tolerantly. Complete `moof`+`mdat` pairs are
/// validated and returned; a truncated tail (power loss, killed process) is
/// reported through `truncated` instead of failing the whole file.
// TODO(opt-hw): the parser copies sample metadata and walks every box header
// byte-wise; add zero-copy borrowing for summaries and buffered skipping if
// it ever runs on the capture hot path.
pub fn parse_fmp4(data: &[u8]) -> Result<Fmp4Summary, ContainerError> {
    let mut summary = Fmp4Summary::default();
    let mut offset = 0_usize;
    let mut pending_moof: Option<(usize, u32, Vec<Fmp4SampleInfo>)> = None;
    while offset + 8 <= data.len() {
        let size = u32::from_be_bytes(match data[offset..offset + 4].try_into() {
            Ok(bytes) => bytes,
            Err(_) => unreachable!("slice length checked above"),
        });
        let kind: [u8; 4] = match data[offset + 4..offset + 8].try_into() {
            Ok(bytes) => bytes,
            Err(_) => unreachable!("slice length checked above"),
        };
        let (box_size, header_len) = if size == 1 {
            if offset + 16 > data.len() {
                summary.truncated = true;
                break;
            }
            let large = u64::from_be_bytes(match data[offset + 8..offset + 16].try_into() {
                Ok(bytes) => bytes,
                Err(_) => unreachable!("slice length checked above"),
            });
            (
                usize::try_from(large)
                    .map_err(|_| ContainerError::Invalid("fMP4 box size exceeds address space"))?,
                16,
            )
        } else if size == 0 {
            (data.len() - offset, 8)
        } else {
            (size as usize, 8)
        };
        if box_size < header_len {
            summary.truncated = true;
            break;
        }
        let Some(end) = offset.checked_add(box_size) else {
            summary.truncated = true;
            break;
        };
        if end > data.len() {
            summary.truncated = true;
            break;
        }
        let payload = &data[offset + header_len..end];
        match &kind {
            b"ftyp" => summary.has_ftyp = true,
            b"moov" => summary.has_moov = true,
            b"moof" => {
                if pending_moof.is_some() {
                    summary.truncated = true;
                }
                let (sequence_number, samples) = parse_moof(payload)?;
                pending_moof = Some((offset, sequence_number, samples));
            }
            b"mdat" => {
                if let Some((moof_offset, sequence_number, samples)) = pending_moof.take() {
                    let expected: u64 = samples.iter().map(|sample| u64::from(sample.size)).sum();
                    if expected > payload.len() as u64 {
                        summary.truncated = true;
                        break;
                    }
                    summary.fragments.push(Fmp4FragmentInfo {
                        sequence_number,
                        moof_offset,
                        mdat_payload_len: payload.len(),
                        samples,
                    });
                }
            }
            _ => {}
        }
        offset = end;
    }
    if offset < data.len() || pending_moof.is_some() {
        summary.truncated = true;
    }
    Ok(summary)
}

fn parse_moof(payload: &[u8]) -> Result<(u32, Vec<Fmp4SampleInfo>), ContainerError> {
    let mut cursor = BoxCursor::new(payload);
    let mut sequence_number = 0_u32;
    let mut samples = Vec::new();
    while cursor.remaining() > 0 {
        let Some((kind, body)) = cursor.next_box()? else {
            break;
        };
        match &kind {
            b"mfhd" => {
                let mut mfhd = BoxCursor::new(body);
                mfhd.skip(4)?;
                sequence_number = mfhd.u32()?;
            }
            b"traf" => parse_traf(body, &mut samples)?,
            _ => {}
        }
    }
    Ok((sequence_number, samples))
}

fn parse_traf(payload: &[u8], samples: &mut Vec<Fmp4SampleInfo>) -> Result<(), ContainerError> {
    let mut cursor = BoxCursor::new(payload);
    let mut track_id = 0_u32;
    let mut base_decode_time = 0_u64;
    let mut default_duration = 0_u32;
    let mut default_size = 0_u32;
    let mut default_flags = 0_u32;
    while cursor.remaining() > 0 {
        let Some((kind, body)) = cursor.next_box()? else {
            break;
        };
        match &kind {
            b"tfhd" => {
                let mut tfhd = BoxCursor::new(body);
                tfhd.skip(1)?;
                let flags = tfhd.u24()?;
                track_id = tfhd.u32()?;
                if flags & 0x000001 != 0 {
                    tfhd.skip(8)?;
                }
                if flags & 0x000002 != 0 {
                    tfhd.skip(4)?;
                }
                if flags & 0x000008 != 0 {
                    default_duration = tfhd.u32()?;
                }
                if flags & 0x000010 != 0 {
                    default_size = tfhd.u32()?;
                }
                if flags & 0x000020 != 0 {
                    default_flags = tfhd.u32()?;
                }
            }
            b"tfdt" => {
                let mut tfdt = BoxCursor::new(body);
                let version = tfdt.u8()?;
                tfdt.skip(3)?;
                base_decode_time = if version == 1 {
                    tfdt.u64()?
                } else {
                    u64::from(tfdt.u32()?)
                };
            }
            b"trun" => {
                let mut trun = BoxCursor::new(body);
                // Low 8 bits are the signedness of `composition_offset`; the
                // bit pattern is identical when reinterpreted as `i32`.
                let _version = trun.u8()?;
                let flags = trun.u24()?;
                let count = trun.u32()? as usize;
                if flags & 0x000001 != 0 {
                    trun.skip(4)?;
                }
                let first_flags = if flags & 0x000004 != 0 {
                    Some(trun.u32()?)
                } else {
                    None
                };
                // Every per-sample field is 4 bytes. `count` is attacker
                // controlled, so reject impossible counts before looping:
                // a malformed `trun` must never amplify a tiny box into
                // millions of allocations.
                let per_sample = 4
                    * (usize::from(flags & 0x000100 != 0)
                        + usize::from(flags & 0x000200 != 0)
                        + usize::from(flags & 0x000400 != 0)
                        + usize::from(flags & 0x000800 != 0));
                if per_sample > 0 {
                    if trun
                        .remaining()
                        .checked_div(per_sample)
                        .is_none_or(|limit| count > limit)
                    {
                        return Err(ContainerError::Invalid(
                            "trun sample count exceeds box payload",
                        ));
                    }
                } else if count > 16_384 {
                    // Defaults-only `trun` boxes consume no body bytes; bound
                    // the implicit sample list so parsing stays O(input).
                    return Err(ContainerError::Invalid(
                        "trun default-only sample count exceeds limit",
                    ));
                }
                let mut decode_time = base_decode_time;
                for index in 0..count {
                    let duration = if flags & 0x000100 != 0 {
                        trun.u32()?
                    } else {
                        default_duration
                    };
                    let size = if flags & 0x000200 != 0 {
                        trun.u32()?
                    } else {
                        default_size
                    };
                    let sample_flags = if flags & 0x000400 != 0 {
                        trun.u32()?
                    } else if index == 0 {
                        first_flags.unwrap_or(default_flags)
                    } else {
                        default_flags
                    };
                    let composition_offset = if flags & 0x000800 != 0 {
                        trun.u32()? as i32
                    } else {
                        0
                    };
                    samples.push(Fmp4SampleInfo {
                        track_id,
                        decode_time,
                        duration,
                        size,
                        sample_flags,
                        composition_offset,
                    });
                    decode_time = decode_time.saturating_add(u64::from(duration));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

type BoxView<'a> = ([u8; 4], &'a [u8]);

struct BoxCursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> BoxCursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.position)
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], ContainerError> {
        let end = self
            .position
            .checked_add(count)
            .filter(|end| *end <= self.data.len())
            .ok_or(ContainerError::Invalid("truncated fMP4 box field"))?;
        let slice = &self.data[self.position..end];
        self.position = end;
        Ok(slice)
    }

    fn skip(&mut self, count: usize) -> Result<(), ContainerError> {
        self.take(count).map(|_| ())
    }

    fn u8(&mut self) -> Result<u8, ContainerError> {
        Ok(self.take(1)?[0])
    }

    fn u24(&mut self) -> Result<u32, ContainerError> {
        let bytes = self.take(3)?;
        Ok((u32::from(bytes[0]) << 16) | (u32::from(bytes[1]) << 8) | u32::from(bytes[2]))
    }

    fn u32(&mut self) -> Result<u32, ContainerError> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Result<u64, ContainerError> {
        let bytes = self.take(8)?;
        Ok(u64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    fn next_box(&mut self) -> Result<Option<BoxView<'a>>, ContainerError> {
        if self.remaining() == 0 {
            return Ok(None);
        }
        if self.remaining() < 8 {
            return Err(ContainerError::Invalid("truncated fMP4 box header"));
        }
        let size = self.u32()? as usize;
        let kind: [u8; 4] = match self.take(4)?.try_into() {
            Ok(bytes) => bytes,
            Err(_) => unreachable!("slice length checked above"),
        };
        let payload_len = size
            .checked_sub(8)
            .ok_or(ContainerError::Invalid("invalid fMP4 box size"))?;
        let body = self.take(payload_len)?;
        Ok(Some((kind, body)))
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

    fn h264_video_track(id: u64) -> Fmp4Track {
        let config = CodecConfig::video(VideoParameters::new(
            VideoCodec::H264,
            1280,
            720,
            FrameRate::fps(30),
        ))
        .unwrap();
        Fmp4Track::new(TrackSpec::new(id, config).named("video")).unwrap()
    }

    fn aac_audio_track(id: u64) -> Fmp4Track {
        let config =
            CodecConfig::audio(AudioParameters::new(AudioCodec::AacLc, 48_000, 2)).unwrap();
        Fmp4Track::new(TrackSpec::new(id, config).named("audio")).unwrap()
    }

    /// Records 30 video frames (keyframes at 0, 10 and 20) with 3 AAC frames
    /// per video frame, producing three keyframe-aligned fragments.
    pub(super) fn keyframe_aligned_recording() -> Vec<u8> {
        let video = h264_video_track(1);
        let audio = aac_audio_track(2);
        let video_timescale = video.spec.timescale;
        let audio_timescale = audio.spec.timescale;
        let mut muxer = Fmp4Muxer::new(Vec::new(), vec![video, audio]).unwrap();
        let mut audio_index = 0_i64;
        for frame in 0..30_i64 {
            let keyframe = frame % 10 == 0;
            let payload = if keyframe {
                vec![0, 0, 0, 2, 0x65, 0x88]
            } else {
                vec![0, 0, 0, 2, 0x41, 0x9a]
            };
            let video_packet =
                EncodedPacket::new(Codec::Video(VideoCodec::H264), frame * 3_000, payload)
                    .with_track(1)
                    .with_timebase(1, video_timescale)
                    .with_duration(3_000)
                    .with_keyframe(keyframe)
                    .with_format(liucast_codec::BitstreamFormat::Avcc);
            muxer.write_packet(&video_packet).unwrap();
            for _ in 0..3 {
                let audio_packet = EncodedPacket::new(
                    Codec::Audio(AudioCodec::AacLc),
                    audio_index * 1_024,
                    vec![0x21, 0x10, 0x04, 0x60],
                )
                .with_track(2)
                .with_timebase(1, audio_timescale)
                .with_duration(1_024)
                .with_keyframe(true)
                .with_format(liucast_codec::BitstreamFormat::AacRaw);
                muxer.write_packet(&audio_packet).unwrap();
                audio_index += 1;
            }
        }
        muxer.finish().unwrap()
    }

    #[test]
    fn fragments_align_to_video_keyframes() {
        let bytes = keyframe_aligned_recording();
        let summary = parse_fmp4(&bytes).unwrap();
        assert!(summary.has_ftyp);
        assert!(summary.has_moov);
        assert!(!summary.truncated);
        assert_eq!(summary.fragments.len(), 3);

        let expected_first_decode_times = [(0_u64, 0_u64), (30_000, 30_720), (60_000, 61_440)];
        for (index, fragment) in summary.fragments.iter().enumerate() {
            assert_eq!(fragment.sequence_number, index as u32 + 1);
            let video: Vec<&Fmp4SampleInfo> = fragment
                .samples
                .iter()
                .filter(|sample| sample.track_id == 1)
                .collect();
            let audio: Vec<&Fmp4SampleInfo> = fragment
                .samples
                .iter()
                .filter(|sample| sample.track_id == 2)
                .collect();
            assert_eq!(video.len(), 10);
            assert_eq!(audio.len(), 30);
            let (video_dts, audio_dts) = expected_first_decode_times[index];
            assert_eq!(video[0].decode_time, video_dts);
            assert_eq!(audio[0].decode_time, audio_dts);
            for (offset, sample) in video.iter().enumerate() {
                assert_eq!(sample.duration, 3_000);
                assert_eq!(sample.size, 6);
                assert_eq!(sample.decode_time, video_dts + offset as u64 * 3_000);
                let expected_flags = if offset == 0 {
                    0x0200_0000
                } else {
                    0x0101_0000
                };
                assert_eq!(sample.sample_flags, expected_flags);
            }
            for (offset, sample) in audio.iter().enumerate() {
                assert_eq!(sample.duration, 1_024);
                assert_eq!(sample.size, 4);
                assert_eq!(sample.decode_time, audio_dts + offset as u64 * 1_024);
            }
            let payload: usize = fragment
                .samples
                .iter()
                .map(|sample| sample.size as usize)
                .sum();
            assert_eq!(fragment.mdat_payload_len, payload);
        }

        // Top-level boxes alternate `moof` and `mdat` after the init segment
        // and each parsed fragment points at its real `moof` offset.
        let boxes = crate::top_level_boxes(&bytes);
        let kinds: Vec<[u8; 4]> = boxes.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(
            kinds,
            [*b"ftyp", *b"moov", *b"moof", *b"mdat", *b"moof", *b"mdat", *b"moof", *b"mdat"]
        );
        let mut offset = 0_usize;
        let mut moof_offsets = Vec::new();
        for (kind, size) in &boxes {
            if kind == b"moof" {
                moof_offsets.push(offset);
            }
            offset += size;
        }
        let parsed_offsets: Vec<usize> = summary
            .fragments
            .iter()
            .map(|fragment| fragment.moof_offset)
            .collect();
        assert_eq!(parsed_offsets, moof_offsets);
    }

    #[test]
    fn truncated_fmp4_keeps_only_complete_fragments() {
        let bytes = keyframe_aligned_recording();
        let boxes = crate::top_level_boxes(&bytes);
        let mut offset = 0_usize;
        let mut moofs = Vec::new();
        for (kind, size) in &boxes {
            if kind == b"moof" {
                moofs.push((offset, *size));
            }
            offset += size;
        }
        assert_eq!(offset, bytes.len());
        assert_eq!(moofs.len(), 3);

        for cut in (0..=bytes.len()).step_by(11) {
            let summary = parse_fmp4(&bytes[..cut]).unwrap();
            assert!(summary.fragments.len() <= 3);
            for fragment in &summary.fragments {
                let expected: usize = fragment
                    .samples
                    .iter()
                    .map(|sample| sample.size as usize)
                    .sum();
                assert_eq!(fragment.mdat_payload_len, expected);
                assert!(fragment.moof_offset + 8 <= cut);
            }
            if cut == bytes.len() {
                assert!(!summary.truncated);
                assert_eq!(summary.fragments.len(), 3);
            }
        }

        // Cutting exactly on a box boundary yields a clean prefix.
        let first_boundary = moofs[1].0;
        let boundary = parse_fmp4(&bytes[..first_boundary]).unwrap();
        assert!(!boundary.truncated);
        assert_eq!(boundary.fragments.len(), 1);
        assert_eq!(boundary.fragments[0].sequence_number, 1);

        // Cutting one byte into the second `moof` keeps the first fragment
        // and reports the tail as truncated.
        let mid_moof = parse_fmp4(&bytes[..first_boundary + 5]).unwrap();
        assert!(mid_moof.truncated);
        assert_eq!(mid_moof.fragments.len(), 1);

        // Cutting inside the second `mdat` drops the incomplete fragment.
        let mid_mdat = first_boundary + moofs[1].1 + 3;
        let partial = parse_fmp4(&bytes[..mid_mdat]).unwrap();
        assert!(partial.truncated);
        assert_eq!(partial.fragments.len(), 1);
        assert_eq!(partial.fragments[0].sequence_number, 1);

        // Cutting inside the last fragment keeps the two earlier ones.
        let tail = parse_fmp4(&bytes[..bytes.len() - 1]).unwrap();
        assert!(tail.truncated);
        assert_eq!(tail.fragments.len(), 2);
        assert_eq!(tail.fragments[1].sequence_number, 2);

        // A cut inside the init segment leaves no fragments.
        let early = parse_fmp4(&bytes[..16]).unwrap();
        assert!(early.truncated);
        assert!(early.fragments.is_empty());
        assert!(!early.has_moov);
    }
}

#[cfg(test)]
mod fuzz_tests {
    use super::*;

    /// Deterministic 64-bit LCG so the malformed-input corpus is reproducible
    /// across hosts without any external dependency.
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

    fn raw_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut output = (body.len() as u32 + 8).to_be_bytes().to_vec();
        output.extend_from_slice(kind);
        output.extend_from_slice(body);
        output
    }

    #[test]
    fn trun_with_huge_sample_count_is_rejected_without_allocating() {
        // `moof` -> `traf` -> `trun` with flags = 0 (no per-sample fields) and
        // count = 0xFFFF_FFFF. Before the fix the parser would push ~4e9
        // samples and exhaust memory.
        let trun_body = [0_u8, 0, 0, 0, 0xff, 0xff, 0xff, 0xff];
        let traf = raw_box(b"traf", &raw_box(b"trun", &trun_body));
        let moof = raw_box(b"moof", &traf);
        let mut bytes = raw_box(b"ftyp", &[0, 0, 0, 0]);
        bytes.extend_from_slice(&moof);
        let error = parse_fmp4(&bytes).expect_err("impossible trun count must fail");
        assert!(
            matches!(error, ContainerError::Invalid(_)),
            "unexpected error: {error:?}"
        );

        // Same attack with a per-sample field flag set.
        let trun_filled = [0_u8, 0, 0, 0x01, 0xff, 0xff, 0xff, 0xff];
        let traf = raw_box(b"traf", &raw_box(b"trun", &trun_filled));
        let moof = raw_box(b"moof", &traf);
        let mut bytes = raw_box(b"ftyp", &[0, 0, 0, 0]);
        bytes.extend_from_slice(&moof);
        assert!(parse_fmp4(&bytes).is_err());
    }

    #[test]
    fn trun_with_feasible_count_still_parses() {
        // flags 0x000100 (duration present) with one sample.
        let trun_body = [0_u8, 0, 0x01, 0x00, 0, 0, 0, 1, 0, 0, 0, 42];
        let traf = raw_box(b"traf", &raw_box(b"trun", &trun_body));
        let moof = raw_box(b"moof", &traf);
        let mdat = raw_box(b"mdat", &[0u8; 8]);
        let mut bytes = raw_box(b"ftyp", &[0, 0, 0, 0]);
        bytes.extend_from_slice(&moof);
        bytes.extend_from_slice(&mdat);
        let summary = parse_fmp4(&bytes).unwrap();
        assert_eq!(summary.fragments.len(), 1);
        assert_eq!(summary.fragments[0].samples.len(), 1);
        assert_eq!(summary.fragments[0].samples[0].duration, 42);
        assert_eq!(summary.fragments[0].samples[0].size, 0);
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut rng = Lcg(0x1234_5678_9abc_def0);
        for _ in 0..2_000 {
            let len = (rng.next() % 64) as usize;
            let data = rng.bytes(len);
            let _ = parse_fmp4(&data);
        }
    }

    #[test]
    fn single_bit_flips_in_valid_fmp4_are_tolerated() {
        let valid = super::tests::keyframe_aligned_recording();
        let mut rng = Lcg(0xdead_beef_cafe_f00d);
        for _ in 0..500 {
            let mut mutated = valid.clone();
            let index = (rng.next() as usize) % mutated.len();
            mutated[index] ^= 1 << (rng.next() % 8);
            let _ = parse_fmp4(&mutated);
        }
    }

    #[test]
    fn box_size_extremes_do_not_panic() {
        for size in [0_u32, 1, 7, 8, 9, u32::MAX] {
            let mut bytes = size.to_be_bytes().to_vec();
            bytes.extend_from_slice(b"moof");
            bytes.extend_from_slice(&[0xff; 32]);
            let _ = parse_fmp4(&bytes);
        }
    }
}
