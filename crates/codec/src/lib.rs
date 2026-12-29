#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod aac;
mod aac_tables;
pub mod audio;
pub mod bitstream;
pub mod color;
pub mod frame;
pub mod opus;
pub mod packet;
pub mod video;
pub use aac::{AacFrame, AacLcEncoder};
pub use frame::{AudioSampleFormat, PixelFormat, RawAudioBuffer, RawVideoFrame};
pub use opus::{OpusEncoder, OpusEncoderConfig};
pub use packet::{BitstreamFormat, EncodedPacket};

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CodecError {
    Invalid(&'static str),
    Unsupported(&'static str),
    InvalidBitstream(&'static str),
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => write!(f, "invalid codec configuration: {message}"),
            Self::Unsupported(message) => write!(f, "unsupported codec: {message}"),
            Self::InvalidBitstream(message) => write!(f, "invalid codec bitstream: {message}"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum VideoCodec {
    H264,
    H265,
    Av1,
    Vp9,
    RawRgba,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum AudioCodec {
    AacLc,
    Opus,
    Flac,
    PcmS16Le,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Codec {
    Video(VideoCodec),
    Audio(AudioCodec),
}

impl Codec {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Video(VideoCodec::H264) => "h264",
            Self::Video(VideoCodec::H265) => "h265",
            Self::Video(VideoCodec::Av1) => "av1",
            Self::Video(VideoCodec::Vp9) => "vp9",
            Self::Video(VideoCodec::RawRgba) => "raw-rgba",
            Self::Audio(AudioCodec::AacLc) => "aac-lc",
            Self::Audio(AudioCodec::Opus) => "opus",
            Self::Audio(AudioCodec::Flac) => "flac",
            Self::Audio(AudioCodec::PcmS16Le) => "pcm-s16le",
        }
    }

    pub const fn is_video(self) -> bool {
        matches!(self, Self::Video(_))
    }

    pub const fn is_audio(self) -> bool {
        matches!(self, Self::Audio(_))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum VideoProfile {
    H264Baseline,
    H264Main,
    H264High,
    H265Main,
    H265Main10,
    Av1Main,
    Av1High,
    Av1Professional,
    Vp9Profile0,
    Vp9Profile1,
    Vp9Profile2,
    Vp9Profile3,
    Raw,
}

impl VideoProfile {
    pub const fn for_codec(codec: VideoCodec) -> Self {
        match codec {
            VideoCodec::H264 => Self::H264High,
            VideoCodec::H265 => Self::H265Main,
            VideoCodec::Av1 => Self::Av1Main,
            VideoCodec::Vp9 => Self::Vp9Profile0,
            VideoCodec::RawRgba => Self::Raw,
        }
    }

    pub const fn codec(self) -> VideoCodec {
        match self {
            Self::H264Baseline | Self::H264Main | Self::H264High => VideoCodec::H264,
            Self::H265Main | Self::H265Main10 => VideoCodec::H265,
            Self::Av1Main | Self::Av1High | Self::Av1Professional => VideoCodec::Av1,
            Self::Vp9Profile0 | Self::Vp9Profile1 | Self::Vp9Profile2 | Self::Vp9Profile3 => {
                VideoCodec::Vp9
            }
            Self::Raw => VideoCodec::RawRgba,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::H264Baseline => "baseline",
            Self::H264Main => "main",
            Self::H264High => "high",
            Self::H265Main => "main",
            Self::H265Main10 => "main10",
            Self::Av1Main => "main",
            Self::Av1High => "high",
            Self::Av1Professional => "professional",
            Self::Vp9Profile0 => "profile0",
            Self::Vp9Profile1 => "profile1",
            Self::Vp9Profile2 => "profile2",
            Self::Vp9Profile3 => "profile3",
            Self::Raw => "raw",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ChromaSubsampling {
    Monochrome,
    Yuv420,
    Yuv422,
    Yuv444,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct FrameRate {
    pub numerator: u32,
    pub denominator: u32,
}

impl FrameRate {
    pub const fn new(numerator: u32, denominator: u32) -> Self {
        Self {
            numerator,
            denominator,
        }
    }

    pub const fn fps(numerator: u32) -> Self {
        Self {
            numerator,
            denominator: 1,
        }
    }

    pub fn as_f64(self) -> f64 {
        f64::from(self.numerator) / f64::from(self.denominator.max(1))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VideoParameters {
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    pub profile: VideoProfile,
    pub level: u16,
    pub bit_depth: u8,
    pub chroma: ChromaSubsampling,
    pub bitrate_kbps: u32,
    pub max_b_frames: u8,
}

impl VideoParameters {
    pub fn new(codec: VideoCodec, width: u32, height: u32, frame_rate: FrameRate) -> Self {
        let profile = VideoProfile::for_codec(codec);
        let level = match codec {
            VideoCodec::H264 => 41,
            VideoCodec::H265 => 120,
            VideoCodec::Av1 => 8,
            VideoCodec::Vp9 => 41,
            VideoCodec::RawRgba => 0,
        };
        Self {
            codec,
            width,
            height,
            frame_rate,
            profile,
            level,
            bit_depth: 8,
            chroma: ChromaSubsampling::Yuv420,
            bitrate_kbps: 6_000,
            max_b_frames: 0,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AudioParameters {
    pub codec: AudioCodec,
    pub sample_rate: u32,
    pub channels: u16,
    pub bitrate_bps: u32,
}

impl AudioParameters {
    pub fn new(codec: AudioCodec, sample_rate: u32, channels: u16) -> Self {
        Self {
            codec,
            sample_rate,
            channels,
            bitrate_bps: 160_000,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CodecConfig {
    pub codec: Codec,
    pub video: Option<VideoParameters>,
    pub audio: Option<AudioParameters>,
    /// Container-ready decoder configuration: avcC, hvcC, av1C, vpcC,
    /// AudioSpecificConfig, OpusHead or FLAC metadata.
    pub codec_private: Vec<u8>,
    /// Bitstream headers needed before media packets (Annex-B parameter sets,
    /// AV1 sequence header OBU, OpusTags, ...).
    pub bitstream_header: Vec<u8>,
}

impl CodecConfig {
    pub fn video(parameters: VideoParameters) -> Result<Self, CodecError> {
        video::video_config(parameters)
    }

    pub fn audio(parameters: AudioParameters) -> Result<Self, CodecError> {
        audio::audio_config(parameters)
    }

    pub fn codec_string(&self) -> String {
        match self.codec {
            Codec::Video(VideoCodec::H264) => {
                let video = self.video.as_ref();
                let profile = match video.map(|item| item.profile) {
                    Some(VideoProfile::H264Baseline) => 66,
                    Some(VideoProfile::H264Main) => 77,
                    _ => 100,
                };
                let level = video.map(|item| item.level).unwrap_or(41);
                alloc::format!("avc1.{profile:02x}00{level:02x}")
            }
            Codec::Video(VideoCodec::H265) => {
                let video = self.video.as_ref();
                let profile = match video.map(|item| item.profile) {
                    Some(VideoProfile::H265Main10) => 2,
                    _ => 1,
                };
                let level = video.map(|item| item.level).unwrap_or(120);
                alloc::format!("hvc1.{profile}.6.L{level}.B0")
            }
            Codec::Video(VideoCodec::Av1) => {
                let video = self.video.as_ref();
                let profile = match video.map(|item| item.profile) {
                    Some(VideoProfile::Av1High) => 1,
                    Some(VideoProfile::Av1Professional) => 2,
                    _ => 0,
                };
                let level = video.map(|item| item.level).unwrap_or(8);
                let depth = video.map(|item| item.bit_depth).unwrap_or(8);
                alloc::format!("av01.{profile}.{level:02}M.{depth:02}")
            }
            Codec::Video(VideoCodec::Vp9) => {
                let video = self.video.as_ref();
                let profile = match video.map(|item| item.profile) {
                    Some(VideoProfile::Vp9Profile1) => 1,
                    Some(VideoProfile::Vp9Profile2) => 2,
                    Some(VideoProfile::Vp9Profile3) => 3,
                    _ => 0,
                };
                let level = video.map(|item| item.level).unwrap_or(41);
                let depth = video.map(|item| item.bit_depth).unwrap_or(8);
                alloc::format!("vp09.{profile:02}.{level:02}.{depth:02}")
            }
            Codec::Video(VideoCodec::RawRgba) => "raw-rgba".into(),
            Codec::Audio(AudioCodec::AacLc) => "mp4a.40.2".into(),
            Codec::Audio(AudioCodec::Opus) => "opus".into(),
            Codec::Audio(AudioCodec::Flac) => "flac".into(),
            Codec::Audio(AudioCodec::PcmS16Le) => "pcm-s16le".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_names_and_profiles_are_stable() {
        assert_eq!(Codec::Video(VideoCodec::H264).name(), "h264");
        assert!(Codec::Video(VideoCodec::Av1).is_video());
        assert!(Codec::Audio(AudioCodec::Opus).is_audio());
        assert_eq!(
            VideoProfile::for_codec(VideoCodec::H265).codec(),
            VideoCodec::H265
        );
        assert_eq!(VideoProfile::Vp9Profile2.name(), "profile2");
    }

    #[test]
    fn codec_strings_cover_requested_families() {
        for codec in [
            VideoCodec::H264,
            VideoCodec::H265,
            VideoCodec::Av1,
            VideoCodec::Vp9,
        ] {
            let config =
                CodecConfig::video(VideoParameters::new(codec, 1920, 1080, FrameRate::fps(60)))
                    .unwrap();
            assert!(!config.codec_string().is_empty());
            assert!(!config.codec_private.is_empty());
        }
    }
}
