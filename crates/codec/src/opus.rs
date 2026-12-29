//! Opus encoder contract.
//!
//! The Opus framing contract (20 ms frames, TOC byte, OpusHead/OpusTags
//! already built in [`crate::audio`]) is stable, but the CELT/SILK transform
//! kernels that produce compliant Opus packets are not implemented yet. This
//! module exposes the configuration and a typed stub so callers can plan a
//! WHIP/Opus-MKV pipeline without pretending the bitstream exists.

use alloc::vec::Vec;

use crate::CodecError;

/// Samples in one 20 ms frame at the Opus internal 48 kHz rate.
pub const OPUS_FRAME_SAMPLES_48K: u32 = 960;
/// TOC configuration: CELT-only, fullband, 20 ms.
pub const OPUS_TOC_CONFIG_CELT_FULLBAND_20MS: u8 = 31;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OpusEncoderConfig {
    pub sample_rate: u32,
    pub channels: u16,
    pub bitrate_bps: u32,
    pub frame_samples: u32,
    pub fec: bool,
}

impl OpusEncoderConfig {
    pub fn new(sample_rate: u32, channels: u16, bitrate_bps: u32) -> Self {
        Self {
            sample_rate,
            channels,
            bitrate_bps,
            frame_samples: OPUS_FRAME_SAMPLES_48K,
            fec: false,
        }
    }

    pub fn validate(&self) -> Result<(), CodecError> {
        if self.sample_rate != 48_000 {
            return Err(CodecError::Invalid(
                "Opus encoder input must be 48000 Hz; resample before encoding",
            ));
        }
        if !(1..=2).contains(&self.channels) {
            return Err(CodecError::Invalid("Opus encoder supports 1 or 2 channels"));
        }
        if !(6_000..=510_000).contains(&self.bitrate_bps) {
            return Err(CodecError::Invalid(
                "Opus bitrate must be between 6000 and 510000 bps",
            ));
        }
        if self.frame_samples != OPUS_FRAME_SAMPLES_48K {
            return Err(CodecError::Invalid(
                "only 20 ms Opus frames (960 samples at 48 kHz) are contracted",
            ));
        }
        Ok(())
    }

    /// Opus table-of-contents byte for the contracted CELT fullband 20 ms frame.
    /// Bit 0 (`c`) is the frame-count code 0 and bit 1 (`m`) is 0.
    pub fn toc_byte(&self) -> u8 {
        let stereo = u8::from(self.channels == 2);
        (OPUS_TOC_CONFIG_CELT_FULLBAND_20MS << 3) | (stereo << 2)
    }
}

/// Placeholder encoder: validates the configuration, then reports
/// [`CodecError::Unsupported`] for any encode attempt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpusEncoder {
    config: OpusEncoderConfig,
}

impl OpusEncoder {
    pub fn new(config: OpusEncoderConfig) -> Result<Self, CodecError> {
        config.validate()?;
        Ok(Self { config })
    }

    pub fn config(&self) -> &OpusEncoderConfig {
        &self.config
    }

    /// Encode one 20 ms interleaved S16_LE frame into an Opus packet.
    // TODO(opt-hw): implement the CELT MDCT/band energy/band splitting kernels
    // with AVX2 (x64) and NEON (ARM64) short blocks, plus SILK/FEC later; the
    // 960-sample frame can stay zero-copy over the capture ring buffer.
    pub fn encode_s16le(
        &mut self,
        _data: &[u8],
        _pts: i64,
        _timebase_num: u32,
        _timebase_den: u32,
    ) -> Result<Vec<Vec<u8>>, CodecError> {
        Err(CodecError::Unsupported(
            "Opus CELT encoding is contract-only: no transform encoder is implemented yet",
        ))
    }

    /// No samples are ever buffered by the contract encoder.
    pub fn flush(&mut self) -> Result<Vec<Vec<u8>>, CodecError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toc_byte_matches_celt_fullband_20ms() {
        let mono = OpusEncoderConfig::new(48_000, 1, 64_000);
        let stereo = OpusEncoderConfig::new(48_000, 2, 128_000);
        assert_eq!(mono.toc_byte(), 0xf8);
        assert_eq!(stereo.toc_byte(), 0xfc);
        assert_eq!(mono.frame_samples, 960);
    }

    #[test]
    fn configuration_validation_is_explicit() {
        assert!(OpusEncoderConfig::new(48_000, 2, 128_000)
            .validate()
            .is_ok());
        assert!(OpusEncoderConfig::new(44_100, 2, 128_000)
            .validate()
            .is_err());
        assert!(OpusEncoderConfig::new(48_000, 3, 128_000)
            .validate()
            .is_err());
        assert!(OpusEncoderConfig::new(48_000, 2, 4_000).validate().is_err());
        let mut fec = OpusEncoderConfig::new(48_000, 2, 64_000);
        fec.fec = true;
        assert!(fec.validate().is_ok());
        let mut odd_frame = OpusEncoderConfig::new(48_000, 2, 64_000);
        odd_frame.frame_samples = 480;
        assert!(odd_frame.validate().is_err());
    }

    #[test]
    fn encoder_reports_contract_only_instead_of_fake_packets() {
        let config = OpusEncoderConfig::new(48_000, 2, 128_000);
        let mut encoder = OpusEncoder::new(config).unwrap();
        assert_eq!(encoder.config().bitrate_bps, 128_000);
        let error = encoder
            .encode_s16le(&[0; 960 * 4], 0, 1, 48_000)
            .unwrap_err();
        assert!(matches!(error, CodecError::Unsupported(_)));
        assert!(encoder.flush().unwrap().is_empty());
    }
}
