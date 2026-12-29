//! Lightweight in-place DSP nodes.
//!
//! All processing works on interleaved `f32` samples (range `-1.0..=1.0`) and
//! never allocates. Sample rates and time constants are expressed in seconds
//! and converted once at construction, so per-sample work is a few multiplies
//! and compares.

use std::f32::consts::PI;

/// Maximum number of interleaved channels any node handles.
pub const MAX_CHANNELS: usize = 8;

/// Per-channel linear gain with a short de-click ramp.
#[derive(Clone, Debug)]
pub struct Gain {
    gain: [f32; MAX_CHANNELS],
    target: [f32; MAX_CHANNELS],
    ramp_step: f32,
}

impl Gain {
    pub fn new(_channels: usize, sample_rate: u32, ramp_ms: f32) -> Self {
        let frames = (sample_rate as f32 * ramp_ms.max(0.0) / 1_000.0).max(1.0);
        Self {
            gain: [1.0; MAX_CHANNELS],
            target: [1.0; MAX_CHANNELS],
            ramp_step: 1.0 / frames,
        }
    }

    /// Sets the linear gain for one channel (clamped to 0..=8). Changes ramp at
    /// the configured rate to avoid clicks.
    pub fn set_channel_gain(&mut self, channel: usize, gain: f32) {
        if channel < MAX_CHANNELS {
            self.target[channel] = gain.clamp(0.0, 8.0);
        }
    }

    /// Sets the same linear gain for the first `channels` channels.
    pub fn set_all_gains(&mut self, channels: usize, gain: f32) {
        let gain = gain.clamp(0.0, 8.0);
        for target in self.target.iter_mut().take(channels.min(MAX_CHANNELS)) {
            *target = gain;
        }
    }

    pub fn channel_gain(&self, channel: usize) -> f32 {
        self.gain.get(channel).copied().unwrap_or(1.0)
    }

    pub fn process(&mut self, samples: &mut [f32], channels: usize) {
        let channels = channels.clamp(1, MAX_CHANNELS);
        for frame in samples.chunks_exact_mut(channels) {
            for (index, sample) in frame.iter_mut().enumerate() {
                let current = &mut self.gain[index];
                let delta = self.target[index] - *current;
                if delta.abs() <= self.ramp_step {
                    *current = self.target[index];
                } else {
                    *current += self.ramp_step.copysign(delta);
                }
                *sample *= *current;
            }
        }
    }
}

/// Anti-clipping soft limiter.
///
/// Below `knee` the signal is untouched (transparent for normal levels). Above
/// the knee, a `tanh` curve asymptotically approaches `ceiling`, so a gain
/// boost or summed sources can never produce hard-clipped samples.
#[derive(Clone, Debug)]
pub struct SoftLimiter {
    knee: f32,
    ceiling: f32,
    headroom: f32,
    enabled: bool,
}

impl SoftLimiter {
    /// `knee` is where limiting starts, `ceiling` is the hard maximum output.
    pub fn new(knee: f32, ceiling: f32) -> Self {
        let knee = knee.clamp(0.05, 0.999);
        let ceiling = ceiling.clamp(knee + 0.001, 1.0);
        Self {
            knee,
            ceiling,
            headroom: ceiling - knee,
            enabled: true,
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn knee(&self) -> f32 {
        self.knee
    }

    pub fn ceiling(&self) -> f32 {
        self.ceiling
    }

    #[inline]
    fn shape(&self, sample: f32) -> f32 {
        let magnitude = sample.abs();
        if magnitude <= self.knee {
            return sample;
        }
        let compressed =
            self.knee + self.headroom * ((magnitude - self.knee) / self.headroom).tanh();
        compressed.copysign(sample)
    }

    /// Processes interleaved samples in place. Guarantees `|output| <= ceiling`.
    pub fn process(&mut self, samples: &mut [f32]) {
        if !self.enabled {
            return;
        }
        for sample in samples {
            *sample = self.shape(*sample);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoiseGateConfig {
    /// Level below which the gate closes.
    pub threshold: f32,
    /// Level above which the gate opens (must be >= threshold).
    pub hysteresis: f32,
    /// Time to open, in milliseconds.
    pub attack_ms: f32,
    /// Time to close, in milliseconds.
    pub release_ms: f32,
    /// Floor gain applied when closed (`0.0` is full mute).
    pub floor: f32,
}

impl Default for NoiseGateConfig {
    fn default() -> Self {
        Self {
            threshold: 0.012,
            hysteresis: 0.012,
            attack_ms: 2.0,
            release_ms: 120.0,
            floor: 0.0,
        }
    }
}

/// Envelope-following noise gate with hysteresis and smooth attack/release.
#[derive(Clone, Debug)]
pub struct NoiseGate {
    config: NoiseGateConfig,
    attack_step: f32,
    release_step: f32,
    envelope: f32,
    open: bool,
    gain: f32,
    enabled: bool,
}

impl NoiseGate {
    pub fn new(sample_rate: u32, config: NoiseGateConfig) -> Self {
        let attack_frames = (sample_rate as f32 * config.attack_ms.max(0.1) / 1_000.0).max(1.0);
        let release_frames = (sample_rate as f32 * config.release_ms.max(0.1) / 1_000.0).max(1.0);
        Self {
            config,
            attack_step: 1.0 / attack_frames,
            release_step: 1.0 / release_frames,
            envelope: 0.0,
            open: false,
            gain: 0.0,
            enabled: true,
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn gain(&self) -> f32 {
        self.gain
    }

    /// Processes interleaved samples in place. The envelope is tracked on the
    /// peak across channels per frame so stereo channels open together.
    pub fn process(&mut self, samples: &mut [f32], channels: usize) {
        if !self.enabled {
            return;
        }
        let channels = channels.clamp(1, MAX_CHANNELS);
        let threshold = self.config.threshold;
        let open_threshold = threshold + self.config.hysteresis.max(0.0);
        for frame in samples.chunks_exact_mut(channels) {
            let frame_peak = frame
                .iter()
                .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
            if !self.open && frame_peak >= open_threshold {
                self.open = true;
            } else if self.open && frame_peak <= threshold {
                self.open = false;
            }
            let target = if self.open {
                1.0
            } else {
                self.config.floor.clamp(0.0, 1.0)
            };
            let step = if target > self.gain {
                self.attack_step
            } else {
                self.release_step
            };
            let delta = target - self.gain;
            if delta.abs() <= step {
                self.gain = target;
            } else {
                self.gain += step.copysign(delta);
            }
            self.envelope = frame_peak;
            for sample in frame {
                *sample *= self.gain;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SidechainDuckerConfig {
    /// Level of the key signal above which ducking starts.
    pub threshold: f32,
    /// Reduction in dB applied to the target while keyed (positive value).
    pub depth_db: f32,
    /// Time to duck, in milliseconds.
    pub attack_ms: f32,
    /// Time to recover, in milliseconds.
    pub release_ms: f32,
}

impl Default for SidechainDuckerConfig {
    fn default() -> Self {
        Self {
            threshold: 0.05,
            depth_db: 10.0,
            attack_ms: 40.0,
            release_ms: 350.0,
        }
    }
}

/// Sidechain ducker: lowers a target bus (usually music) while a key signal
/// (the microphone) is above the threshold.
///
/// The key is provided as a peak envelope (`key_level` in 0..=1) per frame, so
/// the caller can feed a pre-mixed mic level or a dedicated bus without
/// allocating a second buffer.
#[derive(Clone, Debug)]
pub struct SidechainDucker {
    config: SidechainDuckerConfig,
    attack_step: f32,
    release_step: f32,
    /// Current attenuation in dB (>= 0).
    reduction_db: f32,
    enabled: bool,
}

impl SidechainDucker {
    pub fn new(sample_rate: u32, config: SidechainDuckerConfig) -> Self {
        let attack_frames = (sample_rate as f32 * config.attack_ms.max(0.1) / 1_000.0).max(1.0);
        let release_frames = (sample_rate as f32 * config.release_ms.max(0.1) / 1_000.0).max(1.0);
        Self {
            config,
            attack_step: 1.0 / attack_frames,
            release_step: 1.0 / release_frames,
            reduction_db: 0.0,
            enabled: true,
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn reduction_db(&self) -> f32 {
        self.reduction_db
    }

    /// Advances the ducker envelope for one frame given the key peak level and
    /// returns the linear gain to apply to the target frame.
    #[inline]
    pub fn frame_gain(&mut self, key_peak: f32) -> f32 {
        if !self.enabled {
            return 1.0;
        }
        let target_db = if key_peak >= self.config.threshold {
            self.config.depth_db.clamp(0.0, 60.0)
        } else {
            0.0
        };
        let step = if target_db > self.reduction_db {
            self.attack_step * self.config.depth_db.max(0.001)
        } else {
            self.release_step * self.config.depth_db.max(0.001)
        };
        let delta = target_db - self.reduction_db;
        if delta.abs() <= step {
            self.reduction_db = target_db;
        } else {
            self.reduction_db += step.copysign(delta);
        }
        if self.reduction_db <= 0.0 {
            1.0
        } else {
            10.0_f32.powf(-self.reduction_db / 20.0)
        }
    }

    /// Applies ducking to `target` using per-frame key peaks from `key_peaks`
    /// (one value per frame, non-interleaved). Both slices are borrowed, no
    /// allocation happens.
    pub fn process_interleaved(
        &mut self,
        target: &mut [f32],
        channels: usize,
        key_peaks: &[f32],
    ) -> Result<(), &'static str> {
        let channels = channels.clamp(1, MAX_CHANNELS);
        let frames = target.len() / channels;
        if key_peaks.len() < frames {
            return Err("sidechain key buffer is shorter than target frames");
        }
        for (frame, key) in target.chunks_exact_mut(channels).zip(key_peaks.iter()) {
            let gain = self.frame_gain(*key);
            for sample in frame {
                *sample *= gain;
            }
        }
        Ok(())
    }
}

/// Full DSP chain configuration applied to the mixed bus.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DspSettings {
    pub gain: f32,
    pub limiter_enabled: bool,
    pub limiter_knee: f32,
    pub limiter_ceiling: f32,
    pub gate: Option<NoiseGateConfig>,
    pub ducker: Option<SidechainDuckerConfig>,
}

impl Default for DspSettings {
    fn default() -> Self {
        Self {
            gain: 1.0,
            limiter_enabled: true,
            limiter_knee: 0.80,
            limiter_ceiling: 0.99,
            gate: None,
            ducker: None,
        }
    }
}

/// Ordered chain: gain -> gate -> limiter (target limiter keeps peaks finite
/// even after high gain).
#[derive(Clone, Debug)]
pub struct DspChain {
    gain: Gain,
    gate: Option<NoiseGate>,
    limiter: SoftLimiter,
    ducker: Option<SidechainDucker>,
    channels: usize,
}

impl DspChain {
    pub fn new(sample_rate: u32, channels: usize, settings: DspSettings) -> Self {
        let channels = channels.clamp(1, MAX_CHANNELS);
        let mut gain = Gain::new(channels, sample_rate, 10.0);
        gain.set_all_gains(channels, settings.gain);
        Self {
            gain,
            gate: settings
                .gate
                .map(|config| NoiseGate::new(sample_rate, config)),
            limiter: SoftLimiter::new(settings.limiter_knee, settings.limiter_ceiling),
            ducker: settings
                .ducker
                .map(|config| SidechainDucker::new(sample_rate, config)),
            channels,
        }
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn gain_mut(&mut self) -> &mut Gain {
        &mut self.gain
    }

    pub fn limiter_mut(&mut self) -> &mut SoftLimiter {
        &mut self.limiter
    }

    pub fn gate_mut(&mut self) -> Option<&mut NoiseGate> {
        self.gate.as_mut()
    }

    pub fn ducker_mut(&mut self) -> Option<&mut SidechainDucker> {
        self.ducker.as_mut()
    }

    /// Runs gain, gate, limiter in place over the interleaved buffer.
    pub fn process(&mut self, samples: &mut [f32]) {
        self.gain.process(samples, self.channels);
        if let Some(gate) = self.gate.as_mut() {
            gate.process(samples, self.channels);
        }
        self.limiter.process(samples);
    }

    /// Runs the chain with sidechain ducking applied from `key_peaks` when a
    /// ducker is configured.
    pub fn process_with_key(&mut self, samples: &mut [f32], key_peaks: &[f32]) {
        self.process(samples);
        if let Some(ducker) = self.ducker.as_mut() {
            let _ = ducker.process_interleaved(samples, self.channels, key_peaks);
        }
    }
}

/// Converts interleaved S16 samples to the `f32` normalized domain in place
/// over a caller-provided buffer (no allocation). Returns the number of frames
/// written.
pub fn s16_to_f32_into(samples: &[i16], out: &mut Vec<f32>) {
    out.clear();
    out.reserve(samples.len());
    for sample in samples {
        out.push(f32::from(*sample) / 32_768.0);
    }
}

/// Converts normalized `f32` samples back to interleaved S16_LE bytes,
/// reusing the destination `Vec<u8>` (cleared, capacity preserved).
pub fn f32_to_s16le_into(samples: &[f32], out: &mut Vec<u8>) {
    out.clear();
    out.reserve(samples.len() * 2);
    for sample in samples {
        let scaled = (*sample * 32_767.0).clamp(-32_768.0, 32_767.0) as i16;
        out.extend_from_slice(&scaled.to_le_bytes());
    }
}

/// Returns the peak absolute sample of an interleaved slice (useful for
/// meters and tests). Tiny, branchless-friendly reduction.
pub fn peak_level(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
}

/// Returns the RMS level of an interleaved slice.
pub fn rms_level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f32 = samples.iter().map(|sample| sample * sample).sum();
    (sum / samples.len() as f32).sqrt()
}

/// Generates a sine wave into an existing `f32` buffer (test/utility helper).
pub fn sine_into(
    frequency: f32,
    sample_rate: u32,
    channels: usize,
    frames: usize,
    out: &mut Vec<f32>,
) {
    out.clear();
    out.reserve(frames * channels);
    let phase_step = 2.0 * PI * frequency / sample_rate as f32;
    for frame in 0..frames {
        let value = (phase_step * frame as f32).sin();
        for _ in 0..channels {
            out.push(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(frequency: f32, sample_rate: u32, channels: usize, frames: usize) -> Vec<f32> {
        let mut out = Vec::new();
        sine_into(frequency, sample_rate, channels, frames, &mut out);
        out
    }

    #[test]
    fn gain_scales_per_channel_and_ramps() {
        let mut gain = Gain::new(2, 48_000, 0.0);
        // With zero ramp the step is 1.0, so the target is applied on the first frame.
        gain.set_channel_gain(0, 0.5);
        gain.set_channel_gain(1, 2.0);
        // Run a couple of frames so the ramp converges.
        gain.process(&mut [1.0, 1.0, 1.0, 1.0], 2);
        let mut samples = [1.0, 1.0, 1.0, 1.0];
        gain.process(&mut samples, 2);
        assert!((samples[0] - 0.5).abs() < 1e-6);
        assert!((samples[1] - 2.0).abs() < 1e-6);
    }

    #[test]
    fn soft_limiter_never_exceeds_ceiling_and_is_transparent_below_knee() {
        let limiter_knee = 0.8;
        let limiter_ceiling = 0.99;
        let mut limiter = SoftLimiter::new(limiter_knee, limiter_ceiling);
        let mut samples = vec![
            0.1, -0.2, 0.5, -0.79, // below knee -> unchanged
            0.9, -0.9, 1.2, -1.2, // above knee -> compressed (not saturated)
        ];
        let original_low = [samples[0], samples[1], samples[2], samples[3]];
        limiter.process(&mut samples);
        for (sample, expected) in samples.iter().zip(original_low.iter()) {
            assert!((sample - expected).abs() < 1e-6);
        }
        for sample in &samples {
            assert!(sample.abs() <= limiter_ceiling + 1e-6);
        }
        // Compression is monotonic and preserves sign.
        assert!(samples[4] > limiter_knee && samples[4] < limiter_ceiling);
        assert!(samples[5] < -limiter_knee && samples[5] > -limiter_ceiling);
        assert!(samples[6] > samples[4]);
        assert!(samples[7] < samples[5]);
    }

    #[test]
    fn noise_gate_opens_and_closes_with_hysteresis() {
        let config = NoiseGateConfig {
            threshold: 0.05,
            hysteresis: 0.05,
            attack_ms: 0.1,
            release_ms: 0.1,
            floor: 0.0,
        };
        let mut gate = NoiseGate::new(48_000, config);
        // A loud frame opens the gate.
        let mut loud = [0.2_f32; 2];
        gate.process(&mut loud, 2);
        assert!(gate.is_open());
        // A frame between threshold and hysteresis keeps the gate open.
        let mut mid = [0.07_f32; 2];
        gate.process(&mut mid, 2);
        assert!(gate.is_open());
        // Silence closes it after the release ramp.
        for _ in 0..64 {
            let mut quiet = [0.0_f32; 2];
            gate.process(&mut quiet, 2);
        }
        assert!(!gate.is_open());
        assert!(gate.gain() < 0.01);
    }

    #[test]
    fn sidechain_ducker_reduces_target_while_key_is_active() {
        let config = SidechainDuckerConfig {
            threshold: 0.1,
            depth_db: 12.0,
            attack_ms: 1.0,
            release_ms: 50.0,
        };
        let mut ducker = SidechainDucker::new(48_000, config);
        let mut target = vec![1.0_f32; 2 * 200];
        let keys = vec![0.5_f32; 200];
        ducker.process_interleaved(&mut target, 2, &keys).unwrap();
        // After an attack ramp the last frames are attenuated by ~12 dB.
        let last = target[target.len() - 1];
        let expected = 10.0_f32.powf(-12.0 / 20.0);
        assert!(
            (last - expected).abs() < 0.05,
            "last={last} expected={expected}"
        );
        // Release: once the key is silent the gain recovers.
        let silence = vec![0.0_f32; 4_000];
        let mut high = vec![1.0_f32; 2 * 4_000];
        ducker.process_interleaved(&mut high, 2, &silence).unwrap();
        assert!(ducker.reduction_db() < 0.5);
        assert!((high[high.len() - 1] - 1.0).abs() < 0.01);
    }

    #[test]
    fn dsp_chain_preserves_sine_shape_below_knee() {
        let sample_rate = 48_000;
        let mut chain = DspChain::new(
            sample_rate,
            1,
            DspSettings {
                gain: 1.0,
                limiter_enabled: true,
                limiter_knee: 0.8,
                limiter_ceiling: 0.99,
                gate: None,
                ducker: None,
            },
        );
        let mut wave = sine(440.0, sample_rate, 1, 4_800);
        // Keep the sine peak well below the limiter knee (0.8) to test
        // transparency; the envelope/limiter is covered by its own test.
        for sample in &mut wave {
            *sample *= 0.5;
        }
        let before = rms_level(&wave);
        chain.process(&mut wave);
        let after = rms_level(&wave);
        assert!((before - after).abs() / before < 0.01);
        assert!(peak_level(&wave) <= 1.0 + 1e-6);
    }

    #[test]
    fn conversions_roundtrip_without_allocation_growth() {
        let mut floats = Vec::new();
        let mut bytes = Vec::new();
        s16_to_f32_into(&[0, 16_384, -16_384, 32_767], &mut floats);
        f32_to_s16le_into(&floats, &mut bytes);
        let restored: Vec<i16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect();
        assert_eq!(restored[0], 0);
        assert!((restored[1] - 16_384).abs() <= 1);
        assert!((restored[2] + 16_384).abs() <= 1);
        assert!((restored[3] - 32_767).abs() <= 1);
        // Reuse the same buffers and confirm capacity is retained.
        let capacity_floats = floats.capacity();
        let capacity_bytes = bytes.capacity();
        s16_to_f32_into(&[1, 2], &mut floats);
        f32_to_s16le_into(&floats, &mut bytes);
        assert_eq!(floats.capacity(), capacity_floats);
        assert_eq!(bytes.capacity(), capacity_bytes);
    }
}
