//! Internal audio engine for LiuCast.
//!
//! Everything in this crate is pure Rust with no external dependencies and no
//! allocations on the real-time path once buffers have been warmed up:
//!
//! - [`AudioRing`]: bounded interleaved S16 ring buffer that drops the oldest
//!   samples on overflow instead of growing.
//! - [`AudioMixer`]: multi-source mixer with per-source gain/mute that mixes
//!   into caller-provided reusable buffers.
//! - [`DriftResampler`]: linear-interpolation resampler driven by a monotonic
//!   clock estimate. It cancels capture-clock drift (ALSA/PipeWire) against
//!   the shared `1/1_000_000_000` timeline so 1-hour streams keep A/V sync.
//! - [`dsp`]: per-channel gain, soft limiter, noise gate and sidechain
//!   ducking nodes operating on `f32` interleaved samples in place.
//! - [`AudioPipeline`]: mixes capture buffers, resamples/drift-corrects them,
//!   runs the DSP chain and emits a reusable [`RawAudioBuffer`] stamped in
//!   nanoseconds.

#![forbid(unsafe_code)]

pub mod dsp;
pub mod mixer;
pub mod pipeline;
pub mod resample;
pub mod ring;

use std::fmt;

use liucast_codec::RawAudioBuffer;

pub use dsp::{
    DspChain, DspSettings, Gain, NoiseGate, NoiseGateConfig, SidechainDucker,
    SidechainDuckerConfig, SoftLimiter, MAX_CHANNELS,
};
pub use mixer::AudioMixer;
pub use pipeline::{AudioPipeline, AudioPipelineConfig, PipelineStats};
pub use resample::{DriftResampler, ResampleStats};
pub use ring::AudioRing;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AudioError {
    InvalidConfig(String),
    UnknownSource,
    InvalidBuffer(&'static str),
}

impl fmt::Display for AudioError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => {
                write!(formatter, "invalid audio configuration: {message}")
            }
            Self::UnknownSource => write!(formatter, "unknown audio mixer source"),
            Self::InvalidBuffer(message) => write!(formatter, "invalid audio buffer: {message}"),
        }
    }
}

impl std::error::Error for AudioError {}

/// Empty PCM S16_LE buffer that reuses its `Vec<u8>` allocation across calls.
pub fn reusable_audio_buffer(
    sample_rate: u32,
    channels: u16,
    capacity_bytes: usize,
) -> RawAudioBuffer {
    RawAudioBuffer {
        sample_rate,
        channels,
        format: liucast_codec::AudioSampleFormat::PcmS16Le,
        pts: 0,
        timebase_num: 1,
        timebase_den: 1_000_000_000,
        data: Vec::with_capacity(capacity_bytes),
    }
}
