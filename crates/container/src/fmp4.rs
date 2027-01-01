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

fn append_words(output: &mut Vec<u8>, words: &[u32]) {
    for word in words {
        output.extend_from_slice(&word.to_be_bytes());
    }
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

fn video_sample_entry(
    kind: &[u8; 4],
    width: u32,
    height: u32,
    child: &[u8],
) -> Result<Vec<u8>, ContainerError> {
    liucast_blood::mp4_sample_entry(
        true,
        *kind,
        [width, height].map(|value| value.min(u32::from(u16::MAX))),
        child,
    )
    .map_err(ContainerError::Blood)
}

fn audio_sample_entry(
    kind: &[u8; 4],
    sample_rate: u32,
    channels: u16,
    codec_box: &[u8],
) -> Result<Vec<u8>, ContainerError> {
    liucast_blood::mp4_sample_entry(false, *kind, [sample_rate, u32::from(channels)], codec_box)
        .map_err(ContainerError::Blood)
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
            video_sample_entry(
                b"avc1",
                video.width,
                video.height,
                &plain_box(b"avcC", &config.codec_private),
            )
        }
        Codec::Video(VideoCodec::H265) => {
            let video = config.video.as_ref().ok_or(ContainerError::Invalid(
                "H.265 track needs video parameters",
            ))?;
            video_sample_entry(
                b"hvc1",
                video.width,
                video.height,
                &plain_box(b"hvcC", &config.codec_private),
            )
        }
        Codec::Video(VideoCodec::Av1) => {
            let video = config
                .video
                .as_ref()
                .ok_or(ContainerError::Invalid("AV1 track needs video parameters"))?;
            video_sample_entry(
                b"av01",
                video.width,
                video.height,
                &plain_box(b"av1C", &config.codec_private),
            )
        }
        Codec::Video(VideoCodec::Vp9) => {
            let video = config
                .video
                .as_ref()
                .ok_or(ContainerError::Invalid("VP9 track needs video parameters"))?;
            video_sample_entry(
                b"vp09",
                video.width,
                video.height,
                &plain_box(b"vpcC", &config.codec_private),
            )
        }
        Codec::Video(VideoCodec::RawRgba) => Err(ContainerError::Unsupported(
            "fMP4 raw video sample entries are not implemented",
        )),
        Codec::Audio(AudioCodec::AacLc) => {
            let audio = config
                .audio
                .as_ref()
                .ok_or(ContainerError::Invalid("AAC track needs audio parameters"))?;
            audio_sample_entry(
                b"mp4a",
                audio.sample_rate,
                audio.channels,
                &esds_box(config),
            )
        }
        Codec::Audio(AudioCodec::Opus) => {
            let audio = config
                .audio
                .as_ref()
                .ok_or(ContainerError::Invalid("Opus track needs audio parameters"))?;
            audio_sample_entry(
                b"Opus",
                audio.sample_rate,
                audio.channels,
                &dops_box(config)?,
            )
        }
        Codec::Audio(AudioCodec::Flac) => {
            let audio = config
                .audio
                .as_ref()
                .ok_or(ContainerError::Invalid("FLAC track needs audio parameters"))?;
            let mut df_la = Vec::new();
            df_la.extend_from_slice(&[0, 0, 0, 0]);
            df_la.extend_from_slice(config.codec_private.get(4..).unwrap_or(&[]));
            audio_sample_entry(
                b"fLaC",
                audio.sample_rate,
                audio.channels,
                &plain_box(b"dfLa", &df_la),
            )
        }
        Codec::Audio(AudioCodec::PcmS16Le) => {
            let audio = config
                .audio
                .as_ref()
                .ok_or(ContainerError::Invalid("PCM track needs audio parameters"))?;
            let pcm = plain_box(b"pcmC", &[0, 0, 0, 0, 1, 16]);
            audio_sample_entry(b"ipcm", audio.sample_rate, audio.channels, &pcm)
        }
    }
}

fn build_init_segment(tracks: &[Fmp4Track]) -> Result<Vec<u8>, ContainerError> {
    let mut output = Vec::new();
    let next_track = u32::try_from(tracks.len())
        .ok()
        .and_then(|count| count.checked_add(1))
        .ok_or(ContainerError::Invalid("fMP4 track count exceeds 32 bits"))?;
    let (ftyp, mvhd) = liucast_blood::mp4_movie_init(next_track).map_err(ContainerError::Blood)?;
    append_words(&mut output, &ftyp);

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
        let name = track.spec.name.as_bytes();
        let entry = sample_entry(&track.spec.config)?;
        let lengths = [name.len(), entry.len()].map(u32::try_from);
        let [Ok(name_len), Ok(entry_len)] = lengths else {
            return Err(ContainerError::Invalid(
                "fMP4 track metadata exceeds 32 bits",
            ));
        };
        let init = liucast_blood::mp4_track_init(
            track.track_id,
            [width, height],
            track.spec.timescale,
            track.spec.sample_duration,
            is_video,
            [name_len, entry_len],
        )
        .map_err(ContainerError::Blood)?;

        append_words(&mut traks, &init.trak);
        append_words(&mut traks, &init.tkhd);
        append_words(&mut traks, &init.mdia_and_handler[..2]);
        append_words(&mut traks, &init.mdhd);
        append_words(&mut traks, &init.mdia_and_handler[2..]);
        traks.extend_from_slice(name);
        traks.push(0);
        append_words(
            &mut traks,
            &init.media_prefix[..if is_video { 7 } else { 6 }],
        );
        append_words(&mut traks, &init.media_prefix[7..]);
        traks.extend_from_slice(&entry);
        append_words(&mut traks, &init.sample_suffix);
        append_words(&mut trex_boxes, &init.trex);
    }
    let mvex = plain_box(b"mvex", &trex_boxes);
    let mut moov = Vec::new();
    append_words(&mut moov, &mvhd);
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
    while offset < data.len() {
        let liucast_blood::Mp4Box::Complete { kind, header, size } =
            liucast_blood::mp4_box(&data[offset..], false).map_err(ContainerError::Blood)?
        else {
            break;
        };
        let end = offset + size;
        let payload = &data[offset + header..end];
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
                let liucast_blood::Mp4FragmentFields::Sequence(sequence) =
                    fragment_fields(liucast_blood::Mp4FragmentBox::Sequence, body)?
                else {
                    return Err(fragment_reply_error());
                };
                sequence_number = sequence;
            }
            b"traf" => parse_traf(body, &mut samples)?,
            _ => {}
        }
    }
    Ok((sequence_number, samples))
}

fn parse_traf(payload: &[u8], samples: &mut Vec<Fmp4SampleInfo>) -> Result<(), ContainerError> {
    use liucast_blood::{Mp4FragmentBox as BoxKind, Mp4FragmentFields as Fields};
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
                let Fields::Track { id, defaults } = fragment_fields(BoxKind::Track, body)? else {
                    return Err(fragment_reply_error());
                };
                track_id = id;
                for (current, replacement) in
                    [&mut default_duration, &mut default_size, &mut default_flags]
                        .into_iter()
                        .zip(defaults)
                {
                    if let Some(value) = replacement {
                        *current = value;
                    }
                }
            }
            b"tfdt" => {
                let Fields::DecodeTime(time) = fragment_fields(BoxKind::DecodeTime, body)? else {
                    return Err(fragment_reply_error());
                };
                base_decode_time = time;
            }
            b"trun" => {
                let Fields::Run {
                    count,
                    fields: flags,
                    first_flags,
                    header,
                } = fragment_fields(BoxKind::Run, body)?
                else {
                    return Err(fragment_reply_error());
                };
                liucast_blood::mp4_run_samples(
                    &body[header..],
                    count,
                    flags,
                    base_decode_time,
                    [default_duration, default_size, default_flags],
                    first_flags,
                    |sample| {
                        samples.push(Fmp4SampleInfo {
                            track_id,
                            decode_time: sample.decode_time,
                            duration: sample.duration,
                            size: sample.size,
                            sample_flags: sample.flags,
                            composition_offset: sample.composition_offset,
                        })
                    },
                )
                .map_err(ContainerError::Blood)?;
            }
            _ => {}
        }
    }
    Ok(())
}

type BoxView<'a> = ([u8; 4], &'a [u8]);

fn fragment_reply_error() -> ContainerError {
    ContainerError::Blood(liucast_blood::BloodError::BloodStatus(-1))
}

fn fragment_fields(
    kind: liucast_blood::Mp4FragmentBox,
    body: &[u8],
) -> Result<liucast_blood::Mp4FragmentFields, ContainerError> {
    use liucast_blood::BloodError::BloodStatus;
    liucast_blood::mp4_fragment_fields(kind, body).map_err(|error| match error {
        BloodStatus(30) => ContainerError::Invalid("truncated fMP4 box field"),
        BloodStatus(31) => ContainerError::Invalid("trun sample count exceeds box payload"),
        BloodStatus(32) => ContainerError::Invalid("trun default-only sample count exceeds limit"),
        other => ContainerError::Blood(other),
    })
}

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

    fn next_box(&mut self) -> Result<Option<BoxView<'a>>, ContainerError> {
        if self.remaining() == 0 {
            return Ok(None);
        }
        use liucast_blood::Mp4Box;
        match liucast_blood::mp4_box(&self.data[self.position..], true)
            .map_err(ContainerError::Blood)?
        {
            Mp4Box::Complete { kind, header, size } => {
                Ok(Some((kind, &self.take(size)?[header..])))
            }
            Mp4Box::ShortHeader => Err(ContainerError::Invalid("truncated fMP4 box header")),
            Mp4Box::InvalidSize => Err(ContainerError::Invalid("invalid fMP4 box size")),
            Mp4Box::ShortBody => Err(ContainerError::Invalid("truncated fMP4 box field")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_codec::{AudioParameters, FrameRate, VideoParameters};

    #[test]
    fn sample_entry_prefixes_match_the_original_bytes() {
        let child = b"\0\0\0\x08test";
        let mut video = vec![0; 86];
        video[..8].copy_from_slice(b"\0\0\0\x5eavc1");
        video[14..16].copy_from_slice(&1_u16.to_be_bytes());
        video[32..44].copy_from_slice(b"\xff\xff\0\x24\0\x48\0\0\0\x48\0\0");
        video[48..50].copy_from_slice(&1_u16.to_be_bytes());
        video[82..86].copy_from_slice(b"\0\x18\xff\xff");
        video.extend_from_slice(child);
        assert_eq!(
            video_sample_entry(b"avc1", 70_000, 36, child).unwrap(),
            video
        );

        let mut audio = vec![0; 36];
        audio[..8].copy_from_slice(b"\0\0\0\x2cmp4a");
        audio[14..16].copy_from_slice(&1_u16.to_be_bytes());
        audio[24..28].copy_from_slice(b"\0\x02\0\x10");
        audio[32..36].copy_from_slice(&(96_000_u32 << 16).to_be_bytes());
        audio.extend_from_slice(child);
        assert_eq!(
            audio_sample_entry(b"mp4a", 96_000, 2, child).unwrap(),
            audio
        );
    }

    #[test]
    fn init_track_shell_preserves_handler_names_and_sample_entries() {
        for config in [
            CodecConfig::video(VideoParameters::new(
                VideoCodec::H264,
                64,
                36,
                FrameRate::fps(30),
            ))
            .unwrap(),
            CodecConfig::audio(AudioParameters::new(AudioCodec::AacLc, 48_000, 2)).unwrap(),
        ] {
            let video = config.codec.is_video();
            let entry = sample_entry(&config).unwrap();
            let track = Fmp4Track::new(TrackSpec::new(9, config).named("Cámara")).unwrap();
            let init = build_init_segment(&[track]).unwrap();
            let mut movie = BoxCursor::new(&init);
            movie.next_box().unwrap().unwrap();
            let (_, moov) = movie.next_box().unwrap().unwrap();
            let mut moov = BoxCursor::new(moov);
            moov.next_box().unwrap().unwrap();
            let (_, trak) = moov.next_box().unwrap().unwrap();
            let mut trak = BoxCursor::new(trak);
            trak.next_box().unwrap().unwrap();
            let (_, mdia) = trak.next_box().unwrap().unwrap();
            assert!(trak.next_box().unwrap().is_none());
            let mut mdia = BoxCursor::new(mdia);
            mdia.next_box().unwrap().unwrap();
            let (kind, handler) = mdia.next_box().unwrap().unwrap();
            assert_eq!(&kind, b"hdlr");
            assert_eq!(&handler[8..12], if video { b"vide" } else { b"soun" });
            assert_eq!(&handler[24..], "Cámara\0".as_bytes());
            let (_, minf) = mdia.next_box().unwrap().unwrap();
            let mut minf = BoxCursor::new(minf);
            let (kind, media) = minf.next_box().unwrap().unwrap();
            assert_eq!(&kind, if video { b"vmhd" } else { b"smhd" });
            assert_eq!(media.len(), if video { 12 } else { 8 });
            assert_eq!(&minf.next_box().unwrap().unwrap().0, b"dinf");
            let (_, stbl) = minf.next_box().unwrap().unwrap();
            let mut stbl = BoxCursor::new(stbl);
            let (kind, stsd) = stbl.next_box().unwrap().unwrap();
            assert_eq!(&kind, b"stsd");
            assert_eq!(&stsd[8..], entry);
            for kind in [b"stts", b"stsc", b"stsz", b"stco"] {
                assert_eq!(&stbl.next_box().unwrap().unwrap().0, kind);
            }
            assert!(stbl.next_box().unwrap().is_none());
        }
    }

    #[test]
    fn fixed_init_boxes_match_the_original_wire_layout() {
        let config = CodecConfig::video(VideoParameters::new(
            VideoCodec::H264,
            64,
            36,
            FrameRate::fps(30),
        ))
        .unwrap();
        let track = Fmp4Track::new(TrackSpec::new(9, config)).unwrap();
        let duration = track.spec.sample_duration;
        let timescale = track.spec.timescale;
        let init = build_init_segment(&[track]).unwrap();
        assert_eq!(&init[..28], b"\0\0\0\x1cftypisom\0\0\x02\0isomiso6mp41");
        let words = |offset, expected: &[u32]| {
            let mut bytes = Vec::new();
            append_words(&mut bytes, expected);
            assert_eq!(&init[offset..offset + bytes.len()], bytes);
        };
        words(
            36,
            &[
                108, 0x6d766864, 0, 0, 0, 1000, 0, 65536, 0x01000000, 0, 0, 65536, 0, 0, 0, 65536,
                0, 0, 0, 0x40000000, 0, 0, 0, 0, 0, 0, 2,
            ],
        );
        words(
            152,
            &[
                92,
                0x746b6864,
                7,
                0,
                0,
                9,
                0,
                0,
                0,
                0,
                0,
                0,
                65536,
                0,
                0,
                0,
                65536,
                0,
                0,
                0,
                0x40000000,
                64 << 16,
                36 << 16,
            ],
        );
        words(252, &[32, 0x6d646864, 0, 0, 0, timescale, 0, 0x55c40000]);
        words(init.len() - 32, &[32, 0x74726578, 0, 9, 1, duration, 0, 0]);
    }

    #[test]
    fn fragment_run_keeps_decode_time_and_flag_precedence_across_batches() {
        let mut body = 65_u32.to_be_bytes().to_vec();
        body.extend_from_slice(&12_u32.to_be_bytes());
        for _ in 0..65 {
            body.extend_from_slice(&3_u32.to_be_bytes());
            body.extend_from_slice(&(-4_i32).to_be_bytes());
        }
        body.push(0xff); // Unused bytes after the declared samples are ignored.
        let mut samples = Vec::new();
        parse_traf(&full_box(b"trun", 1, 0x904, &body), &mut samples).unwrap();
        assert_eq!(samples.len(), 65);
        assert_eq!(samples[0].sample_flags, 12);
        assert_eq!(samples[64].sample_flags, 0);
        assert_eq!(samples[64].decode_time, 192);
        assert_eq!(samples[64].composition_offset, -4);
    }

    #[test]
    fn fragment_defaults_and_first_flags_survive_optional_prefix_fields() {
        let mut track = Vec::new();
        track.extend_from_slice(&7_u32.to_be_bytes());
        track.extend_from_slice(&123_u64.to_be_bytes());
        for word in [2_u32, 4, 0, 9] {
            track.extend_from_slice(&word.to_be_bytes());
        }
        let mut traf = full_box(b"tfhd", 0, 0x3b, &track);
        traf.extend_from_slice(&full_box(b"tfdt", 1, 0, &(u64::MAX - 1).to_be_bytes()));
        traf.extend_from_slice(&full_box(
            b"trun",
            0,
            5,
            &[0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 11],
        ));
        let mut samples = Vec::new();
        parse_traf(&traf, &mut samples).unwrap();
        assert_eq!(samples.len(), 2);
        assert_eq!(
            (
                samples[0].track_id,
                samples[0].duration,
                samples[0].size,
                samples[0].sample_flags
            ),
            (7, 4, 0, 11)
        );
        assert_eq!(
            (
                samples[0].decode_time,
                samples[1].decode_time,
                samples[1].sample_flags
            ),
            (u64::MAX - 1, u64::MAX, 9)
        );
        assert!(matches!(
            parse_traf(
                &full_box(b"trun", 0, 0, &16_385_u32.to_be_bytes()),
                &mut Vec::new()
            ),
            Err(ContainerError::Invalid(
                "trun default-only sample count exceeds limit"
            ))
        ));
    }

    #[test]
    fn outer_extended_and_open_ended_boxes_do_not_relax_nested_validation() {
        let mut bytes = b"\x00\x00\x00\x01ftyp".to_vec();
        bytes.extend_from_slice(&16_u64.to_be_bytes());
        bytes.extend_from_slice(b"\x00\x00\x00\x00moov");
        let summary = parse_fmp4(&bytes).unwrap();
        assert!(summary.has_ftyp && summary.has_moov && !summary.truncated);
        let summary = parse_fmp4(&bytes[..15]).unwrap();
        assert!(summary.truncated && !summary.has_ftyp);
        assert!(matches!(
            parse_fmp4(b"\x00\x00\x00\x10moof\x00\x00\x00\x00traf"),
            Err(ContainerError::Invalid("invalid fMP4 box size"))
        ));
        assert!(matches!(
            parse_fmp4(b"\x00\x00\x00\x10moof\x00\x00\x00\x09traf"),
            Err(ContainerError::Invalid("truncated fMP4 box field"))
        ));
    }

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
