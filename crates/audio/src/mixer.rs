//! Multi-source mixer with bounded rings and reusable output buffers.
//!
//! The hot path ([`AudioMixer::mix_f32_into`] / [`AudioMixer::mix_s16le_into`])
//! never allocates once the internal scratch buffer has reached the requested
//! block size. Sources store interleaved S16 samples in fixed-capacity rings
//! that drop the oldest samples on overflow, so a slow consumer can never grow
//! memory or block the capture thread.

use std::collections::BTreeMap;

use crate::dsp::{SidechainDucker, MAX_CHANNELS};
use crate::{AudioError, AudioRing};

struct MixerSource {
    volume: f32,
    muted: bool,
    ring: AudioRing,
}

pub struct AudioMixer {
    sample_rate: u32,
    channels: usize,
    capacity_frames: usize,
    sources: BTreeMap<u64, MixerSource>,
    scratch: Vec<f32>,
    key_frame: [f32; MAX_CHANNELS],
    mixed_frames: u64,
}

impl AudioMixer {
    /// Creates a mixer for interleaved S16 sources. `capacity_frames` bounds
    /// each source ring (dropping oldest on overflow).
    pub fn new(
        sample_rate: u32,
        channels: u16,
        capacity_frames: usize,
    ) -> Result<Self, AudioError> {
        if sample_rate == 0 || channels == 0 {
            return Err(AudioError::InvalidConfig(
                "mixer sample rate and channels must be non-zero".into(),
            ));
        }
        if usize::from(channels) > MAX_CHANNELS {
            return Err(AudioError::InvalidConfig(format!(
                "mixer supports at most {MAX_CHANNELS} channels"
            )));
        }
        let capacity_frames = capacity_frames.max(16);
        Ok(Self {
            sample_rate,
            channels: usize::from(channels),
            capacity_frames,
            sources: BTreeMap::new(),
            scratch: Vec::with_capacity(capacity_frames * usize::from(channels)),
            key_frame: [0.0; MAX_CHANNELS],
            mixed_frames: 0,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn source_count(&self) -> usize {
        self.sources.len()
    }

    pub fn mixed_frames(&self) -> u64 {
        self.mixed_frames
    }

    pub fn add_source(&mut self, id: u64, volume: f32, muted: bool) -> Result<(), AudioError> {
        if self.sources.contains_key(&id) {
            return Err(AudioError::InvalidConfig(
                "mixer source already exists".into(),
            ));
        }
        self.sources.insert(
            id,
            MixerSource {
                volume: volume.clamp(0.0, 4.0),
                muted,
                ring: AudioRing::with_capacity(self.capacity_frames * self.channels),
            },
        );
        Ok(())
    }

    pub fn set_volume(&mut self, id: u64, volume: f32) -> Result<(), AudioError> {
        let source = self.sources.get_mut(&id).ok_or(AudioError::UnknownSource)?;
        source.volume = volume.clamp(0.0, 4.0);
        Ok(())
    }

    pub fn set_muted(&mut self, id: u64, muted: bool) -> Result<(), AudioError> {
        let source = self.sources.get_mut(&id).ok_or(AudioError::UnknownSource)?;
        source.muted = muted;
        Ok(())
    }

    pub fn volume(&self, id: u64) -> Option<f32> {
        self.sources.get(&id).map(|source| source.volume)
    }

    pub fn is_muted(&self, id: u64) -> Option<bool> {
        self.sources.get(&id).map(|source| source.muted)
    }

    pub fn push_s16(&mut self, id: u64, samples: &[i16]) -> Result<(), AudioError> {
        if !samples.len().is_multiple_of(self.channels) {
            return Err(AudioError::InvalidBuffer(
                "interleaved sample count must be divisible by channel count",
            ));
        }
        let source = self.sources.get_mut(&id).ok_or(AudioError::UnknownSource)?;
        for sample in samples {
            source.ring.push(*sample);
        }
        Ok(())
    }

    /// Pushes interleaved S16_LE bytes into a source ring without an
    /// intermediate allocation. Drops the oldest samples when the ring is full.
    pub fn push_s16le(&mut self, id: u64, bytes: &[u8]) -> Result<(), AudioError> {
        if !bytes.len().is_multiple_of(2) {
            return Err(AudioError::InvalidBuffer(
                "S16_LE PCM byte count must be even",
            ));
        }
        let sample_count = bytes.len() / 2;
        if !sample_count.is_multiple_of(self.channels) {
            return Err(AudioError::InvalidBuffer(
                "interleaved sample count must be divisible by channel count",
            ));
        }
        let source = self.sources.get_mut(&id).ok_or(AudioError::UnknownSource)?;
        source.ring.push_s16le(bytes);
        Ok(())
    }

    /// Total dropped samples across all sources (ring overflow).
    pub fn dropped_samples(&self) -> u64 {
        self.sources
            .values()
            .map(|source| source.ring.dropped())
            .sum()
    }

    pub fn buffered_frames(&self, id: u64) -> Option<usize> {
        self.sources
            .get(&id)
            .map(|source| source.ring.len() / self.channels)
    }

    /// Largest number of buffered frames across all sources.
    pub fn buffered_frames_max(&self) -> usize {
        self.sources
            .values()
            .map(|source| source.ring.len() / self.channels)
            .max()
            .unwrap_or(0)
    }

    /// Shared mixing loop. `scale` is `1.0 / 32768.0` for normalized output
    /// or `1.0` for raw i16-unit output (used by the S16_LE entry points so
    /// clamping matches integer semantics exactly).
    fn mix_internal(
        &mut self,
        frames: usize,
        key_id: Option<u64>,
        ducker: Option<&mut SidechainDucker>,
        out: &mut Vec<f32>,
        scale: f32,
    ) -> Result<(), AudioError> {
        let channels = self.channels;
        let total = frames
            .checked_mul(channels)
            .ok_or(AudioError::InvalidBuffer("mixed output size overflow"))?;
        out.clear();
        out.resize(total, 0.0);
        let key_id = key_id.filter(|id| self.sources.contains_key(id));
        let mut ducker = ducker;
        for frame in 0..frames {
            let base = frame * channels;
            let mut key_peak = 0.0_f32;
            if let Some(id) = key_id {
                let source = self.sources.get_mut(&id).expect("key source checked above");
                for slot in self.key_frame.iter_mut().take(channels) {
                    let sample = if source.muted {
                        let _ = source.ring.skip(1);
                        0_i16
                    } else {
                        source.ring.pop().unwrap_or(0)
                    };
                    let scaled = f32::from(sample) * source.volume;
                    *slot = scaled * scale;
                    // Key peak is always normalized to 0..=1 so the ducker
                    // threshold means the same in both output scales.
                    key_peak = key_peak.max((scaled / 32_768.0).abs());
                }
            }
            let duck_gain = match ducker.as_deref_mut() {
                Some(ducker) if key_id.is_some() => ducker.frame_gain(key_peak),
                _ => 1.0,
            };
            for (id, source) in self.sources.iter_mut() {
                if Some(*id) == key_id {
                    for channel in 0..channels {
                        out[base + channel] += self.key_frame[channel];
                    }
                    continue;
                }
                if source.muted {
                    let _ = source.ring.skip(channels);
                    continue;
                }
                for channel in 0..channels {
                    if let Some(sample) = source.ring.pop() {
                        out[base + channel] +=
                            f32::from(sample) * scale * source.volume * duck_gain;
                    }
                }
            }
        }
        self.mixed_frames = self.mixed_frames.saturating_add(frames as u64);
        Ok(())
    }

    /// Mixes `frames` frames into normalized interleaved `f32` samples
    /// (`-1.0..=1.0`). Missing samples are treated as silence; `out` is reused
    /// (no allocation once it has capacity for `frames * channels`).
    pub fn mix_f32_into(&mut self, frames: usize, out: &mut Vec<f32>) -> Result<(), AudioError> {
        self.mix_internal(frames, None, None, out, 1.0 / 32_768.0)
    }

    /// Mixes `frames` frames with optional sidechain ducking. When `key_id`
    /// names a source, its peak level per frame drives `ducker`, which lowers
    /// the gain of every other source (music/system) while the key (mic)
    /// speaks. The key source itself is never ducked.
    pub fn mix_with_sidechain_into(
        &mut self,
        frames: usize,
        key_id: Option<u64>,
        ducker: Option<&mut SidechainDucker>,
        out: &mut Vec<f32>,
    ) -> Result<(), AudioError> {
        self.mix_internal(frames, key_id, ducker, out, 1.0 / 32_768.0)
    }

    /// Mixes `frames` frames to interleaved S16_LE bytes with hard clipping at
    /// the i16 range (same semantics as the original capture mixer). Reuses
    /// `out` and the internal scratch buffer (no steady-state allocation).
    pub fn mix_s16le_into(&mut self, frames: usize, out: &mut Vec<u8>) -> Result<(), AudioError> {
        self.mix_s16le_with_sidechain_into(frames, None, None, out)
    }

    /// Same as [`Self::mix_s16le_into`] but with sidechain ducking.
    pub fn mix_s16le_with_sidechain_into(
        &mut self,
        frames: usize,
        key_id: Option<u64>,
        ducker: Option<&mut SidechainDucker>,
        out: &mut Vec<u8>,
    ) -> Result<(), AudioError> {
        let mut scratch = std::mem::take(&mut self.scratch);
        let result = self.mix_internal(frames, key_id, ducker, &mut scratch, 1.0);
        if result.is_ok() {
            out.clear();
            out.reserve(scratch.len() * 2);
            for sample in &scratch {
                let quantized = sample.clamp(-32_768.0, 32_767.0) as i16;
                out.extend_from_slice(&quantized.to_le_bytes());
            }
        }
        self.scratch = scratch;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s16(bytes: &[u8]) -> Vec<i16> {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect()
    }

    #[test]
    fn merges_sources_with_volume_mute_and_hard_clip() {
        let mut mixer = AudioMixer::new(48_000, 1, 64).unwrap();
        mixer.add_source(1, 1.0, false).unwrap();
        mixer.add_source(2, 0.5, false).unwrap();
        mixer.push_s16(1, &[30_000, -30_000, 10_000]).unwrap();
        mixer.push_s16(2, &[30_000, -30_000, 10_000]).unwrap();
        let mut bytes = Vec::new();
        mixer.mix_s16le_into(3, &mut bytes).unwrap();
        assert_eq!(s16(&bytes), [i16::MAX, i16::MIN, 15_000]);
        mixer.set_muted(1, true).unwrap();
        mixer.push_s16(1, &[1_000]).unwrap();
        mixer.mix_s16le_into(1, &mut bytes).unwrap();
        assert_eq!(s16(&bytes), [0]);
        assert_eq!(mixer.dropped_samples(), 0);
    }

    #[test]
    fn ring_overflow_drops_oldest_and_is_counted() {
        let mut mixer = AudioMixer::new(48_000, 1, 16).unwrap();
        mixer.add_source(1, 1.0, false).unwrap();
        mixer.push_s16(1, &[1_i16; 40]).unwrap();
        assert!(mixer.dropped_samples() >= 24, "{}", mixer.dropped_samples());
        assert_eq!(mixer.buffered_frames(1), Some(16));
        let mut out = Vec::new();
        mixer.mix_f32_into(16, &mut out).unwrap();
        assert!(out
            .iter()
            .all(|sample| (*sample - 1.0 / 32_768.0).abs() < 1e-9));
    }

    #[test]
    fn hot_path_reuses_buffers_after_warmup() {
        let mut mixer = AudioMixer::new(48_000, 2, 2_048).unwrap();
        mixer.add_source(1, 1.0, false).unwrap();
        let mut f32_out = Vec::new();
        let mut bytes = Vec::new();
        let block = [0_i16; 960 * 2];
        for _ in 0..3 {
            mixer.push_s16(1, &block).unwrap();
            mixer.mix_f32_into(960, &mut f32_out).unwrap();
            mixer.mix_s16le_into(960, &mut bytes).unwrap();
        }
        let f32_capacity = f32_out.capacity();
        let bytes_capacity = bytes.capacity();
        for _ in 0..10 {
            mixer.push_s16(1, &block).unwrap();
            mixer.mix_f32_into(960, &mut f32_out).unwrap();
            mixer.mix_s16le_into(960, &mut bytes).unwrap();
        }
        assert_eq!(f32_out.capacity(), f32_capacity);
        assert_eq!(bytes.capacity(), bytes_capacity);
        assert!(f32_capacity >= 960 * 2);
        assert!(bytes_capacity >= 960 * 2 * 2);
    }

    #[test]
    fn sidechain_ducks_other_sources_when_key_is_loud() {
        let mut mixer = AudioMixer::new(48_000, 1, 4_096).unwrap();
        mixer.add_source(1, 1.0, false).unwrap(); // mic (key)
        mixer.add_source(2, 1.0, false).unwrap(); // music
        let mut ducker = SidechainDucker::new(
            48_000,
            crate::SidechainDuckerConfig {
                threshold: 0.1,
                depth_db: 12.0,
                attack_ms: 0.1,
                release_ms: 0.1,
            },
        );
        let frames = 256;
        mixer.push_s16(1, &vec![20_000_i16; frames]).unwrap();
        mixer.push_s16(2, &vec![10_000_i16; frames]).unwrap();
        let mut out = Vec::new();
        mixer
            .mix_with_sidechain_into(frames, Some(1), Some(&mut ducker), &mut out)
            .unwrap();
        // The key source is never ducked and the music is attenuated ~12 dB.
        let mic_expected = 20_000.0 / 32_768.0;
        let music_expected = 10_000.0 / 32_768.0 * 10.0_f32.powf(-12.0 / 20.0);
        let total = out[frames - 1];
        assert!(
            (total - (mic_expected + music_expected)).abs() < 0.004,
            "total={total} expected={}",
            mic_expected + music_expected
        );
        mixer.push_s16(1, &vec![0_i16; frames]).unwrap();
        mixer.push_s16(2, &vec![10_000_i16; frames]).unwrap();
        let mut out = Vec::new();
        mixer
            .mix_with_sidechain_into(frames, Some(1), Some(&mut ducker), &mut out)
            .unwrap();
        let recovered = out[frames - 1];
        assert!(
            (recovered - 10_000.0 / 32_768.0).abs() < 0.005,
            "recovered={recovered}"
        );
    }

    #[test]
    fn validates_channel_alignment_and_unknown_sources() {
        let mut mixer = AudioMixer::new(48_000, 2, 64).unwrap();
        mixer.add_source(1, 1.0, false).unwrap();
        assert!(mixer.push_s16(1, &[1, 2, 3]).is_err());
        assert!(mixer.push_s16le(1, &[0, 1, 2]).is_err());
        assert!(matches!(
            mixer.push_s16(9, &[1, 2]),
            Err(AudioError::UnknownSource)
        ));
        assert!(matches!(
            mixer.set_volume(9, 1.0),
            Err(AudioError::UnknownSource)
        ));
        assert!(AudioMixer::new(0, 2, 64).is_err());
        assert!(AudioMixer::new(48_000, 0, 64).is_err());
        assert!(AudioMixer::new(48_000, 9, 64).is_err());
    }
}
