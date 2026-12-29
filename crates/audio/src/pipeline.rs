//! End-to-end audio pipeline: bounded mixer -> drift-corrected resampler ->
//! DSP chain -> reusable S16_LE output buffer.
//!
//! Capture buffers are pushed at their device cadence; the pipeline mixes only
//! the input frames the resampler needs for the requested output block, so the
//! ring occupancy stays bounded and the output cadence is locked to the
//! monotonic clock. [`ClockTracker`] measures the capture clock ratio against
//! monotonic timestamps and feeds it forward to the resampler step, while the
//! [`DriftController`] trims residual occupancy error.

use liucast_codec::{AudioSampleFormat, RawAudioBuffer};

use crate::dsp::{
    f32_to_s16le_into, peak_level, rms_level, DspChain, DspSettings, SidechainDucker,
};
use crate::mixer::AudioMixer;
use crate::resample::{controller_for_period, DriftController, DriftResampler};
use crate::AudioError;

/// Configuration for [`AudioPipeline`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioPipelineConfig {
    pub sample_rate: u32,
    pub channels: u16,
    /// Nominal capture block size in frames; used as the occupancy target and
    /// the default output block cadence.
    pub block_frames: usize,
    /// Capacity of each capture source ring in frames. Oldest samples are
    /// dropped when a source outruns the output.
    pub ring_capacity_frames: usize,
    /// Maximum drift correction applied to the resampling ratio, in ppm.
    pub max_drift_ppm: f64,
    pub dsp: DspSettings,
    /// Source id used as the sidechain key for ducking (usually the mic).
    pub sidechain_source: Option<u64>,
    /// Source id whose buffer occupancy steers the drift trim (usually the mic
    /// capture source). `None` uses the fullest source ring.
    pub clock_source: Option<u64>,
}

impl Default for AudioPipelineConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            channels: 2,
            block_frames: 960,
            ring_capacity_frames: 4_800,
            max_drift_ppm: 1_500.0,
            dsp: DspSettings::default(),
            sidechain_source: None,
            clock_source: None,
        }
    }
}

/// Snapshot of pipeline counters and meters.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PipelineStats {
    pub mixed_frames: u64,
    pub output_frames: u64,
    pub output_blocks: u64,
    pub mixer_dropped_samples: u64,
    pub resampler_underrun_frames: u64,
    pub resampler_overrun_frames: u64,
    pub resampler_buffered_frames: usize,
    pub drift_correction_ppm: f64,
    pub measured_clock_ppm: f64,
    pub resample_step: f64,
    pub last_peak: f32,
    pub last_rms: f32,
}

/// Measures the capture device clock ratio against monotonic nanosecond
/// timestamps.
///
/// Both anchors are taken at buffer ends so elapsed monotonic time and the
/// number of input frames produced over that window are directly comparable.
#[derive(Clone, Debug)]
pub struct ClockTracker {
    anchor: Option<(i64, u64)>,
    ratio: f64,
    reanchor_ns: i64,
    min_window_ns: i64,
}

impl Default for ClockTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl ClockTracker {
    pub fn new() -> Self {
        Self {
            anchor: None,
            ratio: 1.0,
            reanchor_ns: 8_000_000_000,
            min_window_ns: 1_000_000_000,
        }
    }

    pub fn ratio(&self) -> f64 {
        self.ratio
    }

    pub fn correction_ppm(&self) -> f64 {
        (self.ratio - 1.0) * 1_000_000.0
    }

    /// Observes a buffer end timestamp (monotonic ns) and the cumulative input
    /// frames produced up to and including that buffer. Returns the smoothed
    /// ratio when a valid measurement window completed. Ratios outside
    /// `0.995..=1.005` are rejected (bad timestamps, synthetic test sources)
    /// and the tracker re-anchors.
    pub fn observe(
        &mut self,
        buffer_end_ns: i64,
        cumulative_frames: u64,
        sample_rate: u32,
    ) -> Option<f64> {
        if sample_rate == 0 {
            return None;
        }
        let Some((anchor_ns, anchor_frames)) = self.anchor else {
            self.anchor = Some((buffer_end_ns, cumulative_frames));
            return None;
        };
        let elapsed = buffer_end_ns - anchor_ns;
        if elapsed < self.min_window_ns {
            return None;
        }
        let actual = cumulative_frames.saturating_sub(anchor_frames) as f64;
        let expected = elapsed as f64 * f64::from(sample_rate) / 1_000_000_000.0;
        if expected <= 0.0 {
            return None;
        }
        let ratio = actual / expected;
        if !(0.995..=1.005).contains(&ratio) {
            self.anchor = Some((buffer_end_ns, cumulative_frames));
            return None;
        }
        // Smooth repeated window measurements; small frames-per-window
        // quantization is averaged out.
        self.ratio = self.ratio * 0.75 + ratio * 0.25;
        if elapsed >= self.reanchor_ns {
            self.anchor = Some((buffer_end_ns, cumulative_frames));
        }
        Some(self.ratio)
    }

    pub fn reset(&mut self) {
        self.anchor = None;
        self.ratio = 1.0;
    }
}

/// Mixer + resampler + DSP pipeline. All hot-path methods reuse internal
/// buffers; no allocation happens after the first block of a given size.
pub struct AudioPipeline {
    sample_rate: u32,
    channels: usize,
    block_frames: usize,
    mixer: AudioMixer,
    resampler: DriftResampler,
    controller: DriftController,
    dsp: DspChain,
    ducker: Option<SidechainDucker>,
    sidechain_source: Option<u64>,
    clock_source: Option<u64>,
    clock: ClockTracker,
    measured_ratio: f64,
    mixed: Vec<f32>,
    resampled: Vec<f32>,
    last_peak: f32,
    last_rms: f32,
}

impl AudioPipeline {
    pub fn new(config: AudioPipelineConfig) -> Result<Self, AudioError> {
        if config.sample_rate == 0 || config.channels == 0 {
            return Err(AudioError::InvalidConfig(
                "pipeline sample rate and channels must be non-zero".into(),
            ));
        }
        let block_frames = config.block_frames.max(16);
        let ring_capacity = config
            .ring_capacity_frames
            .max(block_frames.saturating_mul(4));
        let mixer = AudioMixer::new(config.sample_rate, config.channels, ring_capacity)?;
        let resampler =
            DriftResampler::new(config.sample_rate, config.channels, ring_capacity.max(64))?;
        let buffer_ms = 1_000.0 * block_frames as f32 / config.sample_rate as f32;
        let mut controller =
            controller_for_period(config.sample_rate, buffer_ms, config.max_drift_ppm);
        // The controller observes the freshly captured block in the mixer ring
        // plus the resampler lookahead, so the target is one capture block.
        controller.set_target_frames(block_frames as f32 + 2.0);
        let mut dsp_settings = config.dsp;
        let ducker = dsp_settings
            .ducker
            .take()
            .filter(|_| config.sidechain_source.is_some())
            .map(|ducker| SidechainDucker::new(config.sample_rate, ducker));
        let dsp = DspChain::new(
            config.sample_rate,
            usize::from(config.channels),
            dsp_settings,
        );
        Ok(Self {
            sample_rate: config.sample_rate,
            channels: usize::from(config.channels),
            block_frames,
            mixer,
            resampler,
            controller,
            dsp,
            ducker,
            sidechain_source: config.sidechain_source,
            clock_source: config.clock_source,
            clock: ClockTracker::new(),
            measured_ratio: 1.0,
            mixed: Vec::new(),
            resampled: Vec::new(),
            last_peak: 0.0,
            last_rms: 0.0,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn block_frames(&self) -> usize {
        self.block_frames
    }

    pub fn add_source(&mut self, id: u64, volume: f32, muted: bool) -> Result<(), AudioError> {
        self.mixer.add_source(id, volume, muted)
    }

    pub fn set_volume(&mut self, id: u64, volume: f32) -> Result<(), AudioError> {
        self.mixer.set_volume(id, volume)
    }

    pub fn set_muted(&mut self, id: u64, muted: bool) -> Result<(), AudioError> {
        self.mixer.set_muted(id, muted)
    }

    pub fn set_sidechain_source(&mut self, source: Option<u64>) {
        self.sidechain_source = source;
    }

    pub fn dsp_mut(&mut self) -> &mut DspChain {
        &mut self.dsp
    }

    /// Pushes interleaved S16_LE capture bytes into a source ring. Never
    /// allocates and never blocks; oldest samples are dropped on overflow.
    pub fn push_s16le(&mut self, id: u64, bytes: &[u8]) -> Result<(), AudioError> {
        self.mixer.push_s16le(id, bytes)
    }

    /// Pushes interleaved S16 samples into a source ring.
    pub fn push_s16(&mut self, id: u64, samples: &[i16]) -> Result<(), AudioError> {
        self.mixer.push_s16(id, samples)
    }

    /// Feeds capture-clock timestamps to the drift tracker. `capture_end_ns`
    /// is the monotonic end time of the capture buffer and `cumulative_frames`
    /// the total input frames pushed for the clock source so far.
    pub fn notify_capture_time(&mut self, capture_end_ns: i64, cumulative_frames: u64) {
        if let Some(ratio) = self
            .clock
            .observe(capture_end_ns, cumulative_frames, self.sample_rate)
        {
            self.measured_ratio = ratio;
            self.controller.set_clock_ratio(ratio);
        }
    }

    /// Sets the capture clock ratio explicitly (primarily for tests and when
    /// the caller already measured drift).
    pub fn set_clock_ratio(&mut self, ratio: f64) {
        if (0.995..=1.005).contains(&ratio) {
            self.measured_ratio = ratio;
            self.controller.set_clock_ratio(ratio);
        }
    }

    /// Produces exactly `frames` output frames into `out`, reusing its byte
    /// vector. `out` is stamped with `pts_ns` in the `1/1_000_000_000`
    /// timebase. The pipeline mixes only the input needed by the resampler,
    /// applies DSP (gain, gate, limiter, optional sidechain ducking) and writes
    /// normalized S16_LE.
    pub fn process_into(
        &mut self,
        frames: usize,
        out: &mut RawAudioBuffer,
        pts_ns: i64,
    ) -> Result<(), AudioError> {
        if frames == 0 {
            return Ok(());
        }
        let step = self.controller.update(self.total_buffered_frames());
        self.resampler.set_step(step);
        // Input needed for `frames` output plus two frames of interpolation
        // lookahead, minus what is already buffered inside the resampler.
        let needed = (frames as f64 * step).ceil() as usize + 2;
        let buffered = self.resampler.buffered_frames();
        if needed > buffered {
            let want = needed - buffered;
            let available = self.mixer.buffered_frames_max();
            let to_mix = want.min(available);
            if to_mix > 0 {
                let key = self.sidechain_source;
                let mut ducker = self.ducker.take();
                let result = self.mixer.mix_with_sidechain_into(
                    to_mix,
                    key,
                    ducker.as_mut(),
                    &mut self.mixed,
                );
                self.ducker = ducker;
                result?;
                self.resampler.push(&self.mixed);
            }
        }
        self.resampler.process_into(frames, &mut self.resampled);
        self.dsp.process(&mut self.resampled);
        self.last_peak = peak_level(&self.resampled);
        self.last_rms = rms_level(&self.resampled);
        out.sample_rate = self.sample_rate;
        out.channels = self.channels as u16;
        out.format = AudioSampleFormat::PcmS16Le;
        out.pts = pts_ns;
        out.timebase_num = 1;
        out.timebase_den = 1_000_000_000;
        f32_to_s16le_into(&self.resampled, &mut out.data);
        Ok(())
    }

    fn total_buffered_frames(&self) -> usize {
        let mixer_buffered = match self.clock_source {
            Some(id) => self.mixer.buffered_frames(id).unwrap_or(0),
            None => self.mixer.buffered_frames_max(),
        };
        self.resampler
            .buffered_frames()
            .saturating_add(mixer_buffered)
    }

    pub fn stats(&self) -> PipelineStats {
        let resample = self.resampler.stats();
        PipelineStats {
            mixed_frames: self.mixer.mixed_frames(),
            output_frames: resample.produced_output_frames,
            output_blocks: resample
                .produced_output_frames
                .div_ceil(self.block_frames.max(1) as u64),
            mixer_dropped_samples: self.mixer.dropped_samples(),
            resampler_underrun_frames: resample.underrun_frames,
            resampler_overrun_frames: resample.overrun_frames,
            resampler_buffered_frames: resample.buffered_frames,
            drift_correction_ppm: self.controller.correction_ppm(),
            measured_clock_ppm: (self.measured_ratio - 1.0) * 1_000_000.0,
            resample_step: resample.step,
            last_peak: self.last_peak,
            last_rms: self.last_rms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::sine_into;

    fn empty_buffer(sample_rate: u32, channels: u16) -> RawAudioBuffer {
        RawAudioBuffer {
            sample_rate,
            channels,
            format: AudioSampleFormat::PcmS16Le,
            pts: 0,
            timebase_num: 1,
            timebase_den: 1_000_000_000,
            data: Vec::new(),
        }
    }

    fn s16_bytes_samples(bytes: &[u8]) -> Vec<i16> {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect()
    }

    #[test]
    fn mixes_resamples_and_stamps_pts_without_reallocation() {
        let mut pipeline = AudioPipeline::new(AudioPipelineConfig {
            sample_rate: 48_000,
            channels: 2,
            block_frames: 480,
            ..AudioPipelineConfig::default()
        })
        .unwrap();
        pipeline.add_source(1, 1.0, false).unwrap();
        let input: Vec<i16> = vec![4_000_i16; 480 * 2];
        let bytes: Vec<u8> = input
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        pipeline.push_s16le(1, &bytes).unwrap();
        let mut out = empty_buffer(48_000, 2);
        // First block while the resampler is empty consumes the buffered input.
        pipeline.process_into(480, &mut out, 1_000_000).unwrap();
        assert_eq!(out.pts, 1_000_000);
        assert_eq!(out.timebase_num, 1);
        assert_eq!(out.timebase_den, 1_000_000_000);
        assert_eq!(out.data.len(), 480 * 2 * 2);
        let samples = s16_bytes_samples(&out.data);
        // Unity gain and transparent limiter below the knee.
        assert!(samples.iter().all(|sample| (*sample - 4_000).abs() <= 2));
        let capacity_bytes = out.data.capacity();
        // Feed more blocks and assert the output buffer capacity is stable.
        for block in 1..4_u32 {
            pipeline.push_s16le(1, &bytes).unwrap();
            pipeline
                .process_into(480, &mut out, i64::from(block) * 10_000_000)
                .unwrap();
            assert_eq!(out.data.capacity(), capacity_bytes);
        }
        let stats = pipeline.stats();
        assert_eq!(stats.output_frames, 480 * 4);
        assert_eq!(stats.resampler_overrun_frames, 0);
        assert!(stats.last_rms > 0.05);
    }

    #[test]
    fn empty_sources_produce_silence_and_count_underruns() {
        let mut pipeline = AudioPipeline::new(AudioPipelineConfig {
            sample_rate: 48_000,
            channels: 1,
            block_frames: 128,
            ..AudioPipelineConfig::default()
        })
        .unwrap();
        pipeline.add_source(1, 1.0, false).unwrap();
        let mut out = empty_buffer(48_000, 1);
        pipeline.process_into(128, &mut out, 0).unwrap();
        assert!(s16_bytes_samples(&out.data)
            .iter()
            .all(|sample| *sample == 0));
        assert!(pipeline.stats().resampler_underrun_frames > 0);
    }

    #[test]
    fn clock_tracker_recovers_capture_ratio() {
        let mut tracker = ClockTracker::new();
        let sample_rate = 48_000_u32;
        // 200 ppm fast capture, 20 ms blocks, 10 s window.
        let ratio = 1.0002_f64;
        let block_frames = 960_f64;
        let block_ns = 20_000_000_f64;
        let mut cumulative = 0_f64;
        let mut ratio_seen = None;
        for block in 1..=1_000_u64 {
            // Capture produces block_frames * ratio per real block period.
            cumulative += block_frames * ratio;
            let end_ns = (block as f64 * block_ns) as i64;
            if let Some(observed) = tracker.observe(end_ns, cumulative.round() as u64, sample_rate)
            {
                ratio_seen = Some(observed);
            }
        }
        let observed = ratio_seen.expect("window completed");
        assert!(
            (observed - ratio).abs() < 10e-6,
            "observed={observed} expected={ratio}"
        );
    }

    #[test]
    fn clock_tracker_rejects_synthetic_jump() {
        let mut tracker = ClockTracker::new();
        // Synthetic spinning source: huge frame count in microseconds.
        let observed = tracker.observe(1_000_000_000, 0, 48_000);
        assert!(observed.is_none());
        let observed = tracker.observe(2_000_000_000, 50_000_000, 48_000);
        assert!(observed.is_none());
        assert!((tracker.ratio() - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn sixty_minute_drift_is_absorbed_with_stable_signal() {
        // Simulated worker loop: ALSA-like 20 ms blocks arriving 200 ppm faster
        // than the monotonic clock; output cadence is driven by elapsed
        // monotonic time. 8 kHz keeps the simulated hour cheap while the drift
        // ratio and ppm math are sample-rate independent. Over 1 hour the naive
        // sample-count timeline would drift 0.72 s; here output tracks the
        // monotonic clock.
        let sample_rate = 8_000_u32;
        let chunk = 160_usize;
        let capture_ratio = 1.0 + 200.0 / 1_000_000.0;
        let mut pipeline = AudioPipeline::new(AudioPipelineConfig {
            sample_rate,
            channels: 2,
            block_frames: chunk,
            ring_capacity_frames: 4_800,
            max_drift_ppm: 1_500.0,
            ..AudioPipelineConfig::default()
        })
        .unwrap();
        pipeline.add_source(1, 1.0, false).unwrap();
        let mut wave = Vec::new();
        sine_into(440.0, 4_000, 2, chunk, &mut wave);
        let chunk_bytes: Vec<u8> = wave
            .iter()
            .flat_map(|sample| ((sample * 16_000.0) as i16).to_le_bytes())
            .collect();
        let mut out = empty_buffer(sample_rate, 2);
        let total_blocks = 50 * 60 * 60; // 50 blocks/s * 3600 s (20 ms each)
        let block_ns = 20_000_000_i64;
        let mut capture_frames = 0.0_f64;
        let mut pushed = 0_u64;
        let mut input_total = 0_u64;
        let mut emitted = 0_u64;
        let mut last_peak = 0.0_f32;
        for block in 0..total_blocks {
            let real_end_ns = ((block + 1) as i64) * block_ns;
            capture_frames += chunk as f64 * capture_ratio;
            let target = capture_frames.floor() as u64;
            while input_total < target {
                let take = (target - input_total).min(chunk as u64) as usize;
                pipeline.push_s16le(1, &chunk_bytes[..take * 4]).unwrap();
                input_total += take as u64;
                pushed += 1;
            }
            pipeline.notify_capture_time(real_end_ns, input_total);
            let due = (real_end_ns as u128 * sample_rate as u128 / 1_000_000_000) as u64 - emitted;
            if due > 0 {
                let pts_ns = (emitted as u128 * 1_000_000_000 / sample_rate as u128) as i64;
                pipeline
                    .process_into(due as usize, &mut out, pts_ns)
                    .unwrap();
                emitted += due;
                last_peak = pipeline.stats().last_peak.max(last_peak);
            }
        }
        let stats = pipeline.stats();
        // Output follows the monotonic clock exactly: 1 hour = 28,800,000 frames.
        assert_eq!(stats.output_frames, 28_800_000);
        assert_eq!(emitted, 28_800_000);
        assert_eq!(stats.resampler_overrun_frames, 0, "{stats:?}");
        // Allow a brief startup transient for the first block, then no underruns.
        assert!(stats.resampler_underrun_frames <= 8, "underruns: {stats:?}");
        assert_eq!(stats.mixer_dropped_samples, 0, "{stats:?}");
        let ppm = stats.measured_clock_ppm;
        assert!((ppm - 200.0).abs() < 30.0, "measured ppm={ppm}");
        let step = stats.resample_step;
        assert!((step - capture_ratio).abs() < 30e-6, "step={step}");
        // Signal amplitude stays stable over the full hour.
        assert!(last_peak > 0.3 && last_peak <= 1.0);
        assert!(
            pushed > 100_000,
            "expected continuous capture, pushed={pushed}"
        );
        assert!(
            stats.mixed_frames >= 28_790_000,
            "mixed_frames={} expected ~28.8M",
            stats.mixed_frames
        );
        assert!(stats.resampler_buffered_frames < 4_800);
    }

    #[test]
    fn slow_capture_clock_is_also_absorbed() {
        let sample_rate = 48_000_u32;
        let chunk = 480_usize;
        let capture_ratio = 1.0 - 150.0 / 1_000_000.0;
        let mut pipeline = AudioPipeline::new(AudioPipelineConfig {
            sample_rate,
            channels: 1,
            block_frames: chunk,
            ring_capacity_frames: 4_800,
            max_drift_ppm: 1_500.0,
            ..AudioPipelineConfig::default()
        })
        .unwrap();
        pipeline.add_source(1, 1.0, false).unwrap();
        let chunk_bytes: Vec<u8> = vec![2_000_i16; chunk]
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        let mut out = empty_buffer(sample_rate, 1);
        let minutes = 10;
        let total_blocks = 100 * 60 * minutes;
        let mut capture_frames = 0.0_f64;
        let mut input_total = 0_u64;
        let mut emitted = 0_u64;
        for block in 0..total_blocks {
            let real_end_ns = ((block + 1) as i64) * 10_000_000;
            capture_frames += chunk as f64 * capture_ratio;
            let target = capture_frames.floor() as u64;
            while input_total < target {
                let take = (target - input_total).min(chunk as u64) as usize;
                pipeline.push_s16le(1, &chunk_bytes[..take * 2]).unwrap();
                input_total += take as u64;
            }
            pipeline.notify_capture_time(real_end_ns, input_total);
            let due = (real_end_ns as u128 * sample_rate as u128 / 1_000_000_000) as u64 - emitted;
            if due > 0 {
                let pts_ns = (emitted as u128 * 1_000_000_000 / sample_rate as u128) as i64;
                pipeline
                    .process_into(due as usize, &mut out, pts_ns)
                    .unwrap();
                emitted += due;
            }
        }
        let stats = pipeline.stats();
        assert_eq!(stats.output_frames, emitted);
        assert_eq!(stats.resampler_overrun_frames, 0, "{stats:?}");
        assert!(
            stats.resampler_underrun_frames <= 16,
            "underruns: {stats:?}"
        );
        assert_eq!(stats.mixer_dropped_samples, 0, "{stats:?}");
        let step = stats.resample_step;
        assert!(
            (step - capture_ratio).abs() < 60e-6,
            "step={step} measured={} ppm",
            stats.measured_clock_ppm
        );
    }
}
