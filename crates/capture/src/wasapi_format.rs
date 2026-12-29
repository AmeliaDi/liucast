//! Pure WASAPI format helpers shared with the Windows capture backend.
//!
//! Kept outside the `#[cfg(target_os = "windows")]` module so the layout and
//! conversion tests run on any host target during `xtask verify`.

pub(crate) const WAVE_FORMAT_PCM: u16 = 1;
pub(crate) const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
pub(crate) const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
pub(crate) const KSDATAFORMAT_SUBTYPE_PCM: u32 = 1;
pub(crate) const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: u32 = 3;

/// Sample encoding of the packet returned by `IAudioCaptureClient::GetBuffer`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MixEncoding {
    S16,
    F32,
}

pub(crate) struct MixFormat {
    pub(crate) sample_rate: u32,
    pub(crate) channels: u16,
    pub(crate) encoding: MixEncoding,
    /// Owned copy of the raw WAVEFORMATEX*/WAVEFORMATEXTENSIBLE blob passed to
    /// `IAudioClient::Initialize`.
    pub(crate) blob: Vec<u8>,
}

impl MixFormat {
    /// Reads `WAVEFORMATEX` (and the extensible sub-format when present) from
    /// the pointer returned by `GetMixFormat`.
    ///
    /// # Safety
    /// `pointer` must be a live format block returned by `GetMixFormat`.
    pub(crate) unsafe fn read(pointer: *const u8) -> Result<Self, String> {
        // SAFETY: the caller guarantees a valid format block; the 18-byte
        // WAVEFORMATEX header is always present.
        let header = unsafe { std::slice::from_raw_parts(pointer, 18) };
        let tag = u16::from_le_bytes([header[0], header[1]]);
        let channels = u16::from_le_bytes([header[2], header[3]]);
        let sample_rate = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        let block_align = u16::from_le_bytes([header[12], header[13]]);
        let bits = u16::from_le_bytes([header[14], header[15]]);
        let extra = u16::from_le_bytes([header[16], header[17]]);
        if channels == 0 || sample_rate == 0 || block_align == 0 {
            return Err("WASAPI mix format reports zero channels/rate/block".into());
        }
        let (base_tag, total_len) = if tag == WAVE_FORMAT_EXTENSIBLE {
            if extra < 22 {
                return Err("WASAPI extensible mix format is truncated".into());
            }
            // SAFETY: cbSize >= 22 guarantees the 40-byte extensible block.
            let full = unsafe { std::slice::from_raw_parts(pointer, 18 + usize::from(extra)) };
            let sub_format = u32::from_le_bytes([full[24], full[25], full[26], full[27]]);
            let base = match sub_format {
                KSDATAFORMAT_SUBTYPE_PCM => WAVE_FORMAT_PCM,
                KSDATAFORMAT_SUBTYPE_IEEE_FLOAT => WAVE_FORMAT_IEEE_FLOAT,
                other => {
                    return Err(format!(
                        "WASAPI extensible mix sub-format 0x{other:08X} is not supported"
                    ));
                }
            };
            (base, 18 + usize::from(extra))
        } else {
            (tag, 18 + usize::from(extra))
        };
        let encoding = match (base_tag, bits) {
            (WAVE_FORMAT_PCM, 16) => MixEncoding::S16,
            (WAVE_FORMAT_IEEE_FLOAT, 32) => MixEncoding::F32,
            (other_tag, other_bits) => {
                return Err(format!(
                    "WASAPI mix format tag={other_tag} bits={other_bits} is not supported"
                ));
            }
        };
        // SAFETY: validated `total_len` bytes belong to the format block.
        let blob = unsafe { std::slice::from_raw_parts(pointer, total_len) }.to_vec();
        Ok(Self {
            sample_rate,
            channels,
            encoding,
            blob,
        })
    }
}

/// Builds an 18-byte `WAVEFORMATEX` for interleaved PCM S16_LE.
pub(crate) fn pcm16_wave_format(sample_rate: u32, channels: u16) -> [u8; 18] {
    let block_align = channels.saturating_mul(2);
    let avg_bytes = sample_rate.saturating_mul(u32::from(block_align));
    let mut blob = [0_u8; 18];
    blob[0..2].copy_from_slice(&WAVE_FORMAT_PCM.to_le_bytes());
    blob[2..4].copy_from_slice(&channels.to_le_bytes());
    blob[4..8].copy_from_slice(&sample_rate.to_le_bytes());
    blob[8..12].copy_from_slice(&avg_bytes.to_le_bytes());
    blob[12..14].copy_from_slice(&block_align.to_le_bytes());
    blob[14..16].copy_from_slice(&16_u16.to_le_bytes());
    blob[16..18].copy_from_slice(&0_u16.to_le_bytes());
    blob
}

/// Converts IEEE float32 samples to clipped PCM S16_LE.
// TODO(opt-hw): scalar F32->S16 conversion is a per-sample candidate for
// AVX2/SSE4.2 and NEON once WASAPI capture is wired into the Windows encoder.
pub(crate) fn convert_f32le_to_s16le(
    source: &[u8],
    frames: usize,
    channels: u16,
    out: &mut Vec<u8>,
) {
    out.reserve(frames * usize::from(channels) * 2);
    for sample in source.as_chunks::<4>().0 {
        let value = f32::from_le_bytes(*sample);
        let clamped = value.clamp(-1.0, 1.0);
        // Standard asymmetric PCM mapping: negative full scale is -32768 and
        // positive full scale is 32767, so both endpoints are exactly representable.
        let scaled_float = if clamped < 0.0 {
            clamped * 32_768.0
        } else {
            clamped * 32_767.0
        };
        let scaled = scaled_float.round() as i16;
        out.extend_from_slice(&scaled.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm16_wave_format_layout_matches_mmreg_header() {
        let blob = pcm16_wave_format(48_000, 2);
        assert_eq!(blob.len(), 18);
        assert_eq!(u16::from_le_bytes([blob[0], blob[1]]), WAVE_FORMAT_PCM);
        assert_eq!(u16::from_le_bytes([blob[2], blob[3]]), 2);
        assert_eq!(
            u32::from_le_bytes([blob[4], blob[5], blob[6], blob[7]]),
            48_000
        );
        assert_eq!(
            u32::from_le_bytes([blob[8], blob[9], blob[10], blob[11]]),
            48_000 * 4
        );
        assert_eq!(u16::from_le_bytes([blob[12], blob[13]]), 4);
        assert_eq!(u16::from_le_bytes([blob[14], blob[15]]), 16);
        assert_eq!(u16::from_le_bytes([blob[16], blob[17]]), 0);
    }

    #[test]
    fn f32_conversion_clamps_and_scales_to_s16() {
        let samples: [f32; 4] = [0.0, 0.5, -1.5, 1.0];
        let mut bytes = Vec::new();
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let mut out = Vec::new();
        convert_f32le_to_s16le(&bytes, 4, 1, &mut out);
        let values: Vec<i16> = out
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect();
        assert_eq!(values, [0, 16_384, i16::MIN, 32_767]);
    }

    #[test]
    fn mix_format_reader_parses_pcm16_and_f32_extensible() {
        let mut plain = [0_u8; 18];
        plain[0..2].copy_from_slice(&WAVE_FORMAT_PCM.to_le_bytes());
        plain[2..4].copy_from_slice(&2_u16.to_le_bytes());
        plain[4..8].copy_from_slice(&44_100_u32.to_le_bytes());
        plain[12..14].copy_from_slice(&4_u16.to_le_bytes());
        plain[14..16].copy_from_slice(&16_u16.to_le_bytes());
        // SAFETY: 18 readable bytes.
        let parsed = unsafe { MixFormat::read(plain.as_ptr()) }.unwrap();
        assert_eq!(parsed.sample_rate, 44_100);
        assert_eq!(parsed.channels, 2);
        assert_eq!(parsed.encoding, MixEncoding::S16);

        let mut ext = [0_u8; 40];
        ext[0..2].copy_from_slice(&WAVE_FORMAT_EXTENSIBLE.to_le_bytes());
        ext[2..4].copy_from_slice(&2_u16.to_le_bytes());
        ext[4..8].copy_from_slice(&48_000_u32.to_le_bytes());
        ext[12..14].copy_from_slice(&8_u16.to_le_bytes());
        ext[14..16].copy_from_slice(&32_u16.to_le_bytes());
        ext[16..18].copy_from_slice(&22_u16.to_le_bytes());
        ext[24..28].copy_from_slice(&KSDATAFORMAT_SUBTYPE_IEEE_FLOAT.to_le_bytes());
        // SAFETY: 40 readable bytes.
        let parsed = unsafe { MixFormat::read(ext.as_ptr()) }.unwrap();
        assert_eq!(parsed.sample_rate, 48_000);
        assert_eq!(parsed.encoding, MixEncoding::F32);
        assert_eq!(parsed.blob.len(), 40);
    }

    #[test]
    fn mix_format_reader_rejects_unsupported_and_zero_layouts() {
        let mut zero = [0_u8; 18];
        zero[0..2].copy_from_slice(&WAVE_FORMAT_PCM.to_le_bytes());
        // SAFETY: 18 readable bytes.
        assert!(unsafe { MixFormat::read(zero.as_ptr()) }.is_err());

        let mut unsupported = [0_u8; 18];
        unsupported[0..2].copy_from_slice(&WAVE_FORMAT_PCM.to_le_bytes());
        unsupported[2..4].copy_from_slice(&2_u16.to_le_bytes());
        unsupported[4..8].copy_from_slice(&48_000_u32.to_le_bytes());
        unsupported[12..14].copy_from_slice(&6_u16.to_le_bytes());
        unsupported[14..16].copy_from_slice(&24_u16.to_le_bytes());
        // SAFETY: 18 readable bytes.
        assert!(unsafe { MixFormat::read(unsupported.as_ptr()) }.is_err());
    }
}
