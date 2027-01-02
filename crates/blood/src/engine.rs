use super::{global_runtime, BloodError, BloodRuntime, BLOOD_THREAD};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DagOrderError {
    Bounds,
    Cycle,
    Ports,
    Runtime(BloodError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FragmentLanguage {
    Wgsl,
    Glsl,
    LiuCast,
}

pub struct EbmlHeader {
    pub id: u32,
    pub size: u64,
    pub unknown_size: bool,
}

pub struct EbmlBlock {
    pub track_id: u64,
    pub timestamp_ms: u64,
    pub keyframe: bool,
    pub payload_offset: usize,
}

pub enum EbmlTrackMedia {
    Video {
        width: u32,
        height: u32,
        rgba: bool,
    },
    Audio {
        sample_rate: u32,
        channels: u16,
        pcm_s16le: bool,
    },
}

pub fn ebml_track_media(media: EbmlTrackMedia, prefix: &mut [u8; 46]) -> Result<usize, BloodError> {
    let (input, expected_len) = match media {
        EbmlTrackMedia::Video {
            width,
            height,
            rgba,
        } => (
            [19, u32::from(rgba), width, height, 0],
            if rgba { 44 } else { 25 },
        ),
        EbmlTrackMedia::Audio {
            sample_rate,
            channels,
            pcm_s16le,
        } => {
            let rate = f64::from(sample_rate).to_bits();
            (
                [
                    19,
                    2 + u32::from(pcm_s16le),
                    rate as u32,
                    (rate >> 32) as u32,
                    u32::from(channels),
                ],
                if pcm_s16le { 21 } else { 16 },
            )
        }
    };
    let mut output = [0; 48];
    global_runtime()?.dag(&input, &mut output)?;
    if output[1] != expected_len {
        return Err(BloodError::BloodStatus(-1));
    }
    ebml_copy_prefix(19, 2, &output, prefix)
}

pub fn ebml_document_prefix() -> Result<[u8; 94], BloodError> {
    let mut output = [0; 96];
    global_runtime()?.dag(&[18], &mut output)?;
    let mut prefix = [0; 94];
    ebml_copy_prefix(18, 94, &output, &mut prefix)?;
    Ok(prefix)
}

pub fn ebml_streaming_header() -> Result<[u8; 131], BloodError> {
    let mut output = [0; 133];
    global_runtime()?.dag(&[20], &mut output)?;
    let mut header = [0; 131];
    ebml_copy_prefix(20, 131, &output, &mut header)?;
    Ok(header)
}

pub fn ebml_append_track_entry(
    output: &mut Vec<u8>,
    id: u64,
    audio: bool,
    name: &str,
    codec: &str,
    private: &[u8],
    media: &[u8],
) -> Result<(), BloodError> {
    let words = |len: usize| [len as u32, ((len as u64) >> 32) as u32];
    let [nl, nh] = words(name.len());
    let [cl, ch] = words(codec.len());
    let [pl, ph] = words(private.len());
    let media_len = u32::try_from(media.len()).map_err(|_| BloodError::BloodStatus(2))?;
    let input = [
        21,
        id as u32,
        (id >> 32) as u32,
        1 + u32::from(audio),
        nl,
        nh,
        cl,
        ch,
        pl,
        ph,
        media_len,
    ];
    let mut reply = [0; 69];
    global_runtime()?.dag(&input, &mut reply)?;
    let [version, a, b, c] = reply[..4] else {
        unreachable!()
    };
    let (a, b, c) = (a as usize, b as usize, c as usize);
    if version != 21
        || !(32..=46).contains(&a)
        || !(2..=9).contains(&b.saturating_sub(a))
        || c > 65
        || (private.is_empty() && c != b)
        || (!private.is_empty() && !(3..=10).contains(&c.saturating_sub(b)))
        || reply[4..4 + c].iter().any(|&byte| byte > 255)
    {
        return Err(BloodError::BloodStatus(-1));
    }
    let prefix = &reply[4..4 + c];
    for (words, payload) in [
        (&prefix[..a], name.as_bytes()),
        (&prefix[a..b], codec.as_bytes()),
        (&prefix[b..], private),
    ] {
        output.extend(words.iter().map(|&byte| byte as u8));
        output.extend_from_slice(payload);
    }
    output.extend_from_slice(media);
    Ok(())
}

pub fn ebml_cluster_prefix(
    payload_len: usize,
    track: u64,
    timestamp: u64,
    keyframe: bool,
    prefix: &mut [u8; 42],
) -> Result<usize, BloodError> {
    let payload = payload_len as u64;
    let input = [
        16,
        payload as u32,
        (payload >> 32) as u32,
        track as u32,
        (track >> 32) as u32,
        timestamp as u32,
        (timestamp >> 32) as u32,
        u32::from(keyframe),
    ];
    let mut output = [0; 44];
    global_runtime()?.dag(&input, &mut output)?;
    ebml_copy_prefix(16, 21, &output, prefix)
}

pub fn ebml_element_prefix(
    id: u32,
    size: Option<u64>,
    prefix: &mut [u8; 12],
) -> Result<usize, BloodError> {
    let value = size.unwrap_or(0);
    let input = [
        17,
        id,
        value as u32,
        (value >> 32) as u32,
        u32::from(size.is_none()),
    ];
    let mut output = [0; 14];
    global_runtime()?.dag(&input, &mut output)?;
    ebml_copy_prefix(17, 2, &output, prefix)
}

fn ebml_copy_prefix(
    version: u32,
    min: usize,
    output: &[u32],
    prefix: &mut [u8],
) -> Result<usize, BloodError> {
    let len = output[1] as usize;
    let Some(bytes) = output[2..].get(..len) else {
        return Err(BloodError::BloodStatus(-1));
    };
    if output[0] != version
        || !(min..=prefix.len()).contains(&len)
        || bytes.iter().any(|&byte| byte > 255)
    {
        return Err(BloodError::BloodStatus(-1));
    }
    for (byte, &word) in prefix.iter_mut().zip(bytes) {
        *byte = word as u8;
    }
    Ok(len)
}

pub fn ebml_block(prefix: &[u8], cluster_timecode: u64) -> Result<Option<EbmlBlock>, BloodError> {
    let len = prefix.len().min(11);
    let mut input = [0; 14];
    input[..3].copy_from_slice(&[15, cluster_timecode as u32, (cluster_timecode >> 32) as u32]);
    for (word, &byte) in input[3..].iter_mut().zip(&prefix[..len]) {
        *word = u32::from(byte);
    }
    let mut output = [0; 7];
    match global_runtime()?.dag(&input[..len + 3], &mut output) {
        Ok(()) => {}
        Err(BloodError::BloodStatus(14)) => return Ok(None),
        Err(error) => return Err(error),
    }
    let [15, offset, track_lo, track_hi, pts_lo, pts_hi, keyframe] = output else {
        return Err(BloodError::BloodStatus(-1));
    };
    let payload_offset = offset as usize;
    if !(4..=len).contains(&payload_offset) || keyframe > 1 || track_hi >= 1 << 24 {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok(Some(EbmlBlock {
        track_id: u64::from(track_lo) | (u64::from(track_hi) << 32),
        timestamp_ms: u64::from(pts_lo) | (u64::from(pts_hi) << 32),
        keyframe: keyframe == 1,
        payload_offset,
    }))
}

pub fn ebml_header(prefix: &[u8]) -> Result<Option<(EbmlHeader, usize)>, BloodError> {
    ebml_decode(prefix, false)
}

/// None denotes an EBML integer wider than eight bytes.
pub fn ebml_uint(bytes: &[u8]) -> Result<Option<u64>, BloodError> {
    match ebml_scalar(bytes, false) {
        Ok(value) => Ok(Some(value)),
        Err(BloodError::BloodStatus(26)) => Ok(None),
        Err(error) => Err(error),
    }
}

pub enum EbmlTrackKind {
    Video,
    Audio,
}

pub fn ebml_track_kind(bytes: &[u8]) -> Result<EbmlTrackKind, BloodError> {
    match ebml_scalar(bytes, true)? {
        1 => Ok(EbmlTrackKind::Video),
        2 => Ok(EbmlTrackKind::Audio),
        _ => Err(BloodError::BloodStatus(-1)),
    }
}

fn ebml_scalar(bytes: &[u8], track_kind: bool) -> Result<u64, BloodError> {
    let len = bytes.len().min(9);
    let mut input = [0; 11];
    input[..2].copy_from_slice(&[24, u32::from(track_kind)]);
    for (word, &byte) in input[2..].iter_mut().zip(bytes) {
        *word = u32::from(byte);
    }
    let mut output = [0; 3];
    global_runtime()?.dag(&input[..len + 2], &mut output)?;
    let [24, lo, hi] = output else {
        return Err(BloodError::BloodStatus(-1));
    };
    let value = u64::from(lo) | (u64::from(hi) << 32);
    if len > 8 || (len < 8 && value >= 1 << (8 * len)) {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok(value)
}

pub struct EbmlElement {
    pub id: u32,
    pub header_len: usize,
    pub payload_len: usize,
    pub complete: bool,
}

pub fn ebml_read_element(bytes: &[u8]) -> Result<Option<EbmlElement>, BloodError> {
    let len = bytes.len().min(12);
    let remaining = bytes.len() as u64;
    let mut input = [0; 15];
    input[..3].copy_from_slice(&[22, remaining as u32, (remaining >> 32) as u32]);
    for (word, &byte) in input[3..].iter_mut().zip(&bytes[..len]) {
        *word = u32::from(byte);
    }
    let mut output = [0; 6];
    match global_runtime()?.dag(&input[..len + 3], &mut output) {
        Ok(()) => {}
        Err(BloodError::BloodStatus(14)) => return Ok(None),
        Err(error) => return Err(error),
    }
    let [22, header, id, lo, hi, complete] = output else {
        return Err(BloodError::BloodStatus(-1));
    };
    let header_len = header as usize;
    let payload = u64::from(lo) | (u64::from(hi) << 32);
    if !(2..=len).contains(&header_len) || id == 0 || complete > 1 {
        return Err(BloodError::BloodStatus(-1));
    }
    let available = remaining - u64::from(header);
    if payload > available || (complete == 0 && payload != available) {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok(Some(EbmlElement {
        id,
        header_len,
        payload_len: payload as usize,
        complete: complete == 1,
    }))
}

pub enum Mp4Box {
    Complete {
        kind: [u8; 4],
        header: usize,
        size: usize,
    },
    ShortHeader,
    InvalidSize,
    ShortBody,
}

pub fn mp4_box(bytes: &[u8], nested: bool) -> Result<Mp4Box, BloodError> {
    let remaining = bytes.len() as u64;
    let len = bytes.len().min(16);
    let mut input = [0; 20];
    input[..4].copy_from_slice(&[
        25,
        u32::from(nested),
        remaining as u32,
        (remaining >> 32) as u32,
    ]);
    for (word, &byte) in input[4..].iter_mut().zip(bytes) {
        *word = u32::from(byte);
    }
    let mut reply = [0; 5];
    match global_runtime()?.dag(&input[..4 + len], &mut reply) {
        Ok(()) => {}
        Err(BloodError::BloodStatus(28)) => return Ok(Mp4Box::ShortHeader),
        Err(BloodError::BloodStatus(29)) => return Ok(Mp4Box::InvalidSize),
        Err(BloodError::BloodStatus(30)) => return Ok(Mp4Box::ShortBody),
        Err(error) => return Err(error),
    }
    let [25, header, kind, lo, hi] = reply else {
        return Err(BloodError::BloodStatus(-1));
    };
    let size = u64::from(lo) | (u64::from(hi) << 32);
    if (header != 8 && (nested || header != 16)) || !(u64::from(header)..=remaining).contains(&size)
    {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok(Mp4Box::Complete {
        kind: kind.to_be_bytes(),
        header: header as usize,
        size: size as usize,
    })
}

#[derive(Clone, Copy)]
#[repr(u32)]
pub enum Mp4FragmentBox {
    Sequence,
    Track,
    DecodeTime,
    Run,
}

pub enum Mp4FragmentFields {
    Sequence(u32),
    Track {
        id: u32,
        defaults: [Option<u32>; 3],
    },
    DecodeTime(u64),
    Run {
        count: usize,
        fields: u32,
        first_flags: Option<u32>,
        header: usize,
    },
}

pub fn mp4_fragment_fields(
    kind: Mp4FragmentBox,
    bytes: &[u8],
) -> Result<Mp4FragmentFields, BloodError> {
    let size = bytes.len() as u64;
    let len = bytes.len().min(32);
    let mut input = [0; 36];
    input[..4].copy_from_slice(&[26, kind as u32, size as u32, (size >> 32) as u32]);
    for (word, &byte) in input[4..].iter_mut().zip(bytes) {
        *word = u32::from(byte);
    }
    let mut reply = [0; 8];
    global_runtime()?.dag(&input[..4 + len], &mut reply)?;
    let [26, mode, a, b, c, d, e, 0] = reply else {
        return Err(BloodError::BloodStatus(-1));
    };
    if mode != kind as u32 || len < 8 {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok(match kind {
        Mp4FragmentBox::Sequence => Mp4FragmentFields::Sequence(a),
        Mp4FragmentBox::Track => Mp4FragmentFields::Track {
            id: a,
            defaults: [
                (b & 8 != 0).then_some(c),
                (b & 16 != 0).then_some(d),
                (b & 32 != 0).then_some(e),
            ],
        },
        Mp4FragmentBox::DecodeTime => {
            Mp4FragmentFields::DecodeTime(u64::from(a) | (u64::from(b) << 32))
        }
        Mp4FragmentBox::Run => {
            let header = c as usize;
            let count = a as usize;
            let stride = 4 * (b & 0xf00).count_ones() as usize;
            if !(8..=16).contains(&header)
                || header > len
                || (stride == 0 && count > 16_384)
                || (stride != 0 && count > (bytes.len() - header) / stride)
            {
                return Err(BloodError::BloodStatus(-1));
            }
            Mp4FragmentFields::Run {
                count,
                fields: b,
                first_flags: (b & 4 != 0).then_some(d),
                header,
            }
        }
    })
}

pub struct Mp4Sample {
    pub decode_time: u64,
    pub duration: u32,
    pub size: u32,
    pub flags: u32,
    pub composition_offset: i32,
}

pub fn mp4_run_samples(
    bytes: &[u8],
    count: usize,
    fields: u32,
    mut time: u64,
    defaults: [u32; 3],
    mut first_flags: Option<u32>,
    mut emit: impl FnMut(Mp4Sample),
) -> Result<(), BloodError> {
    const BATCH: usize = 64;
    let stride = 4 * (fields & 0xf00).count_ones() as usize;
    if count
        .checked_mul(stride)
        .is_none_or(|needed| needed > bytes.len())
        || (stride == 0 && count > 16_384)
    {
        return Err(BloodError::BloodStatus(2));
    }
    let mut input = [0; 10 + BATCH * 16];
    let mut reply = [0; 3 + BATCH * 6];
    for start in (0..count).step_by(BATCH) {
        let len = (count - start).min(BATCH);
        let [duration, size, flags] = defaults;
        input[..10].copy_from_slice(&[
            27,
            fields,
            len as u32,
            time as u32,
            (time >> 32) as u32,
            duration,
            size,
            flags,
            u32::from(first_flags.is_some()),
            first_flags.take().unwrap_or(0),
        ]);
        let data = &bytes[start * stride..(start + len) * stride];
        for (word, &byte) in input[10..].iter_mut().zip(data) {
            *word = u32::from(byte);
        }
        global_runtime()?.dag(&input[..10 + data.len()], &mut reply[..3 + 6 * len])?;
        if reply[0] != 27 {
            return Err(BloodError::BloodStatus(-1));
        }
        time = u64::from(reply[1]) | (u64::from(reply[2]) << 32);
        for &[lo, hi, duration, size, flags, offset] in reply[3..3 + 6 * len].as_chunks::<6>().0 {
            emit(Mp4Sample {
                decode_time: u64::from(lo) | (u64::from(hi) << 32),
                duration,
                size,
                flags,
                composition_offset: offset as i32,
            });
        }
    }
    Ok(())
}

pub fn mp4_sample_entry(
    video: bool,
    kind: [u8; 4],
    dimensions: [u32; 2],
    child: &[u8],
) -> Result<Vec<u8>, BloodError> {
    let child_len = u32::try_from(child.len()).map_err(|_| BloodError::BloodStatus(33))?;
    let kind = u32::from_be_bytes(kind);
    let mut reply = [0; 24];
    global_runtime()?.dag(
        &[
            30,
            u32::from(video),
            kind,
            dimensions[0],
            dimensions[1],
            child_len,
        ],
        &mut reply,
    )?;
    let prefix = if video { 86 } else { 36 };
    if reply[0..2] != [30, prefix]
        || reply[3] != kind
        || prefix.checked_add(child_len) != Some(reply[2])
    {
        return Err(BloodError::BloodStatus(-1));
    }
    let mut output = Vec::with_capacity(reply[2] as usize);
    output.extend(
        reply[2..]
            .iter()
            .flat_map(|word| word.to_be_bytes())
            .take(prefix as usize),
    );
    output.extend_from_slice(child);
    Ok(output)
}

pub fn mp4_movie_init(next_track: u32) -> Result<([u32; 7], [u32; 27]), BloodError> {
    let mut reply = [0; 35];
    global_runtime()?.dag(&[28, next_track], &mut reply)?;
    if reply[0] != 28 || reply[1..3] != [28, 0x66747970] || reply[8..10] != [108, 0x6d766864] {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok((
        std::array::from_fn(|i| reply[1 + i]),
        std::array::from_fn(|i| reply[8 + i]),
    ))
}

pub struct Mp4TrackInit {
    pub tkhd: [u32; 23],
    pub mdhd: [u32; 8],
    pub trex: [u32; 8],
    pub trak: [u32; 2],
    pub mdia_and_handler: [u32; 10],
    pub media_prefix: [u32; 22],
    pub sample_suffix: [u32; 17],
}

pub fn mp4_track_init(
    id: u32,
    dimensions: [u32; 2],
    timescale: u32,
    duration: u32,
    video: bool,
    lengths: [u32; 2],
) -> Result<Mp4TrackInit, BloodError> {
    let mut reply = [0; 91];
    global_runtime()?.dag(
        &[
            29,
            id,
            dimensions[0],
            dimensions[1],
            timescale,
            duration,
            u32::from(video),
            lengths[0],
            lengths[1],
        ],
        &mut reply,
    )?;
    if reply[0] != 29
        || reply[1..3] != [92, 0x746b6864]
        || reply[24..26] != [32, 0x6d646864]
        || reply[32..34] != [32, 0x74726578]
        || reply[41] != 0x7472616b
        || reply[43] != 0x6d646961
        || reply[45] != 0x68646c72
        || reply[54] != if video { 20 } else { 16 }
    {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok(Mp4TrackInit {
        tkhd: std::array::from_fn(|i| reply[1 + i]),
        mdhd: std::array::from_fn(|i| reply[24 + i]),
        trex: std::array::from_fn(|i| reply[32 + i]),
        trak: [reply[40], reply[41]],
        mdia_and_handler: std::array::from_fn(|i| reply[42 + i]),
        media_prefix: std::array::from_fn(|i| reply[52 + i]),
        sample_suffix: std::array::from_fn(|i| reply[74 + i]),
    })
}

pub fn ebml_track(prefix: &[u8]) -> Result<Option<(u64, usize)>, BloodError> {
    ebml_decode(prefix, true).map(|reply| reply.map(|(track, len)| (track.size, len)))
}

fn ebml_decode(prefix: &[u8], track: bool) -> Result<Option<(EbmlHeader, usize)>, BloodError> {
    let len = prefix.len().min(if track { 8 } else { 12 });
    let mut input = [0; 14];
    input[..2].copy_from_slice(&[14, u32::from(track)]);
    for (word, &byte) in input[2..].iter_mut().zip(&prefix[..len]) {
        *word = u32::from(byte);
    }
    let mut output = [0; 6];
    match global_runtime()?.dag(&input[..len + 2], &mut output) {
        Ok(()) => {}
        Err(BloodError::BloodStatus(14)) => return Ok(None),
        Err(error) => return Err(error),
    }
    let [14, width, id, low, high, unknown] = output else {
        return Err(BloodError::BloodStatus(-1));
    };
    if width as usize > len
        || unknown > 1
        || (track && (width == 0 || id != 0 || unknown != 0))
        || (!track && (width < 2 || id == 0))
    {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok(Some((
        EbmlHeader {
            id,
            size: (u64::from(high) << 32) | u64::from(low),
            unknown_size: unknown == 1,
        },
        width as usize,
    )))
}

/// Export-time selection. Only timestamps and packet classes cross the ABI.
pub fn replay_start(
    packets: impl ExactSizeIterator<Item = (u64, bool, bool)>,
    window_ms: u64,
    align: bool,
) -> Result<Option<usize>, BloodError> {
    let count = packets.len();
    if count == 0 || count > u32::MAX as usize {
        return Err(BloodError::BloodStatus(2));
    }
    let words = count
        .checked_mul(3)
        .and_then(|words| words.checked_add(4))
        .ok_or(BloodError::BloodStatus(2))?;
    let mut input = Vec::new();
    input
        .try_reserve_exact(words)
        .map_err(|error| BloodError::Unavailable(format!("replay metadata: {error}")))?;
    input.extend([
        7,
        u32::from(align),
        window_ms as u32,
        (window_ms >> 32) as u32,
    ]);
    for (pts, video, keyframe) in packets {
        let class = if video { 1 + u32::from(keyframe) } else { 0 };
        input.extend([pts as u32, (pts >> 32) as u32, class]);
    }
    let mut output = [0; 2];
    match global_runtime()?.dag(&input, &mut output) {
        Ok(()) if output[0] == 7 && (output[1] as usize) < count => Ok(Some(output[1] as usize)),
        Ok(()) => Err(BloodError::BloodStatus(-1)),
        Err(BloodError::BloodStatus(7)) => Ok(None),
        Err(error) => Err(error),
    }
}

pub enum WidgetMetric {
    Goal { value: u32, target: u32 },
    Alert { elapsed_ms: u32, ttl_ms: u32 },
}

#[derive(Clone, Copy)]
pub enum WidgetEventTarget {
    Chat,
    Alert,
    Goal(u64),
    Label(u64),
}

impl WidgetEventTarget {
    fn wire(self) -> [u32; 3] {
        let (kind, node) = match self {
            Self::Chat => (0, 0),
            Self::Alert => (1, 0),
            Self::Goal(node) => (2, node),
            Self::Label(node) => (3, node),
        };
        [kind, node as u32, (node >> 32) as u32]
    }
}

/// Selects events to apply in batch order, without transferring their payloads.
pub fn widget_events(
    cursor: u64,
    bindings: impl ExactSizeIterator<Item = WidgetEventTarget>,
    events: impl ExactSizeIterator<Item = (u64, WidgetEventTarget)>,
) -> Result<Vec<bool>, BloodError> {
    let count = events.len();
    let binding_count = bindings.len();
    if count > 256 || binding_count > 16 {
        return Err(BloodError::BloodStatus(2));
    }
    let mut input = Vec::with_capacity(4 + binding_count * 3 + count * 5);
    input.extend([
        8,
        cursor as u32,
        (cursor >> 32) as u32,
        binding_count as u32,
    ]);
    for binding in bindings {
        input.extend(binding.wire());
    }
    for (sequence, target) in events {
        input.extend([sequence as u32, (sequence >> 32) as u32]);
        input.extend(target.wire());
    }
    let mut output = vec![0; 1 + count];
    global_runtime()?.dag(&input, &mut output)?;
    if output[0] != 8 || output[1..].iter().any(|&flag| flag > 1) {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok(output.into_iter().skip(1).map(|flag| flag == 1).collect())
}

pub const WIDGET_PROFILE_LIMIT: usize = 16;

#[derive(Clone, Copy, Debug)]
pub struct WidgetProfileNode {
    pub id: u64,
    pub kind: u32,
    pub target: Option<u32>,
    pub ttl_ms: Option<u32>,
}

/// Validates widget bindings and returns original slots in ascending node ID order.
pub fn widget_profile_order(nodes: &[WidgetProfileNode]) -> Result<Vec<usize>, BloodError> {
    if nodes.len() > WIDGET_PROFILE_LIMIT {
        return Err(BloodError::BloodStatus(2));
    }
    let mut request = [0; 2 + 6 * WIDGET_PROFILE_LIMIT];
    request[..2].copy_from_slice(&[23, nodes.len() as u32]);
    for (words, node) in request[2..].as_chunks_mut::<6>().0.iter_mut().zip(nodes) {
        let fields = u32::from(node.ttl_ms.is_some()) | (u32::from(node.target.is_some()) << 1);
        words.copy_from_slice(&[
            node.id as u32,
            (node.id >> 32) as u32,
            node.kind,
            fields,
            node.target.unwrap_or(0),
            node.ttl_ms.unwrap_or(0),
        ]);
    }
    let mut reply = [0; WIDGET_PROFILE_LIMIT + 2];
    global_runtime()?.dag(
        &request[..2 + 6 * nodes.len()],
        &mut reply[..2 + nodes.len()],
    )?;
    if reply[..2] != [23, nodes.len() as u32] {
        return Err(BloodError::BloodStatus(-1));
    }
    let mut order = Vec::with_capacity(nodes.len());
    let mut previous = 0;
    for &slot in &reply[2..2 + nodes.len()] {
        let slot = slot as usize;
        let Some(&WidgetProfileNode { id, .. }) = nodes.get(slot) else {
            return Err(BloodError::BloodStatus(-1));
        };
        if id <= previous {
            return Err(BloodError::BloodStatus(-1));
        }
        previous = id;
        order.push(slot);
    }
    Ok(order)
}

/// Selects the widget dependencies of an output, without transferring node IDs or payloads.
pub fn widget_branch(root: u32, inputs: &[[Option<u32>; 2]]) -> Result<Vec<bool>, BloodError> {
    let root_index = root as usize;
    if root_index >= inputs.len() || inputs.len() > u32::MAX as usize {
        return Err(BloodError::BloodStatus(2));
    }
    let words = inputs
        .len()
        .checked_mul(2)
        .and_then(|n| n.checked_add(2))
        .ok_or(BloodError::BloodStatus(2))?;
    let mut request = Vec::with_capacity(words);
    request.extend([13, root]);
    for ports in inputs {
        if ports.contains(&Some(u32::MAX)) {
            return Err(BloodError::BloodStatus(2));
        }
        request.extend(ports.map(|port| port.unwrap_or(u32::MAX)));
    }
    let mut output = vec![0; 1 + inputs.len()];
    global_runtime()?.dag(&request, &mut output)?;
    let selected = &output[1..];
    if output[0] != 13
        || selected[root_index] != 1
        || selected[..=root_index].iter().any(|&flag| flag > 1)
        || selected[root_index + 1..].iter().any(|&flag| flag != 0)
    {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok(output.into_iter().skip(1).map(|flag| flag == 1).collect())
}

pub fn widget_theme(fields: [&str; 3]) -> Result<[[u8; 3]; 3], BloodError> {
    let mut input = [0; 22];
    input[0] = 12;
    for (slot, field) in input[1..].as_chunks_mut::<7>().0.iter_mut().zip(fields) {
        if field.len() == 7 {
            for (word, byte) in slot.iter_mut().zip(field.bytes()) {
                *word = u32::from(byte);
            }
        }
    }
    let mut output = [0; 4];
    global_runtime()?.dag(&input, &mut output)?;
    let [12, foreground, background, accent] = output else {
        return Err(BloodError::BloodStatus(-1));
    };
    if (foreground | background | accent) > 0xffffff {
        return Err(BloodError::BloodStatus(-1));
    }
    Ok([foreground, background, accent].map(|color| {
        let [_, r, g, b] = color.to_be_bytes();
        [r, g, b]
    }))
}

pub fn widget_raster(
    width: u32,
    colors: [u32; 3],
    progress: Option<u8>,
    lines: &[Vec<[u8; 7]>],
) -> Result<(usize, Vec<u32>), BloodError> {
    if !(32..=512).contains(&width) || lines.len() > 5 || progress.is_some_and(|value| value > 100)
    {
        return Err(BloodError::BloodStatus(2));
    }
    let mut input = vec![
        11,
        width,
        colors[0],
        colors[1],
        colors[2],
        u32::from(progress.unwrap_or(101)),
        lines.len() as u32,
    ];
    for line in lines {
        let count = line.len().min(((width - 10) / 12) as usize);
        input.push(count as u32);
        for rows in &line[..count] {
            let packed = rows.iter().enumerate().fold(0_u64, |bits, (row, &value)| {
                bits | (u64::from(value & 31) << (row * 5))
            });
            input.extend([packed as u32, (packed >> 32) as u32]);
        }
    }
    let height = 12 + lines.len() * 18 + 8 * usize::from(progress.is_some());
    let mut output = vec![0; 2 + width as usize * height];
    global_runtime()?.dag(&input, &mut output)?;
    if output[..2] != [11, height as u32] {
        return Err(BloodError::BloodStatus(-1));
    }
    output.drain(..2);
    Ok((height, output))
}

pub fn widget_metrics(metrics: &[WidgetMetric]) -> Result<Vec<u8>, BloodError> {
    if metrics.is_empty() {
        return Ok(Vec::new());
    }
    if metrics.len() > 16 {
        return Err(BloodError::BloodStatus(2));
    }
    let mut input = Vec::with_capacity(1 + metrics.len() * 3);
    input.push(6);
    for metric in metrics {
        input.extend(match *metric {
            WidgetMetric::Goal { value, target } => [0, value, target],
            WidgetMetric::Alert { elapsed_ms, ttl_ms } => [1, elapsed_ms, ttl_ms],
        });
    }
    let mut output = vec![0; 1 + metrics.len()];
    global_runtime()?.dag(&input, &mut output)?;
    if output[0] != 6 {
        return Err(BloodError::BloodStatus(-1));
    }
    metrics
        .iter()
        .zip(&output[1..])
        .map(|(metric, &value)| {
            let max = if matches!(metric, WidgetMetric::Goal { .. }) {
                100
            } else {
                255
            };
            if value <= max {
                Ok(value as u8)
            } else {
                Err(BloodError::BloodStatus(-1))
            }
        })
        .collect()
}

pub fn compile_fragment(language: FragmentLanguage, source: &str) -> Result<Vec<u32>, BloodError> {
    if source.len() > 256 {
        return Err(BloodError::BloodStatus(2));
    }
    let mut input = Vec::with_capacity(2 + source.len());
    input.extend([
        5,
        match language {
            FragmentLanguage::Wgsl => 0,
            FragmentLanguage::Glsl => 1,
            FragmentLanguage::LiuCast => 2,
        },
    ]);
    if language == FragmentLanguage::LiuCast {
        // Preserve the DSL's Unicode whitespace without accepting it in WGSL/GLSL.
        input.extend(
            source
                .chars()
                .map(|c| if c.is_whitespace() { 32 } else { u32::from(c) }),
        );
        let mut output = [0; 10];
        global_runtime()?.dag(&input, &mut output)?;
        let count = output[1] as usize;
        if output[0] != 5 || !(1..=8).contains(&count) {
            return Err(BloodError::BloodStatus(-1));
        }
        let ops = &output[2..2 + count];
        if ops.iter().any(|op| !matches!(op, 0 | 1 | 256..=511)) {
            return Err(BloodError::BloodStatus(-1));
        }
        return Ok(ops.to_vec());
    }
    input.extend(source.bytes().map(u32::from));
    let mut output = [0; 2];
    global_runtime()?.dag(&input, &mut output)?;
    match output {
        [5, 0] => Ok(Vec::new()),
        [5, 1] => Ok(vec![2]),
        [5, 2] => Ok(vec![0]),
        _ => Err(BloodError::BloodStatus(-1)),
    }
}

pub fn shade_rgba(ops: &[u32], pixels: &mut [[u8; 4]]) -> Result<(), BloodError> {
    if ops.len() > 8 || pixels.len() > 65536 {
        return Err(BloodError::BloodStatus(2));
    }
    let mut input = Vec::with_capacity(2 + ops.len() + pixels.len());
    input.extend([3, ops.len() as u32]);
    input.extend_from_slice(ops);
    input.extend(pixels.iter().map(|pixel| u32::from_be_bytes(*pixel)));
    rgba_call(3, &input, pixels)
}

pub fn mask_rgba(
    planes: usize,
    pixels: &mut [[u8; 4]],
    coverage: impl Fn(usize, usize) -> u8,
) -> Result<(), BloodError> {
    if planes > 16 || pixels.len() > 65536 {
        return Err(BloodError::BloodStatus(2));
    }
    let mut input = Vec::with_capacity(3 + pixels.len() * (planes + 1));
    input.extend([4, pixels.len() as u32, planes as u32]);
    input.extend(pixels.iter().map(|pixel| u32::from_be_bytes(*pixel)));
    for plane in 0..planes {
        input.extend((0..pixels.len()).map(|index| u32::from(coverage(plane, index))));
    }
    rgba_call(4, &input, pixels)
}

fn rgba_call(version: u32, input: &[u32], pixels: &mut [[u8; 4]]) -> Result<(), BloodError> {
    let mut output = vec![0; pixels.len() + 1];
    global_runtime()?.dag(input, &mut output)?;
    if output[0] != version {
        return Err(BloodError::BloodStatus(-1));
    }
    for (pixel, value) in pixels.iter_mut().zip(&output[1..]) {
        *pixel = value.to_be_bytes();
    }
    Ok(())
}

/// Control-plane ABI. Edges address dense indices, not media buffers or handles.
pub fn dag_order(nodes: usize, edges: &[(u32, u32)]) -> Result<Vec<u32>, DagOrderError> {
    if nodes > 4096 || edges.len() > 65536 {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(2 + edges.len() * 2);
    input.extend([1, nodes as u32]);
    for &(from, to) in edges {
        input.extend([from, to]);
    }
    checked_order(nodes, &input, edges.iter().copied())
}

/// Returns topological order and reachability from explicit sources, indexed by node.
pub fn dag_reachability(
    sources: &[bool],
    edges: &[(u32, u32)],
) -> Result<(Vec<u32>, Vec<bool>), DagOrderError> {
    marked_topology(10, sources, edges)
}

/// Returns the union of forward and reverse reachability from solo seeds.
pub fn dag_reaches(
    nodes: usize,
    start: u32,
    target: u32,
    edges: &[(u32, u32)],
) -> Result<bool, DagOrderError> {
    if nodes > 4096 || edges.len() > 65536 {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(4 + edges.len() * 2);
    input.extend([39, nodes as u32, start, target]);
    for &(from, to) in edges {
        input.extend([from, to]);
    }
    let mut reply = [0; 2];
    dag_call(&input, &mut reply)?;
    match reply {
        [39, mark @ 0..=1] => Ok(mark == 1),
        _ => Err(invalid_dag_reply()),
    }
}

pub fn dag_solo_scope(seeds: &[bool], edges: &[(u32, u32)]) -> Result<Vec<bool>, DagOrderError> {
    marked_topology(33, seeds, edges).map(|(_, scope)| scope)
}

fn marked_topology(
    version: u32,
    sources: &[bool],
    edges: &[(u32, u32)],
) -> Result<(Vec<u32>, Vec<bool>), DagOrderError> {
    if sources.len() > 4096 || edges.len() > 65536 {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(2 + sources.len() + edges.len() * 2);
    input.extend([version, sources.len() as u32]);
    input.extend(sources.iter().map(|&source| u32::from(source)));
    for &(from, to) in edges {
        input.extend([from, to]);
    }
    let mut output = vec![0; 1 + sources.len() * 2];
    dag_call(&input, &mut output)?;
    let (order, reached) = output[1..].split_at(sources.len());
    if output[0] != version
        || reached
            .iter()
            .zip(sources)
            .any(|(&flag, &source)| flag > 1 || (source && flag == 0))
    {
        return Err(invalid_dag_reply());
    }
    check_dag_edges(&dag_positions(order)?, edges.iter().copied())?;
    Ok((
        order.to_vec(),
        reached.iter().map(|&flag| flag == 1).collect(),
    ))
}

/// Each bit in a slot's mask marks membership in the corresponding target's branch.
pub fn dag_branch_masks(
    nodes: usize,
    targets: &[u32],
    edges: &[(u32, u32)],
) -> Result<Vec<u32>, DagOrderError> {
    if nodes > 4096 || targets.is_empty() || targets.len() > 32 || edges.len() > 65536 {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(3 + targets.len() + edges.len() * 2);
    input.extend([34, nodes as u32, targets.len() as u32]);
    input.extend_from_slice(targets);
    for &(from, to) in edges {
        input.extend([from, to]);
    }
    let mut output = vec![0; nodes + 1];
    dag_call(&input, &mut output)?;
    let allowed = u32::MAX >> (32 - targets.len());
    if output[0] != 34
        || output[1..].iter().any(|mask| mask & !allowed != 0)
        || targets.iter().enumerate().any(|(bit, &slot)| {
            output[1..]
                .get(slot as usize)
                .is_none_or(|mask| mask & (1 << bit) == 0)
        })
    {
        return Err(invalid_dag_reply());
    }
    Ok(output.split_off(1))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DagDependency {
    Producer(u32),
    BrokenBypass(u32),
}

#[derive(Debug)]
pub struct DagAvailability {
    pub muted: bool,
    pub outside_solo: bool,
    pub bypassed: bool,
    pub unavailable: bool,
    pub required: Vec<DagDependency>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DagEffectiveness {
    Active,
    Muted,
    OutsideSolo,
    Transparent,
    Unavailable,
    Blocked(DagDependency),
}

/// Classifies Studio nodes in topological slot order; dependencies are in port order.
#[derive(Clone, Copy, Debug)]
pub struct DagBypass {
    pub requested: bool,
    pub muted: bool,
    pub outside_solo: bool,
    pub live: bool,
    pub can_forward: bool,
}

pub fn dag_bypass_scope(nodes: &[DagBypass]) -> Result<Vec<bool>, DagOrderError> {
    if nodes.len() > 4096 {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(nodes.len() + 1);
    input.push(41);
    input.extend(nodes.iter().map(|node| {
        u32::from(node.requested)
            | (u32::from(node.muted) << 1)
            | (u32::from(node.outside_solo) << 2)
            | (u32::from(node.live) << 3)
            | (u32::from(node.can_forward) << 4)
    }));
    let mut reply = vec![0; input.len()];
    dag_call(&input, &mut reply)?;
    if reply[0] != 41 || reply[1..].iter().any(|&mark| mark > 1) {
        return Err(invalid_dag_reply());
    }
    Ok(reply[1..].iter().map(|&mark| mark == 1).collect())
}

/// Selects explicit outputs, or terminals if none are declared. Caller
/// supplies slots in the desired stable order and excludes feedback wires.
pub fn dag_branch_targets(outputs: &[bool], producers: &[u32]) -> Result<Vec<u32>, DagOrderError> {
    if outputs.len() > 4096 || producers.len() > 65536 {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(2 + outputs.len() + producers.len());
    input.extend([42, outputs.len() as u32]);
    input.extend(outputs.iter().copied().map(u32::from));
    input.extend_from_slice(producers);
    let mut reply = vec![0; 2 + outputs.len()];
    dag_call(&input, &mut reply)?;
    let count = reply[1] as usize;
    if reply[0] != 42 || count > outputs.len() {
        return Err(invalid_dag_reply());
    }
    let selected = &reply[2..2 + count];
    if selected.iter().any(|&slot| slot as usize >= outputs.len())
        || selected.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(invalid_dag_reply());
    }
    Ok(selected.to_vec())
}

/// Checks expansion limits for dependency-ordered bodies, including the root last.
pub fn dag_macro_budget(bodies: &[(u32, u32, &[u32])]) -> Result<(), DagOrderError> {
    if bodies.is_empty() || bodies.len() > 4097 {
        return Err(DagOrderError::Bounds);
    }
    let size = bodies
        .iter()
        .try_fold(2usize, |size, body| {
            size.checked_add(3)?
                .checked_add(body.2.len())
                .filter(|&n| n <= 77829)
        })
        .ok_or(DagOrderError::Bounds)?;
    let mut request = Vec::with_capacity(size);
    request.extend([43, bodies.len() as u32]);
    for &(nodes, wires, children) in bodies {
        request.extend([nodes, wires, children.len() as u32]);
        request.extend_from_slice(children);
    }
    let mut reply = [0];
    dag_call(&request, &mut reply)?;
    if reply != [43] {
        return Err(invalid_dag_reply());
    }
    Ok(())
}

pub fn dag_degradation(nodes: &[DagAvailability]) -> Result<Vec<DagEffectiveness>, DagOrderError> {
    const VERSION: u32 = 35;
    if nodes.len() > 4096 {
        return Err(DagOrderError::Bounds);
    }
    let dependencies = nodes.iter().try_fold(0_usize, |count, node| {
        count
            .checked_add(node.required.len())
            .filter(|&n| n <= 65536)
    });
    let mut input =
        Vec::with_capacity(2 + nodes.len() * 2 + dependencies.ok_or(DagOrderError::Bounds)?);
    input.extend([VERSION, nodes.len() as u32]);
    for node in nodes {
        input.extend([input_flags(node), node.required.len() as u32]);
        for &dependency in &node.required {
            let (source, marker) = match dependency {
                DagDependency::Producer(source) => (source, 0),
                DagDependency::BrokenBypass(source) => (source, 1 << 31),
            };
            if source as usize >= nodes.len() {
                return Err(DagOrderError::Bounds);
            }
            input.push(source | marker);
        }
    }
    let mut output = vec![0; nodes.len() + 1];
    dag_call(&input, &mut output)?;
    if output[0] != VERSION {
        return Err(invalid_dag_reply());
    }
    let mut states = Vec::with_capacity(nodes.len());
    for (slot, (&word, node)) in output[1..].iter().zip(nodes).enumerate() {
        let state = match (word, input_flags(node).trailing_zeros()) {
            (0, 32) => DagEffectiveness::Active,
            (1, 0) => DagEffectiveness::Muted,
            (2, 1) => DagEffectiveness::OutsideSolo,
            (3, 2) => DagEffectiveness::Transparent,
            (4, 3) => DagEffectiveness::Unavailable,
            (5.., 32) => {
                let dependency = *node
                    .required
                    .get((word - 5) as usize)
                    .ok_or_else(invalid_dag_reply)?;
                if matches!(dependency, DagDependency::Producer(source)
                    if (source as usize) < slot && states[source as usize] == DagEffectiveness::Active)
                {
                    return Err(invalid_dag_reply());
                }
                DagEffectiveness::Blocked(dependency)
            }
            _ => return Err(invalid_dag_reply()),
        };
        states.push(state);
    }
    Ok(states)
}

fn input_flags(node: &DagAvailability) -> u32 {
    u32::from(node.muted)
        | (u32::from(node.outside_solo) << 1)
        | (u32::from(node.bypassed) << 2)
        | (u32::from(node.unavailable) << 3)
}

/// Selects the inclusive route through resolved primary inputs (in topological slots).
pub fn dag_primary_route(
    source: u32,
    sink: u32,
    upstream: &[Option<u32>],
) -> Result<Vec<u32>, DagOrderError> {
    const VERSION: u32 = 36;
    if upstream.len() > 4096
        || source as usize >= upstream.len()
        || sink as usize >= upstream.len()
        || upstream
            .iter()
            .enumerate()
            .any(|(i, slot)| slot.is_some_and(|slot| slot as usize >= i))
    {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(3 + upstream.len());
    input.extend([VERSION, source, sink]);
    input.extend(upstream.iter().map(|slot| slot.unwrap_or(u32::MAX)));
    let mut output = vec![0; 2 + upstream.len()];
    dag_call(&input, &mut output)?;
    let count = output[1] as usize;
    if output[0] != VERSION || count > upstream.len() {
        return Err(invalid_dag_reply());
    }
    let route = &output[2..2 + count];
    if !route.is_empty()
        && (route.first() != Some(&source)
            || route.last() != Some(&sink)
            || route.windows(2).any(|pair| {
                pair[0] >= pair[1] || upstream.get(pair[1] as usize) != Some(&Some(pair[0]))
            }))
    {
        return Err(invalid_dag_reply());
    }
    Ok(route.to_vec())
}

/// The inclusive primary route from an eligible producer to the sink.
pub fn dag_primary_source_route(
    sink: u32,
    slots: &[(Option<u32>, bool)],
) -> Result<Vec<u32>, DagOrderError> {
    const VERSION: u32 = 40;
    if slots.len() > 4096 || sink as usize >= slots.len() {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(2 + slots.len() * 2);
    input.extend([VERSION, sink]);
    for &(upstream, eligible) in slots {
        input.extend([upstream.unwrap_or(u32::MAX), u32::from(eligible)]);
    }
    let mut output = vec![0; 2 + slots.len()];
    dag_call(&input, &mut output)?;
    let count = output[1] as usize;
    if output[0] != VERSION || count > slots.len() || count == 1 {
        return Err(invalid_dag_reply());
    }
    let route = &output[2..2 + count];
    if let Some(&source) = route.first() {
        if !slots
            .get(source as usize)
            .is_some_and(|&(_, eligible)| eligible)
            || route.last() != Some(&sink)
            || route.windows(2).any(|pair| {
                pair[0] >= pair[1]
                    || slots.get(pair[1] as usize).map(|slot| slot.0) != Some(Some(pair[0]))
            })
        {
            return Err(invalid_dag_reply());
        }
    }
    Ok(route.to_vec())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RgbStage {
    Other,
    Lut,
    Key,
    Color,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RgbStages {
    pub lut: Option<usize>,
    pub key: Option<usize>,
    pub color: Option<usize>,
    pub lut_first: bool,
}

pub fn dag_rgb_stages(route: &[RgbStage]) -> Result<RgbStages, DagOrderError> {
    const VERSION: u32 = 37;
    if route.len() > 4096 {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(route.len() + 1);
    input.push(VERSION);
    input.extend(route.iter().map(|stage| match stage {
        RgbStage::Other => 0,
        RgbStage::Lut => 1,
        RgbStage::Key => 2,
        RgbStage::Color => 3,
    }));
    let mut output = [0; 5];
    dag_call(&input, &mut output)?;
    let decode = |word, kind| {
        if word == u32::MAX {
            Ok(None)
        } else if route.get(word as usize) == Some(&kind) {
            Ok(Some(word as usize))
        } else {
            Err(invalid_dag_reply())
        }
    };
    let lut = decode(output[1], RgbStage::Lut)?;
    let key = decode(output[2], RgbStage::Key)?;
    let color = decode(output[3], RgbStage::Color)?;
    if output[0] != VERSION || output[4] != u32::from(lut.zip(key).is_some_and(|(a, b)| a < b)) {
        return Err(invalid_dag_reply());
    }
    Ok(RgbStages {
        lut,
        key,
        color,
        lut_first: output[4] == 1,
    })
}

pub fn dag_compile(ops: &[u32], edges: &[(u32, u32, u8)]) -> Result<Vec<u32>, DagOrderError> {
    let input = typed_dag_request(2, ops, edges)?;
    checked_order(
        ops.len(),
        &input,
        edges.iter().map(|&(from, to, _)| (from, to)),
    )
}

#[derive(Debug)]
pub struct DagStep {
    pub node: u32,
    pub inputs: Box<[usize]>,
    pub output: Option<DagMedia>,
    pub dry_input: Option<usize>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DagMedia {
    Video,
    Audio,
    Matte,
    EncodedVideo,
    EncodedAudio,
    Muxed,
}

/// Compiles an execution plan with upstream slots in input-port order.
pub fn dag_plan(ops: &[u32], edges: &[(u32, u32, u8)]) -> Result<Vec<DagStep>, DagOrderError> {
    const PORTS: usize = 8;
    const VERSION: u32 = 31;
    let input = typed_dag_request(VERSION, ops, edges)?;
    let mut output = vec![0; 1 + ops.len() * (2 + PORTS)];
    dag_call(&input, &mut output)?;
    if output[0] != VERSION {
        return Err(invalid_dag_reply());
    }
    let (order, rest) = output[1..].split_at(ops.len());
    let (ports, metadata) = rest.split_at(ops.len() * PORTS);
    let media = |word: u32| match word & 255 {
        0 => Ok(None),
        1 => Ok(Some(DagMedia::Video)),
        2 => Ok(Some(DagMedia::Audio)),
        3 => Ok(Some(DagMedia::Matte)),
        4 => Ok(Some(DagMedia::EncodedVideo)),
        5 => Ok(Some(DagMedia::EncodedAudio)),
        6 => Ok(Some(DagMedia::Muxed)),
        _ => Err(invalid_dag_reply()),
    };
    let positions = dag_positions(order)?;
    let slot_count = ports.iter().filter(|&&slot| slot != u32::MAX).count();
    if edges.len() != slot_count {
        return Err(invalid_dag_reply());
    }
    for &(from, to, port) in edges {
        let from = *positions.get(from as usize).ok_or_else(invalid_dag_reply)?;
        let to = *positions.get(to as usize).ok_or_else(invalid_dag_reply)?;
        let port = usize::from(port);
        if from >= to || port >= PORTS || ports[to * PORTS + port] as usize != from {
            return Err(invalid_dag_reply());
        }
    }
    order
        .iter()
        .zip(ports.as_chunks::<PORTS>().0)
        .zip(metadata)
        .map(|((&node, ports), &word)| {
            let (used, unused) = ports.split_at(
                ports
                    .iter()
                    .position(|&slot| slot == u32::MAX)
                    .unwrap_or(PORTS),
            );
            if unused.iter().any(|&slot| slot != u32::MAX) {
                return Err(invalid_dag_reply());
            }
            let output = media(word)?;
            let dry_input = (word >> 8).checked_sub(1).map(|port| port as usize);
            if let Some(port) = dry_input {
                let slot = *used.get(port).ok_or_else(invalid_dag_reply)? as usize;
                if !matches!(output, Some(DagMedia::Video | DagMedia::Audio))
                    || media(*metadata.get(slot).ok_or_else(invalid_dag_reply)?)? != output
                {
                    return Err(invalid_dag_reply());
                }
            }
            Ok(DagStep {
                node,
                inputs: used.iter().map(|&slot| slot as usize).collect(),
                output,
                dry_input,
            })
        })
        .collect()
}

/// Validates replacement wires in a plan whose order and arity are unchanged.
pub fn dag_validate_rewires(changes: &[(u32, u32, u8)]) -> Result<(), DagOrderError> {
    if changes.len() > 32768 {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(1 + changes.len() * 3);
    input.push(32);
    for &(source, destination, port) in changes {
        input.extend([source, destination, u32::from(port)]);
    }
    let mut reply = [0];
    dag_call(&input, &mut reply)?;
    if reply != [32] {
        return Err(invalid_dag_reply());
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DagRewireMode {
    Unchanged,
    ReuseOrder,
    Recompile,
}

/// Classifies replacements in an existing schedule. Each edit is
/// `(producer_slot, consumer_slot, input_port, previous_producer_slot)`.
pub fn dag_classify_rewires(
    ops: &[u32],
    changes: &[(u32, u32, u8, u32)],
) -> Result<DagRewireMode, DagOrderError> {
    if ops.len() > 4096 || changes.len() > 32768 {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(2 + ops.len() + changes.len() * 4);
    input.extend([38, ops.len() as u32]);
    input.extend_from_slice(ops);
    for &(from, to, port, previous) in changes {
        input.extend([from, to, u32::from(port), previous]);
    }
    let mut reply = [0; 2];
    dag_call(&input, &mut reply)?;
    match reply {
        [38, 0] => Ok(DagRewireMode::Unchanged),
        [38, 1] => Ok(DagRewireMode::ReuseOrder),
        [38, 2] => Ok(DagRewireMode::Recompile),
        _ => Err(invalid_dag_reply()),
    }
}

fn typed_dag_request(
    version: u32,
    ops: &[u32],
    edges: &[(u32, u32, u8)],
) -> Result<Vec<u32>, DagOrderError> {
    if ops.len() > 4096 || edges.len() > 65536 {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(2 + ops.len() + edges.len() * 3);
    input.extend([version, ops.len() as u32]);
    input.extend_from_slice(ops);
    for &(from, to, port) in edges {
        input.extend([from, to, u32::from(port)]);
    }
    Ok(input)
}

fn checked_order(
    nodes: usize,
    input: &[u32],
    edges: impl Iterator<Item = (u32, u32)>,
) -> Result<Vec<u32>, DagOrderError> {
    let mut output = vec![0; nodes + 1];
    dag_call(input, &mut output)?;
    if output[0] != 1 {
        return Err(invalid_dag_reply());
    }
    check_dag_edges(&dag_positions(&output[1..])?, edges)?;
    output.remove(0);
    Ok(output)
}

fn check_dag_edges(
    positions: &[usize],
    edges: impl Iterator<Item = (u32, u32)>,
) -> Result<(), DagOrderError> {
    if edges.into_iter().any(|(a, b)| {
        !matches!((positions.get(a as usize), positions.get(b as usize)), (Some(a), Some(b)) if a < b)
    }) {
        return Err(invalid_dag_reply());
    }
    Ok(())
}

/// Planning ABI v44: declared payload conversion, or `None` when undeclared.
pub fn dag_declared_conversion(from: u32, to: u32) -> Result<Option<u32>, DagOrderError> {
    let mut reply = [0; 2];
    dag_call(&[44, from, to], &mut reply)?;
    if reply[0] != 44 {
        return Err(invalid_dag_reply());
    }
    Ok((reply[1] != 255).then_some(reply[1]))
}

/// Planning ABI v45: port compatibility. Status 0 ok, 1 kind, 2 codec, 3 undeclared.
pub fn dag_resolve_conversion(
    out_kind: u32,
    out_codec: u32,
    out_payload: u32,
    in_kind: u32,
    in_codec: u32,
    in_payload: u32,
) -> Result<(u32, Option<u32>), DagOrderError> {
    let mut reply = [0; 3];
    dag_call(
        &[
            45,
            out_kind,
            out_codec,
            out_payload,
            in_kind,
            in_codec,
            in_payload,
        ],
        &mut reply,
    )?;
    if reply[0] != 45 || reply[1] > 3 {
        return Err(invalid_dag_reply());
    }
    Ok((
        reply[1],
        (reply[1] == 0 && reply[2] != 255).then_some(reply[2]),
    ))
}

/// Planning ABI v46: packed built-in preset topology. Titles stay in Rust.
pub fn dag_preset_topology(preset_id: u32) -> Result<Vec<u32>, DagOrderError> {
    let nodes = match preset_id {
        1 => 5,
        2 | 3 => 6,
        _ => return Err(DagOrderError::Bounds),
    };
    let edges = if preset_id == 1 { 5 } else { 7 };
    let mut reply = vec![0; 3 + nodes * 6 + edges * 4];
    dag_call(&[46, preset_id], &mut reply)?;
    if reply[0] != 46 || reply[1] != nodes as u32 || reply[2] != edges as u32 {
        return Err(invalid_dag_reply());
    }
    Ok(reply)
}

/// Planning ABI v47: parameter key/value length gate.
pub fn dag_param_ok(key_len: u32, value_len: u32) -> Result<bool, DagOrderError> {
    let mut reply = [0; 2];
    dag_call(&[47, key_len, value_len], &mut reply)?;
    if reply[0] != 47 || reply[1] > 1 {
        return Err(invalid_dag_reply());
    }
    Ok(reply[1] == 1)
}

/// Planning ABI v48: nominal node availability. 0 live, 1 contract, 2 unavailable.
pub fn dag_nominal_availability(
    family: u32,
    variant: u32,
    linux: bool,
) -> Result<u32, DagOrderError> {
    let mut reply = [0; 2];
    dag_call(&[48, family, variant, u32::from(linux)], &mut reply)?;
    if reply[0] != 48 || reply[1] > 2 {
        return Err(invalid_dag_reply());
    }
    Ok(reply[1])
}

/// Planning ABI v49: 13-byte FLV file header.
pub fn dag_flv_header(has_audio: bool, has_video: bool) -> Result<[u8; 13], DagOrderError> {
    let mut reply = [0; 14];
    dag_call(
        &[49, u32::from(has_audio), u32::from(has_video)],
        &mut reply,
    )?;
    if reply[0] != 49 || reply[1..].iter().any(|&byte| byte > 255) {
        return Err(invalid_dag_reply());
    }
    let mut header = [0; 13];
    for (slot, value) in header.iter_mut().zip(&reply[1..]) {
        *slot = *value as u8;
    }
    Ok(header)
}

/// Planning ABI v50: 11-byte FLV tag header.
pub fn dag_flv_tag_header(
    tag_type: u8,
    timestamp: u32,
    body_len: u32,
) -> Result<[u8; 11], DagOrderError> {
    let mut reply = [0; 12];
    dag_call(&[50, u32::from(tag_type), timestamp, body_len], &mut reply)?;
    if reply[0] != 50 || reply[1..].iter().any(|&byte| byte > 255) {
        return Err(invalid_dag_reply());
    }
    let mut header = [0; 11];
    for (slot, value) in header.iter_mut().zip(&reply[1..]) {
        *slot = *value as u8;
    }
    Ok(header)
}

/// Planning ABI v51: crop/letterbox plan. Pixel kernels stay in Rust.
pub fn dag_scale_plan(
    source_width: u32,
    source_height: u32,
    target_width: u32,
    target_height: u32,
    mode: u32,
) -> Result<[u32; 9], DagOrderError> {
    let mut reply = [0; 11];
    dag_call(
        &[
            51,
            source_width,
            source_height,
            target_width,
            target_height,
            mode,
        ],
        &mut reply,
    )?;
    if reply[0] != 51 || reply[9] > 1 {
        return Err(invalid_dag_reply());
    }
    Ok([
        reply[1], reply[2], reply[3], reply[4], reply[5], reply[6], reply[7], reply[8], reply[9],
    ])
}

/// Planning ABI v52: reconnect backoff in milliseconds.
pub fn dag_reconnect_delay(
    attempt: u32,
    initial_ms: u64,
    max_ms: u64,
) -> Result<u64, DagOrderError> {
    let mut reply = [0; 3];
    dag_call(
        &[
            52,
            attempt,
            initial_ms as u32,
            (initial_ms >> 32) as u32,
            max_ms as u32,
            (max_ms >> 32) as u32,
        ],
        &mut reply,
    )?;
    if reply[0] != 52 {
        return Err(invalid_dag_reply());
    }
    Ok(u64::from(reply[1]) | (u64::from(reply[2]) << 32))
}

/// Planning ABI v53: composition/encoder GPU indices from probed flags.
pub fn dag_recommend_gpus(
    gpus: &[(u32, u32)],
) -> Result<(Option<u32>, Option<u32>), DagOrderError> {
    if gpus.len() > 64 {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(2 + gpus.len() * 2);
    input.extend([53, gpus.len() as u32]);
    for &(integrated, backends) in gpus {
        input.extend([integrated, backends]);
    }
    let mut reply = [0; 3];
    dag_call(&input, &mut reply)?;
    if reply[0] != 53 {
        return Err(invalid_dag_reply());
    }
    let pick = |index: u32| (index != u32::MAX).then_some(index);
    Ok((pick(reply[1]), pick(reply[2])))
}

/// Planning ABI v54: ADTS header and frame length. Payload copies stay in Rust.
pub fn dag_adts_header(header: &[u8]) -> Result<(u32, u32), DagOrderError> {
    if header.len() < 7 || header.len() > 9 {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(1 + header.len());
    input.push(54);
    input.extend(header.iter().copied().map(u32::from));
    let mut reply = [0; 3];
    dag_call(&input, &mut reply)?;
    if reply[0] != 54 {
        return Err(invalid_dag_reply());
    }
    Ok((reply[1], reply[2]))
}

/// Planning ABI v55: RTMP basic-header length for a chunk stream id.
pub fn dag_rtmp_basic_header_len(chunk_stream_id: u32) -> Result<u32, DagOrderError> {
    let mut reply = [0; 2];
    dag_call(&[55, chunk_stream_id], &mut reply)?;
    if reply[0] != 55 || !(1..=3).contains(&reply[1]) {
        return Err(invalid_dag_reply());
    }
    Ok(reply[1])
}

const PLANNING_BATCH_LIMIT: usize = 4096;

/// Planning ABI v56: resolve many port conversions in one FFI call.
pub fn dag_resolve_conversion_batch(
    queries: &[[u32; 6]],
) -> Result<Vec<(u32, Option<u32>)>, DagOrderError> {
    if queries.len() > PLANNING_BATCH_LIMIT {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(2 + queries.len() * 6);
    input.extend([56, queries.len() as u32]);
    for query in queries {
        input.extend_from_slice(query);
    }
    let mut reply = vec![0; 2 + queries.len() * 2];
    dag_call(&input, &mut reply)?;
    if reply[0] != 56 || reply[1] != queries.len() as u32 {
        return Err(invalid_dag_reply());
    }
    let mut out = Vec::with_capacity(queries.len());
    for chunk in reply[2..].as_chunks::<2>().0 {
        if chunk[0] > 3 {
            return Err(invalid_dag_reply());
        }
        out.push((
            chunk[0],
            (chunk[0] == 0 && chunk[1] != 255).then_some(chunk[1]),
        ));
    }
    Ok(out)
}

/// Planning ABI v57: pack many FLV tag headers in one FFI call.
pub fn dag_flv_tag_header_batch(tags: &[(u8, u32, u32)]) -> Result<Vec<[u8; 11]>, DagOrderError> {
    if tags.len() > PLANNING_BATCH_LIMIT {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(2 + tags.len() * 3);
    input.extend([57, tags.len() as u32]);
    for &(tag_type, timestamp, body_len) in tags {
        input.extend([u32::from(tag_type), timestamp, body_len]);
    }
    let mut reply = vec![0; 2 + tags.len() * 11];
    dag_call(&input, &mut reply)?;
    if reply[0] != 57 || reply[1] != tags.len() as u32 || reply[2..].iter().any(|&byte| byte > 255)
    {
        return Err(invalid_dag_reply());
    }
    let mut out = Vec::with_capacity(tags.len());
    for chunk in reply[2..].as_chunks::<11>().0 {
        let mut header = [0; 11];
        for (slot, value) in header.iter_mut().zip(chunk) {
            *slot = *value as u8;
        }
        out.push(header);
    }
    Ok(out)
}

/// Planning ABI v58: crop/letterbox plans for many frames in one FFI call.
pub fn dag_scale_plan_batch(plans: &[[u32; 5]]) -> Result<Vec<[u32; 9]>, DagOrderError> {
    if plans.len() > PLANNING_BATCH_LIMIT {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(2 + plans.len() * 5);
    input.extend([58, plans.len() as u32]);
    for plan in plans {
        input.extend_from_slice(plan);
    }
    let mut reply = vec![0; 2 + plans.len() * 9];
    dag_call(&input, &mut reply)?;
    if reply[0] != 58 || reply[1] != plans.len() as u32 {
        return Err(invalid_dag_reply());
    }
    let mut out = Vec::with_capacity(plans.len());
    for chunk in reply[2..].as_chunks::<9>().0 {
        if chunk[8] > 1 {
            return Err(invalid_dag_reply());
        }
        out.push([
            chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
            chunk[8],
        ]);
    }
    Ok(out)
}

/// Planning ABI v59: reconnect delays for many attempts in one FFI call.
pub fn dag_reconnect_delay_batch(queries: &[(u32, u64, u64)]) -> Result<Vec<u64>, DagOrderError> {
    if queries.len() > PLANNING_BATCH_LIMIT {
        return Err(DagOrderError::Bounds);
    }
    let mut input = Vec::with_capacity(2 + queries.len() * 5);
    input.extend([59, queries.len() as u32]);
    for &(attempt, initial_ms, max_ms) in queries {
        input.extend([
            attempt,
            initial_ms as u32,
            (initial_ms >> 32) as u32,
            max_ms as u32,
            (max_ms >> 32) as u32,
        ]);
    }
    let mut reply = vec![0; 2 + queries.len() * 2];
    dag_call(&input, &mut reply)?;
    if reply[0] != 59 || reply[1] != queries.len() as u32 {
        return Err(invalid_dag_reply());
    }
    Ok(reply[2..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| u64::from(chunk[0]) | (u64::from(chunk[1]) << 32))
        .collect())
}

fn dag_call(input: &[u32], output: &mut [u32]) -> Result<(), DagOrderError> {
    let runtime = global_runtime().map_err(DagOrderError::Runtime)?;
    runtime.dag(input, output).map_err(|error| match error {
        BloodError::BloodStatus(3) => DagOrderError::Cycle,
        BloodError::BloodStatus(2) => DagOrderError::Bounds,
        BloodError::BloodStatus(4) => DagOrderError::Ports,
        other => DagOrderError::Runtime(other),
    })
}

fn invalid_dag_reply() -> DagOrderError {
    DagOrderError::Runtime(BloodError::BloodStatus(-1))
}

fn dag_positions(order: &[u32]) -> Result<Vec<usize>, DagOrderError> {
    let mut positions = vec![usize::MAX; order.len()];
    for (position, &index) in order.iter().enumerate() {
        let previous = positions
            .get_mut(index as usize)
            .ok_or_else(invalid_dag_reply)?;
        if *previous != usize::MAX {
            return Err(invalid_dag_reply());
        }
        *previous = position;
    }
    Ok(positions)
}

impl BloodRuntime {
    fn dag(&self, input: &[u32], output: &mut [u32]) -> Result<(), BloodError> {
        BLOOD_THREAD.with(|thread| thread.registration.clone())?;
        #[cfg(blood_stub)]
        {
            let _ = (input, output);
            Err(BloodError::Unavailable(
                "Blood runtime was not built".into(),
            ))
        }
        #[cfg(not(blood_stub))]
        {
            #[cfg(target_os = "windows")]
            let call = self.library.dag_order.ok_or_else(|| {
                BloodError::Unavailable("missing Blood symbol liucast_blood_dag_order_v1".into())
            })?;
            #[cfg(not(target_os = "windows"))]
            let call = liucast_blood_dag_order_v1;
            // SAFETY: the slices are live and nonoverlapping for the entire call.
            let status = unsafe {
                call(
                    input.as_ptr(),
                    input.len(),
                    output.as_mut_ptr(),
                    output.len(),
                )
            };
            let code = self.trap_code();
            if code != 0 {
                return Err(BloodError::BloodTrap {
                    code,
                    message: self.trap_message(),
                });
            }
            match status {
                0 => Ok(()),
                1 => Err(BloodError::OutputTooSmall),
                status => Err(BloodError::BloodStatus(status)),
            }
        }
    }
}

#[cfg(all(not(blood_stub), not(target_os = "windows")))]
unsafe extern "C" {
    fn liucast_blood_dag_order_v1(
        input: *const u32,
        input_len: usize,
        output: *mut u32,
        output_len: usize,
    ) -> i32;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VideoPacing {
    pub accept: bool,
    pub next_due_ns: u64,
}

/// Selects a captured frame without transferring pixels or changing its PTS.
/// Deadlines use the recording timeline's nonnegative, signed-64-bit ns range.
pub fn pace_video(fps: u32, pts_ns: u64, due_ns: Option<u64>) -> Result<VideoPacing, BloodError> {
    let input = [
        1,
        u64::from(fps),
        pts_ns,
        u64::from(due_ns.is_some()),
        due_ns.unwrap_or(0),
    ];
    let mut output = [0; 3];
    global_runtime()?.video_pacing(&input, &mut output)?;
    if output[0] != 1
        || output[1] > 1
        || output[2] > i64::MAX as u64
        || (output[1] == 1 && output[2] <= pts_ns)
        || (output[1] == 0 && due_ns != Some(output[2]))
    {
        return Err(BloodError::Unavailable(
            "invalid video pacing ABI reply".into(),
        ));
    }
    Ok(VideoPacing {
        accept: output[1] == 1,
        next_due_ns: output[2],
    })
}

impl BloodRuntime {
    fn video_pacing(&self, input: &[u64], output: &mut [u64]) -> Result<(), BloodError> {
        BLOOD_THREAD.with(|thread| thread.registration.clone())?;
        #[cfg(blood_stub)]
        {
            let _ = (input, output);
            Err(BloodError::Unavailable(
                "Blood runtime was not built".into(),
            ))
        }
        #[cfg(not(blood_stub))]
        {
            #[cfg(target_os = "windows")]
            // SAFETY: immutable input and exclusive output slices remain live for the call.
            let status = unsafe {
                (self.library.video_pacing)(
                    input.as_ptr(),
                    input.len(),
                    output.as_mut_ptr(),
                    output.len(),
                )
            };
            #[cfg(not(target_os = "windows"))]
            // SAFETY: the generated ABI uses u64 pointer/length pairs, not media buffers.
            let status = unsafe {
                liucast_blood_video_pacing_v1(
                    input.as_ptr(),
                    input.len(),
                    output.as_mut_ptr(),
                    output.len(),
                )
            };
            let code = self.trap_code();
            if code != 0 {
                return Err(BloodError::BloodTrap {
                    code,
                    message: self.trap_message(),
                });
            }
            match status {
                0 => Ok(()),
                1 => Err(BloodError::OutputTooSmall),
                status => Err(BloodError::BloodStatus(status)),
            }
        }
    }
}

#[cfg(all(not(blood_stub), not(target_os = "windows")))]
unsafe extern "C" {
    fn liucast_blood_video_pacing_v1(
        input: *const u64,
        input_len: usize,
        output: *mut u64,
        output_len: usize,
    ) -> i32;
}
