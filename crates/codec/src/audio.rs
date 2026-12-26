use alloc::vec;
use alloc::vec::Vec;

use crate::bitstream::BitWriter;
use crate::{AudioCodec, AudioParameters, Codec, CodecConfig, CodecError};

pub fn audio_config(parameters: AudioParameters) -> Result<CodecConfig, CodecError> {
    if parameters.sample_rate == 0 || parameters.channels == 0 {
        return Err(CodecError::Invalid(
            "audio rate and channels must be non-zero",
        ));
    }
    match parameters.codec {
        AudioCodec::AacLc => aac_lc_config(parameters),
        AudioCodec::Opus => opus_config(parameters),
        AudioCodec::Flac => flac_config(parameters),
        AudioCodec::PcmS16Le => Ok(CodecConfig {
            codec: Codec::Audio(AudioCodec::PcmS16Le),
            video: None,
            audio: Some(parameters),
            codec_private: Vec::new(),
            bitstream_header: Vec::new(),
        }),
    }
}

/// Extract raw AAC access units from one or more ADTS frames.
pub fn adts_payload(data: &[u8]) -> Result<Vec<u8>, CodecError> {
    let mut offset = 0;
    let mut output = Vec::new();
    while offset < data.len() {
        if offset + 7 > data.len() {
            return Err(CodecError::InvalidBitstream("truncated ADTS header"));
        }
        if data[offset] != 0xff || data[offset + 1] & 0xf6 != 0xf0 {
            return Err(CodecError::InvalidBitstream("invalid ADTS sync/header"));
        }
        let protection_absent = data[offset + 1] & 1 != 0;
        let header_len = if protection_absent { 7 } else { 9 };
        if offset + header_len > data.len() {
            return Err(CodecError::InvalidBitstream("truncated ADTS CRC"));
        }
        let frame_len = (((data[offset + 3] as usize & 3) << 11)
            | ((data[offset + 4] as usize) << 3)
            | ((data[offset + 5] as usize >> 5) & 7))
            .max(header_len);
        if frame_len < header_len || offset + frame_len > data.len() {
            return Err(CodecError::InvalidBitstream("invalid ADTS frame length"));
        }
        output.extend_from_slice(&data[offset + header_len..offset + frame_len]);
        offset += frame_len;
    }
    Ok(output)
}

fn aac_lc_config(parameters: AudioParameters) -> Result<CodecConfig, CodecError> {
    if parameters.channels > 7 {
        return Err(CodecError::Invalid(
            "AAC-LC channel configurations above 7 need a PCE",
        ));
    }
    let frequency_index = match parameters.sample_rate {
        96_000 => 0,
        88_200 => 1,
        64_000 => 2,
        48_000 => 3,
        44_100 => 4,
        32_000 => 5,
        24_000 => 6,
        22_050 => 7,
        16_000 => 8,
        12_000 => 9,
        11_025 => 10,
        8_000 => 11,
        7_350 => 12,
        _ => 15,
    };
    let mut writer = BitWriter::new();
    writer.write_bits(2, 5); // AAC LC object type
    writer.write_bits(frequency_index, 4);
    if frequency_index == 15 {
        if parameters.sample_rate >= 1 << 24 {
            return Err(CodecError::Invalid(
                "explicit AAC frequency exceeds 24 bits",
            ));
        }
        writer.write_bits(parameters.sample_rate as u64, 24);
    }
    writer.write_bits(parameters.channels as u64, 4);
    writer.write_bit(false); // frameLengthFlag
    writer.write_bit(false); // dependsOnCoreCoder
    writer.write_bit(false); // extensionFlag
    let codec_private = writer.finish();
    Ok(CodecConfig {
        codec: Codec::Audio(AudioCodec::AacLc),
        video: None,
        audio: Some(parameters),
        codec_private,
        bitstream_header: Vec::new(),
    })
}

pub fn adts_header(
    parameters: &AudioParameters,
    payload_len: usize,
) -> Result<Vec<u8>, CodecError> {
    if parameters.codec != AudioCodec::AacLc {
        return Err(CodecError::Invalid("ADTS requires AAC-LC"));
    }
    if parameters.channels > 7 {
        return Err(CodecError::Invalid("ADTS channel configuration exceeds 7"));
    }
    let frequency_index = match parameters.sample_rate {
        96_000 => 0,
        88_200 => 1,
        64_000 => 2,
        48_000 => 3,
        44_100 => 4,
        32_000 => 5,
        24_000 => 6,
        22_050 => 7,
        16_000 => 8,
        12_000 => 9,
        11_025 => 10,
        8_000 => 11,
        7_350 => 12,
        _ => return Err(CodecError::Invalid("ADTS requires a standard AAC rate")),
    };
    let frame_len = payload_len + 7;
    if frame_len >= 1 << 13 {
        return Err(CodecError::Invalid("ADTS frame exceeds 13-bit length"));
    }
    Ok(vec![
        0xff,
        0xf1,
        0x40 | (frequency_index << 2) | ((parameters.channels as u8 >> 2) & 1),
        ((parameters.channels as u8 & 3) << 6) | ((frame_len >> 11) as u8 & 3),
        (frame_len >> 3) as u8,
        ((frame_len as u8 & 7) << 5) | 0x1f,
        0xfc,
    ])
}

fn opus_config(parameters: AudioParameters) -> Result<CodecConfig, CodecError> {
    if parameters.channels > 8 {
        return Err(CodecError::Invalid(
            "Opus mapping supports at most 8 channels",
        ));
    }
    let (family, stream_count, coupled_count, mapping) = if parameters.channels <= 2 {
        (
            0,
            parameters.channels as u8,
            u8::from(parameters.channels == 2),
            Vec::new(),
        )
    } else {
        let coupled = [0_u8, 0, 1, 1, 2, 2, 2, 3, 3][parameters.channels as usize];
        let streams = parameters.channels as u8 - coupled;
        let mut mapping = Vec::new();
        for channel in 0..parameters.channels as u8 {
            mapping.push(channel);
        }
        (1, streams, coupled, mapping)
    };
    let mut codec_private = Vec::new();
    codec_private.extend_from_slice(b"OpusHead");
    codec_private.push(1);
    codec_private.push(parameters.channels as u8);
    codec_private.extend_from_slice(&312_u16.to_le_bytes());
    codec_private.extend_from_slice(&parameters.sample_rate.to_le_bytes());
    codec_private.extend_from_slice(&0_i16.to_le_bytes());
    codec_private.push(family);
    if family != 0 {
        codec_private.push(stream_count);
        codec_private.push(coupled_count);
        codec_private.extend_from_slice(&mapping);
    }

    let mut bitstream_header = Vec::new();
    bitstream_header.extend_from_slice(b"OpusTags");
    let vendor = b"LiuCast";
    bitstream_header.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    bitstream_header.extend_from_slice(vendor);
    bitstream_header.extend_from_slice(&0_u32.to_le_bytes());

    Ok(CodecConfig {
        codec: Codec::Audio(AudioCodec::Opus),
        video: None,
        audio: Some(parameters),
        codec_private,
        bitstream_header,
    })
}

fn flac_config(parameters: AudioParameters) -> Result<CodecConfig, CodecError> {
    if parameters.sample_rate == 0 || parameters.sample_rate >= 1 << 20 {
        return Err(CodecError::Invalid("FLAC sample rate must fit in 20 bits"));
    }
    if !(1..=8).contains(&parameters.channels) {
        return Err(CodecError::Invalid("FLAC supports 1 to 8 channels"));
    }
    let bits_per_sample = 16_u8;
    let mut writer = BitWriter::new();
    writer.write_bits(4096, 16);
    writer.write_bits(4096, 16);
    writer.write_bits(0, 24);
    writer.write_bits(0, 24);
    writer.write_bits(parameters.sample_rate as u64, 20);
    writer.write_bits(parameters.channels.saturating_sub(1) as u64, 3);
    writer.write_bits(bits_per_sample.saturating_sub(1) as u64, 5);
    writer.write_bits(0, 36);
    let mut streaminfo = writer.finish();
    streaminfo.extend_from_slice(&[0; 16]); // MD5 is unknown until the stream ends.

    let mut codec_private = Vec::new();
    codec_private.extend_from_slice(b"fLaC");
    codec_private.push(0x80);
    let length = streaminfo.len();
    codec_private.push((length >> 16) as u8);
    codec_private.push((length >> 8) as u8);
    codec_private.push(length as u8);
    codec_private.extend_from_slice(&streaminfo);

    Ok(CodecConfig {
        codec: Codec::Audio(AudioCodec::Flac),
        video: None,
        audio: Some(parameters),
        codec_private: codec_private.clone(),
        bitstream_header: codec_private,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aac_lc_audio_specific_config_and_adts() {
        let config = audio_config(AudioParameters::new(AudioCodec::AacLc, 48_000, 2)).unwrap();
        assert_eq!(config.codec_private, [0x11, 0x90]);
        let parameters = config.audio.as_ref().unwrap();
        let header = adts_header(parameters, 128).unwrap();
        assert_eq!(header.len(), 7);
        assert_eq!(&header[..2], &[0xff, 0xf1]);
        assert!(adts_header(parameters, 8192).is_err());
    }

    #[test]
    fn opus_headers_cover_stereo_and_surround() {
        let stereo = audio_config(AudioParameters::new(AudioCodec::Opus, 48_000, 2)).unwrap();
        assert!(stereo.codec_private.starts_with(b"OpusHead"));
        assert!(stereo.bitstream_header.starts_with(b"OpusTags"));
        assert_eq!(stereo.codec_private[18], 0);
        let surround = audio_config(AudioParameters::new(AudioCodec::Opus, 48_000, 6)).unwrap();
        assert_eq!(surround.codec_private[18], 1);
        assert_eq!(surround.codec_private[19], 4);
        assert_eq!(surround.codec_private[20], 2);
    }

    #[test]
    fn flac_streaminfo_has_expected_rates_and_pcm_is_passthrough() {
        let flac = audio_config(AudioParameters::new(AudioCodec::Flac, 48_000, 2)).unwrap();
        assert!(flac.codec_private.starts_with(b"fLaC"));
        assert_eq!(flac.codec_private[4], 0x80);
        let pcm = audio_config(AudioParameters::new(AudioCodec::PcmS16Le, 48_000, 2)).unwrap();
        assert!(pcm.codec_private.is_empty());
    }
}
