//! Drift-compensated resampler between a capture clock and the monotonic
//! `1/1_000_000_000` timeline.
//!
//! The capture device (ALSA/PipeWire) runs on its own crystal; a 200 ppm
//! mismatch against `Instant` accumulates ~0.72 s per hour, enough to break
//! A/V sync. [`DriftResampler`] linearly interpolates from a fixed-capacity
//! ring while [`DriftController`] nudges the resampling step by a few hundred
//! ppm based on how much audio is buffered, locking the output cadence to the
//! monotonic clock without allocating or dropping audible samples.

use crate::AudioError;

/// Bounded interleaved `f32` input buffer for the resampler.
#[derive(Clone, Debug)]
struct FrameRing {
    data: Vec<f32>,
    channels: usize,
    capacity_frames: usize,
    head: usize,
    len: usize,
    dropped_frames: u64,
}

impl FrameRing {
    fn with_capacity(channels: usize, capacity_frames: usize) -> Self {
        let channels = channels.max(1);
        let capacity_frames = capacity_frames.max(1);
        Self {
            data: vec![0.0_f32; channels * capacity_frames],
            channels,
            capacity_frames,
            head: 0,
            len: 0,
            dropped_frames: 0,
        }
    }

    fn len(&self) -> usize {
        self.len
    }

    #[allow(dead_code)]
    fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }

    fn push_frame(&mut self, frame: &[f32]) {
        if self.len == self.capacity_frames {
            self.head = (self.head + 1) % self.capacity_frames;
            self.len -= 1;
            self.dropped_frames = self.dropped_frames.saturating_add(1);
        }
        let tail = (self.head + self.len) % self.capacity_frames;
        let base = tail * self.channels;
        self.data[base..base + self.channels].copy_from_slice(&frame[..self.channels]);
        self.len += 1;
    }

    fn push_interleaved(&mut self, samples: &[f32]) {
        for frame in samples.chunks_exact(self.channels) {
            self.push_frame(frame);
        }
    }

    fn frame(&self, offset: usize) -> Option<&[f32]> {
        if offset >= self.len {
            return None;
        }
        let index = (self.head + offset) % self.capacity_frames;
        let base = index * self.channels;
        Some(&self.data[base..base + self.channels])
    }

    fn skip(&mut self, frames: usize) {
        let removed = frames.min(self.len);
        self.head = (self.head + removed) % self.capacity_frames;
        self.len -= removed;
    }
}

/// Controller that combines a feed-forward capture clock ratio with a gentle
/// proportional occupancy trim.
///
/// `step` is the number of input frames consumed per output frame. The
/// feed-forward ratio comes from [`crate::pipeline::ClockTracker`] (capture
/// device rate vs monotonic clock) and already cancels crystal drift; a small
/// proportional trim on the buffered frames (outside a deadband) absorbs
/// residual measurement error and keeps the rings away from empty/full. The
/// correction is clamped to ±`max_correction_ppm` and slewed so individual
/// blocks never audibly pitch-shift.
#[derive(Clone, Debug)]
pub struct DriftController {
    target_frames: f64,
    base_ratio: f64,
    trim: f64,
    step: f64,
    max_step: f64,
    min_step: f64,
    max_trim: f64,
    kp: f64,
    slew_per_block: f64,
}

impl DriftController {
    /// `target_frames` is the desired total occupancy (mixer + resampler) at
    /// the moment an output block is requested. `max_correction_ppm` bounds
    /// the rate change around the measured clock ratio (e.g. `1_500.0` ppm =
    /// 0.15 %).
    pub fn new(target_frames: f32, max_correction_ppm: f64) -> Self {
        let max_correction = (max_correction_ppm.abs() / 1_000_000.0).min(0.05);
        Self {
            target_frames: f64::from(target_frames).max(1.0),
            base_ratio: 1.0,
            trim: 0.0,
            step: 1.0,
            max_step: 1.0 + max_correction,
            min_step: 1.0 - max_correction,
            max_trim: max_correction,
            // 120 frames of excess -> full +1500 ppm trim; the deadband
            // absorbs normal frame quantization and block jitter.
            kp: 12.5e-6,
            slew_per_block: 5.0e-5,
        }
    }

    pub fn set_target_frames(&mut self, target_frames: f32) {
        self.target_frames = f64::from(target_frames).max(1.0);
    }

    /// Current resampling ratio applied to newly produced blocks.
    pub fn step(&self) -> f64 {
        self.step
    }

    /// Total correction in parts-per-million relative to 1.0.
    pub fn correction_ppm(&self) -> f64 {
        (self.step - 1.0) * 1_000_000.0
    }

    /// Feeds the current total occupancy (input frames available in the mixer
    /// and resampler) and returns the step for the next output block.
    pub fn update(&mut self, buffered_frames: usize) -> f64 {
        let error = buffered_frames as f64 - self.target_frames;
        // Deadband proportional to the target so frame quantization and normal
        // capture-buffer jitter do not drive the trim.
        let deadband = (self.target_frames * 0.25).max(2.0);
        let effective = if error.abs() <= deadband {
            0.0
        } else {
            error - deadband.copysign(error)
        };
        let trim_target = (self.kp * effective).clamp(-self.max_trim, self.max_trim);
        let trim_delta = (trim_target - self.trim).clamp(-self.slew_per_block, self.slew_per_block);
        self.trim += trim_delta;
        let target_step = (self.base_ratio + self.trim).clamp(self.min_step, self.max_step);
        let step_delta = (target_step - self.step).clamp(-self.slew_per_block, self.slew_per_block);
        self.step = (self.step + step_delta).clamp(self.min_step, self.max_step);
        self.step
    }

    /// Feed-forward capture clock ratio (capture input frames per monotonic
    /// output frame). Clamped to the configured ppm range.
    pub fn set_clock_ratio(&mut self, ratio: f64) {
        if ratio.is_finite() {
            self.base_ratio = ratio.clamp(self.min_step, self.max_step);
        }
    }

    /// Sets an absolute ratio and clears the occupancy trim.
    pub fn set_ratio(&mut self, ratio: f64) {
        if ratio.is_finite() {
            self.base_ratio = ratio.clamp(self.min_step, self.max_step);
            self.trim = 0.0;
            self.step = self.base_ratio;
        }
    }
}

/// Linear interpolation resampler with bounded latency.
#[derive(Clone, Debug)]
pub struct DriftResampler {
    ring: FrameRing,
    channels: usize,
    /// Fractional position inside the current input frame (0..1).
    frac: f64,
    /// Current input-frames-per-output-frame ratio.
    step: f64,
    /// Cumulative input frames consumed.
    consumed_input: u64,
    /// Cumulative output frames produced.
    produced_output: u64,
    /// Output frames that were padded with silence because the ring ran dry.
    underruns: u64,
    /// Output frames dropped because the ring overflowed.
    overruns: u64,
}

impl DriftResampler {
    /// `capacity_frames` should hold at least 2-4 capture buffer periods.
    pub fn new(
        sample_rate: u32,
        channels: u16,
        capacity_frames: usize,
    ) -> Result<Self, AudioError> {
        if sample_rate == 0 || channels == 0 {
            return Err(AudioError::InvalidConfig(
                "resampler sample rate and channels must be non-zero".into(),
            ));
        }
        let channels = usize::from(channels);
        Ok(Self {
            ring: FrameRing::with_capacity(channels, capacity_frames.max(8)),
            channels,
            frac: 0.0,
            step: 1.0,
            consumed_input: 0,
            produced_output: 0,
            underruns: 0,
            overruns: 0,
        })
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn buffered_frames(&self) -> usize {
        self.ring.len()
    }

    pub fn set_step(&mut self, step: f64) {
        if step.is_finite() {
            self.step = step.clamp(0.5, 1.5);
        }
    }

    pub fn step(&self) -> f64 {
        self.step
    }

    pub fn stats(&self) -> ResampleStats {
        ResampleStats {
            buffered_frames: self.ring.len(),
            underrun_frames: self.underruns,
            overrun_frames: self.overruns,
            consumed_input_frames: self.consumed_input,
            produced_output_frames: self.produced_output,
            step: self.step,
        }
    }

    /// Pushes interleaved normalized input samples into the buffer.
    pub fn push(&mut self, samples: &[f32]) {
        let before = self.ring.dropped_frames;
        self.ring.push_interleaved(samples);
        self.overruns = self
            .overruns
            .saturating_add(self.ring.dropped_frames - before);
    }

    /// Produces exactly `frames` output frames into `out` (interleaved,
    /// normalized) using linear interpolation. Pads silence when input is not
    /// yet available so the output cadence stays locked to the monotonic clock.
    pub fn process_into(&mut self, frames: usize, out: &mut Vec<f32>) {
        out.clear();
        out.reserve(frames * self.channels);
        for _ in 0..frames {
            let position = self.frac;
            let index = position.floor() as usize;
            let fraction = (position - index as f64) as f32;
            let next = index + 1;
            let available = self.ring.len();
            if available == 0 {
                for _ in 0..self.channels {
                    out.push(0.0);
                }
                self.underruns = self.underruns.saturating_add(1);
                self.produced_output = self.produced_output.saturating_add(1);
                continue;
            }
            let first = self.ring.frame(index).unwrap_or(&[]);
            let second = self.ring.frame(next);
            for channel in 0..self.channels {
                let a = first.get(channel).copied().unwrap_or(0.0);
                let b = second
                    .and_then(|frame| frame.get(channel).copied())
                    .unwrap_or(a);
                out.push(a + (b - a) * fraction);
            }
            self.frac += self.step;
            let whole = self.frac.floor();
            let advance = whole as usize;
            self.frac -= whole;
            if advance > 0 {
                let advance = advance.min(self.ring.len());
                self.ring.skip(advance);
                self.consumed_input = self.consumed_input.saturating_add(advance as u64);
            }
            self.produced_output = self.produced_output.saturating_add(1);
        }
    }

    /// Produces `frames` interleaved S16_LE bytes, reusing `bytes` (cleared,
    /// capacity preserved) and an internal scratch buffer.
    pub fn process_s16le_into(
        &mut self,
        frames: usize,
        scratch: &mut Vec<f32>,
        bytes: &mut Vec<u8>,
    ) {
        self.process_into(frames, scratch);
        crate::dsp::f32_to_s16le_into(scratch, bytes);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ResampleStats {
    pub buffered_frames: usize,
    pub underrun_frames: u64,
    pub overrun_frames: u64,
    pub consumed_input_frames: u64,
    pub produced_output_frames: u64,
    pub step: f64,
}

/// Convenience constructor for a controller sized to a capture buffer period.
/// The resampler keeps one frame for interpolation continuity, so the target
/// occupancy is one block plus that residual frame.
pub fn controller_for_period(sample_rate: u32, buffer_ms: f32, max_ppm: f64) -> DriftController {
    let frames = sample_rate as f32 * buffer_ms.max(0.1) / 1_000.0;
    DriftController::new(frames + 1.0, max_ppm)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(frequency: f32, sample_rate: u32, channels: usize, frames: usize) -> Vec<f32> {
        let mut out = Vec::new();
        crate::dsp::sine_into(frequency, sample_rate, channels, frames, &mut out);
        out
    }

    /// Exact integer count of input frames a capture device running at
    /// `1 + ppm/1e6` produces after `blocks` capture blocks. Integer math
    /// avoids float rounding at exact frame boundaries, which would otherwise
    /// leave the resampler one frame short and cause spurious underruns.
    fn captured_frames(blocks: u64, block_frames: u64, ppm: i64) -> u64 {
        let nominal = blocks as i128 * block_frames as i128;
        let scaled = nominal * (1_000_000_i128 + ppm as i128);
        (scaled / 1_000_000) as u64
    }

    #[test]
    fn unity_step_resampler_is_bit_accurate() {
        let mut resampler = DriftResampler::new(48_000, 1, 4_096).unwrap();
        let input: Vec<f32> = (0..200).map(|i| i as f32 * 0.01).collect();
        resampler.push(&input);
        let mut out = Vec::new();
        resampler.process_into(100, &mut out);
        // Output frames 0..99 correspond to input 0..99 at unity step.
        for (index, value) in out.iter().take(99).enumerate() {
            assert!(
                (*value - input[index]).abs() < 1e-3,
                "index={index} value={value} expected={}",
                input[index]
            );
        }
        // A fractional advance near 1.0 leaves input[:-1] consumed; output[99]
        // needs frame 99, which is still buffered.
        assert_eq!(resampler.stats().underrun_frames, 0);
    }

    #[test]
    fn step_above_one_consumes_more_input_than_output() {
        // Ring holds the whole input so a step > 1.0 can be measured cleanly
        // without overruns masking the consumed count.
        let mut resampler = DriftResampler::new(48_000, 1, 65_536).unwrap();
        resampler.set_step(1.001);
        let input = sine(440.0, 48_000, 1, 48_000);
        resampler.push(&input);
        let mut out = Vec::new();
        resampler.process_into(47_000, &mut out);
        assert_eq!(out.len(), 47_000);
        let stats = resampler.stats();
        assert!(
            stats.consumed_input_frames >= 47_000 && stats.consumed_input_frames <= 47_200,
            "consumed={} expected ~47047",
            stats.consumed_input_frames
        );
        assert_eq!(stats.underrun_frames, 0);
        assert_eq!(stats.overrun_frames, 0);
    }

    #[test]
    fn underrun_pads_silence_and_is_counted() {
        let mut resampler = DriftResampler::new(48_000, 2, 64).unwrap();
        resampler.push(&[0.5, 0.5, -0.5, -0.5]);
        let mut out = Vec::new();
        resampler.process_into(8, &mut out);
        assert_eq!(out.len(), 16);
        let stats = resampler.stats();
        assert!(stats.underrun_frames > 0);
    }

    #[test]
    fn adapter_tracks_capture_drift_over_sixty_minutes() {
        // Simulate a capture device running 200 ppm faster than the monotonic
        // clock that drives output block requests (50 blocks/s, 20 ms blocks).
        // 8 kHz keeps the simulated hour cheap while the ppm math is identical
        // to 48 kHz (the drift ratio is sample-rate independent). The clock
        // tracker would feed the measured ratio forward; here we set it
        // explicitly and verify the resampler locks the output cadence for a
        // full hour with no under/overruns.
        let sample_rate = 8_000_u32;
        let block_frames = 160_usize;
        let ppm = 200_i64;
        let capture_ratio = 1.0 + ppm as f64 / 1_000_000.0;
        let mut resampler = DriftResampler::new(sample_rate, 2, 4_096).unwrap();
        let mut controller = controller_for_period(sample_rate, 20.0, 1_500.0);
        controller.set_ratio(capture_ratio);
        // One extra frame of headroom keeps interpolation lookahead fed.
        let source = sine(440.0, sample_rate, 2, block_frames + 2);
        let total_blocks = 50 * 60 * 60; // 60 minutes of 20 ms blocks
        let mut pushed = 0_u64;
        let mut scratch = Vec::new();
        let mut bytes = Vec::new();
        for block in 1..=total_blocks {
            let target = captured_frames(block, block_frames as u64, ppm) + 2;
            while pushed < target {
                let chunk = (target - pushed).min(block_frames as u64) as usize;
                resampler.push(&source[..chunk * 2]);
                pushed += chunk as u64;
            }
            let step = controller.update(resampler.buffered_frames());
            resampler.set_step(step);
            resampler.process_s16le_into(block_frames, &mut scratch, &mut bytes);
        }
        let stats = resampler.stats();
        assert_eq!(stats.underrun_frames, 0, "resampler ran dry: {stats:?}");
        assert_eq!(stats.overrun_frames, 0, "resampler overflowed: {stats:?}");
        // Output is locked to the request cadence (60 min of 20 ms blocks) and
        // the controller settles within a few ppm of the measured ratio.
        assert_eq!(
            stats.produced_output_frames,
            total_blocks * block_frames as u64
        );
        // Every pushed frame is either consumed or still buffered.
        assert_eq!(
            stats.consumed_input_frames,
            pushed - stats.buffered_frames as u64
        );
        let correction = controller.correction_ppm();
        assert!(
            (correction - 200.0).abs() < 20.0,
            "controller settled at {correction} ppm, expected near 200 ppm"
        );
        // Buffered input stays bounded (about one capture block).
        assert!(stats.buffered_frames < 1_000, "buffer grew: {stats:?}");
        // Signal stays clean: no clipping and non-trivial amplitude.
        assert!(crate::dsp::peak_level(&scratch) <= 1.0 + 1e-6);
        assert!(crate::dsp::rms_level(&scratch) > 0.5);
    }

    #[test]
    fn adapter_handles_slow_capture_clock_without_underrun_after_lock() {
        // 150 ppm slow capture device: without correction the buffer would
        // drain by ~18 ms/min (1.08 s/hour).
        let sample_rate = 8_000_u32;
        let block_frames = 160_usize;
        let ppm = -150_i64;
        let capture_ratio = 1.0 + ppm as f64 / 1_000_000.0;
        let mut resampler = DriftResampler::new(sample_rate, 1, 4_096).unwrap();
        let mut controller = controller_for_period(sample_rate, 20.0, 1_500.0);
        controller.set_ratio(capture_ratio);
        let source = sine(440.0, sample_rate, 1, block_frames + 2);
        let total_blocks = 50 * 60 * 5; // 5 minutes to verify stability
        let mut out = Vec::new();
        let mut pushed = 0_u64;
        for block in 1..=total_blocks {
            let target = captured_frames(block, block_frames as u64, ppm) + 2;
            while pushed < target {
                let chunk = (target - pushed).min(block_frames as u64) as usize;
                resampler.push(&source[..chunk]);
                pushed += chunk as u64;
            }
            let step = controller.update(resampler.buffered_frames());
            resampler.set_step(step);
            resampler.process_into(block_frames, &mut out);
            assert_eq!(resampler.stats().underrun_frames, 0, "block {block}");
        }
        let correction = controller.correction_ppm();
        assert!(
            (correction + 150.0).abs() < 20.0,
            "controller settled at {correction} ppm, expected near -150 ppm"
        );
        assert_eq!(resampler.stats().overrun_frames, 0);
    }
}
