//! Internal AAC-LC encoder (`no_std`, deterministic, no external libraries).
//!
//! Scope: 44.1/48 kHz, mono/stereo, CBR target bitrate, long blocks only, one
//! global scale factor per channel with ESC codebook 11 and a global-gain
//! search, plus filler so the access unit fills the configured target size.
//! Bit-exact golden fixtures live in `fixtures/aac_*.adts.hex`.
//!
//! Known limits (see `HANDOFF_OPT.md`): no psychoacoustic model, no M/S stereo,
//! no short blocks, no noise substitution. White noise reconstructs with low
//! SNR because every band shares one scale factor; tonal material is fine.

use alloc::vec;
use alloc::vec::Vec;

use crate::aac_tables::{
    BAND_COUNT, CB11_BITS, CB11_CODES, FFT_COS, FFT_SIN, MDCT_OUT_COS, MDCT_OUT_SIN, POW2_QUARTER,
    POW75_MANTISSA, QUANT_SCALE, SF_BITS, SF_CODES, SINE_HALF, SIN_PI_2048, SWB_OFFSET_1024_48,
};
use crate::audio::adts_header;
use crate::bitstream::BitWriter;
use crate::{AudioCodec, AudioParameters, CodecError};

/// Samples per AAC-LC long block (also samples per emitted frame).
pub const AAC_LC_FRAME_SAMPLES: usize = 1024;
/// Lowest bitrate accepted by [`AacLcEncoder`] (CBR target, bits per second).
pub const AAC_LC_MIN_BITRATE_BPS: u32 = 16_000;
/// Highest bitrate accepted by [`AacLcEncoder`] (CBR target, bits per second).
pub const AAC_LC_MAX_BITRATE_BPS: u32 = 320_000;

/// One encoded AAC-LC frame: the ADTS-framed frame (container/RTMP ready) and
/// the raw access unit for muxers that want to strip the header.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AacFrame {
    pub adts: Vec<u8>,
    pub access_unit: Vec<u8>,
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: u32,
    pub pts: i64,
    pub timebase_num: u32,
    pub timebase_den: u32,
}

#[derive(Clone, Copy, Debug)]
struct SampleAnchor {
    pts: i64,
    timebase_num: u32,
    timebase_den: u32,
    sample_offset: u64,
}

/// Stateful AAC-LC frame encoder. Feed interleaved S16_LE PCM with [`Self::encode_s16le`]
/// and drain the remaining samples with [`Self::flush`].
pub struct AacLcEncoder {
    parameters: AudioParameters,
    target_bytes: usize,
    prev: [[i32; AAC_LC_FRAME_SAMPLES]; 2],
    fifo: [Vec<i16>; 2],
    anchor: Option<SampleAnchor>,
}

impl AacLcEncoder {
    pub fn new(parameters: AudioParameters) -> Result<Self, CodecError> {
        if parameters.codec != AudioCodec::AacLc {
            return Err(CodecError::Invalid(
                "AAC-LC encoder requires AudioCodec::AacLc parameters",
            ));
        }
        if !matches!(parameters.sample_rate, 44_100 | 48_000) {
            return Err(CodecError::Invalid(
                "AAC-LC encoder supports 44100 or 48000 Hz",
            ));
        }
        if !(1..=2).contains(&parameters.channels) {
            return Err(CodecError::Invalid(
                "AAC-LC encoder supports 1 or 2 channels",
            ));
        }
        if !(AAC_LC_MIN_BITRATE_BPS..=AAC_LC_MAX_BITRATE_BPS).contains(&parameters.bitrate_bps) {
            return Err(CodecError::Invalid(
                "AAC-LC bitrate must be between 16000 and 320000 bps",
            ));
        }
        let target_bytes = (u64::from(parameters.bitrate_bps) * AAC_LC_FRAME_SAMPLES as u64
            / u64::from(parameters.sample_rate)
            / 8) as usize;
        Ok(Self {
            parameters,
            target_bytes,
            prev: [[0; AAC_LC_FRAME_SAMPLES]; 2],
            fifo: [Vec::new(), Vec::new()],
            anchor: None,
        })
    }

    pub fn parameters(&self) -> &AudioParameters {
        &self.parameters
    }

    /// Target access-unit size in bytes (without the 7-byte ADTS header).
    pub fn target_bytes(&self) -> usize {
        self.target_bytes
    }

    /// Encode interleaved S16_LE PCM. Buffers may have any frame count; complete
    /// 1024-sample blocks are emitted as frames, the remainder is kept until
    /// [`Self::flush`]. `pts`/timebase describe the first sample of `data` and
    /// are only used as the timeline anchor when the internal FIFO is empty.
    // TODO(opt-hw): FFT/MDCT is scalar f64 (2048-point radix-2 per channel per
    // block); evaluate AVX2/FMA (x64) and NEON (ARM64) butterflies, and avoid
    // rebuilding the whole frame ~20 times inside the gain/filler searches by
    // caching the quantized symbols. Also avoid the FIFO copy with a callback
    // writer over the capture ring buffer.
    pub fn encode_s16le(
        &mut self,
        data: &[u8],
        pts: i64,
        timebase_num: u32,
        timebase_den: u32,
    ) -> Result<Vec<AacFrame>, CodecError> {
        let channels = usize::from(self.parameters.channels);
        let frame_bytes = channels * 2;
        if !data.len().is_multiple_of(frame_bytes) {
            return Err(CodecError::Invalid(
                "AAC-LC input must be a whole number of interleaved S16_LE frames",
            ));
        }
        if data.is_empty() {
            return Ok(Vec::new());
        }
        if timebase_num == 0 || timebase_den == 0 {
            return Err(CodecError::Invalid(
                "AAC-LC input timebase must be non-zero",
            ));
        }
        if self.anchor.is_none() {
            self.anchor = Some(SampleAnchor {
                pts,
                timebase_num,
                timebase_den,
                sample_offset: 0,
            });
        }
        for frame in data.chunks_exact(frame_bytes) {
            for channel in 0..channels {
                let low = frame[channel * 2];
                let high = frame[channel * 2 + 1];
                self.fifo[channel].push(i16::from_le_bytes([low, high]));
            }
        }
        let mut frames = Vec::new();
        while self.fifo[0].len() >= AAC_LC_FRAME_SAMPLES {
            let block = self.take_block();
            frames.push(self.encode_block(&block)?);
        }
        Ok(frames)
    }

    /// Pad any buffered partial block with silence and emit it. Returns an empty
    /// vector when no samples are pending.
    pub fn flush(&mut self) -> Result<Vec<AacFrame>, CodecError> {
        if self.fifo[0].is_empty() {
            return Ok(Vec::new());
        }
        let channels = usize::from(self.parameters.channels);
        for samples in self.fifo.iter_mut().take(channels) {
            samples.resize(AAC_LC_FRAME_SAMPLES, 0);
        }
        let block = self.take_block();
        let frame = self.encode_block(&block)?;
        self.anchor = None;
        Ok(vec![frame])
    }

    fn take_block(&mut self) -> [[i32; AAC_LC_FRAME_SAMPLES]; 2] {
        let channels = usize::from(self.parameters.channels);
        let mut block = [[0_i32; AAC_LC_FRAME_SAMPLES]; 2];
        for (channel, samples) in block.iter_mut().enumerate().take(channels) {
            for (slot, sample) in samples
                .iter_mut()
                .zip(self.fifo[channel].drain(..AAC_LC_FRAME_SAMPLES))
            {
                *slot = i32::from(sample);
            }
        }
        block
    }

    fn encode_block(
        &mut self,
        block: &[[i32; AAC_LC_FRAME_SAMPLES]; 2],
    ) -> Result<AacFrame, CodecError> {
        let channels = usize::from(self.parameters.channels);
        let mut spectrum = [[0.0_f64; AAC_LC_FRAME_SAMPLES]; 2];
        for (channel, coefficients) in spectrum.iter_mut().enumerate().take(channels) {
            *coefficients = mdct_block(&self.prev[channel], &block[channel]);
            self.prev[channel] = block[channel];
        }
        let target = self.target_bytes;
        let mut low = 60_usize;
        let mut high = 316_usize;
        while low < high {
            let middle = (low + high) / 2;
            if build_frame(&spectrum, channels, middle, 0).len() <= target {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        let gain = low;
        if build_frame(&spectrum, channels, gain, 0).len() > target {
            return Err(CodecError::Invalid(
                "AAC-LC frame does not fit the configured bitrate",
            ));
        }
        let mut low_fill = 0_usize;
        let mut high_fill = 4_000_usize;
        while low_fill < high_fill {
            let middle = low_fill + (high_fill - low_fill).div_ceil(2);
            if build_frame(&spectrum, channels, gain, middle).len() <= target {
                low_fill = middle;
            } else {
                high_fill = middle - 1;
            }
        }
        let access_unit = build_frame(&spectrum, channels, gain, low_fill);
        let header = adts_header(&self.parameters, access_unit.len())?;
        let Some(anchor) = self.anchor.as_mut() else {
            return Err(CodecError::Invalid(
                "AAC-LC encoder timeline anchor is missing",
            ));
        };
        let numerator = i128::from(anchor.sample_offset) * i128::from(anchor.timebase_den);
        let denominator =
            i128::from(self.parameters.sample_rate) * i128::from(anchor.timebase_num.max(1));
        let offset_ticks = (numerator / denominator.max(1)) as i64;
        let pts = anchor.pts.saturating_add(offset_ticks);
        anchor.sample_offset = anchor
            .sample_offset
            .saturating_add(AAC_LC_FRAME_SAMPLES as u64);
        let timebase_num = anchor.timebase_num;
        let timebase_den = anchor.timebase_den;
        let mut adts = Vec::with_capacity(header.len() + access_unit.len());
        adts.extend_from_slice(&header);
        adts.extend_from_slice(&access_unit);
        Ok(AacFrame {
            adts,
            access_unit,
            sample_rate: self.parameters.sample_rate,
            channels: self.parameters.channels,
            samples: AAC_LC_FRAME_SAMPLES as u32,
            pts,
            timebase_num,
            timebase_den,
        })
    }
}

fn abs_f64(value: f64) -> f64 {
    if value < 0.0 {
        -value
    } else {
        value
    }
}

/// `a^0.75` for positive finite `a` using a 257-entry mantissa table and two
/// Newton iterations on `y^4 = m^3`. Bit-exact with the offline emulator.
fn pow75(a: f64) -> f64 {
    if a <= 0.0 {
        return 0.0;
    }
    let bits = a.to_bits();
    let exponent_field = ((bits >> 52) & 0x7ff) as i64;
    if exponent_field == 0 {
        return 0.0;
    }
    let raw_exponent = exponent_field - 1023;
    let mantissa = f64::from_bits((1023_u64 << 52) | (bits & ((1_u64 << 52) - 1)));
    let position = (mantissa - 1.0) * 256.0;
    let index = (position as usize).min(256);
    let fraction = if index >= 256 {
        0.0
    } else {
        position - index as f64
    };
    let mut estimate = POW75_MANTISSA[index]
        + (POW75_MANTISSA[(index + 1).min(256)] - POW75_MANTISSA[index]) * fraction;
    for _ in 0..2 {
        let ratio = mantissa / estimate;
        estimate = (3.0 * estimate + ratio * ratio * ratio) / 4.0;
    }
    let scaled_exponent = raw_exponent * 3;
    let quarter = scaled_exponent.div_euclid(4);
    let remainder = scaled_exponent.rem_euclid(4) as usize;
    let scale = f64::from_bits(((quarter + 1023) as u64) << 52);
    estimate * scale * POW2_QUARTER[remainder]
}

/// Quantize one MDCT coefficient with scale factor `scale_factor`.
fn q_int(value: f64, scale_factor: usize) -> u32 {
    let Some(scale) = QUANT_SCALE.get(scale_factor) else {
        return 0;
    };
    let magnitude = abs_f64(value) * *scale;
    if magnitude <= 0.0 {
        return 0;
    }
    (pow75(magnitude) + 0.4054) as u32
}

fn band_max(coefficients: &[f64; AAC_LC_FRAME_SAMPLES], band: usize) -> f64 {
    let start = usize::from(SWB_OFFSET_1024_48[band]);
    let end = usize::from(SWB_OFFSET_1024_48[band + 1]);
    let mut maximum = 0.0_f64;
    for value in &coefficients[start..end] {
        let magnitude = abs_f64(*value);
        if magnitude > maximum {
            maximum = magnitude;
        }
    }
    maximum
}

/// Smallest scale factor `>= gain` at which the band peak quantizes below the
/// escape range (8191), capped at 315. A gain of 316 returns 316 (all zero).
fn safe_sf(magnitude: f64, gain: usize) -> usize {
    if magnitude < 1e-9 {
        return gain;
    }
    let mut scale_factor = gain;
    while scale_factor < 315 && q_int(magnitude, scale_factor) > 8191 {
        scale_factor += 1;
    }
    scale_factor
}

fn cos_pi(index: usize) -> f64 {
    let reduced = index & 2047;
    if reduced <= 1024 {
        SIN_PI_2048[1024 - reduced]
    } else {
        -SIN_PI_2048[reduced - 1024]
    }
}

fn sin_pi(index: usize) -> f64 {
    let reduced = index & 2047;
    if reduced <= 1024 {
        SIN_PI_2048[reduced]
    } else {
        SIN_PI_2048[2048 - reduced]
    }
}

fn fft(re: &mut [f64; 2048], im: &mut [f64; 2048]) {
    const N: usize = 2048;
    let mut swapped = 0_usize;
    for index in 1..N {
        let mut bit = N >> 1;
        while swapped & bit != 0 {
            swapped ^= bit;
            bit >>= 1;
        }
        swapped ^= bit;
        if index < swapped {
            re.swap(index, swapped);
            im.swap(index, swapped);
        }
    }
    let mut length = 2;
    while length <= N {
        let step = N / length;
        let half = length / 2;
        let mut start = 0;
        while start < N {
            for k in 0..half {
                let twiddle = k * step;
                let wr = FFT_COS[twiddle];
                let wi = -FFT_SIN[twiddle];
                let first = start + k;
                let second = first + half;
                let tr = re[second] * wr - im[second] * wi;
                let ti = re[second] * wi + im[second] * wr;
                re[second] = re[first] - tr;
                im[second] = im[first] - ti;
                re[first] += tr;
                im[first] += ti;
            }
            start += length;
        }
        length <<= 1;
    }
}

/// MDCT of `cur` with 50 % overlap against the previous block, computed via a
/// pre-twiddled 2048-point FFT. The 2x32768 scaling matches the golden fixtures.
fn mdct_block(
    prev: &[i32; AAC_LC_FRAME_SAMPLES],
    cur: &[i32; AAC_LC_FRAME_SAMPLES],
) -> [f64; AAC_LC_FRAME_SAMPLES] {
    let mut re = [0.0_f64; 2048];
    let mut im = [0.0_f64; 2048];
    for (index, (re_slot, im_slot)) in re.iter_mut().zip(im.iter_mut()).enumerate() {
        let sample = if index < AAC_LC_FRAME_SAMPLES {
            prev[index]
        } else {
            cur[index - AAC_LC_FRAME_SAMPLES]
        };
        let window = if index < AAC_LC_FRAME_SAMPLES {
            SINE_HALF[index]
        } else {
            SINE_HALF[2 * AAC_LC_FRAME_SAMPLES - 1 - index]
        };
        let value = f64::from(sample) * 32768.0 * window;
        *re_slot = value * cos_pi(index);
        *im_slot = -value * sin_pi(index);
    }
    fft(&mut re, &mut im);
    let mut spectrum = [0.0_f64; AAC_LC_FRAME_SAMPLES];
    for (k, slot) in spectrum.iter_mut().enumerate() {
        *slot = 32768.0 * (MDCT_OUT_COS[k] * re[k] + MDCT_OUT_SIN[k] * im[k]);
    }
    spectrum
}

fn write_ics_info(writer: &mut BitWriter, max_sfb: usize) {
    writer.write_bit(false); // reserved
    writer.write_bits(0, 2); // ONLY_LONG_SEQUENCE
    writer.write_bit(false); // window_shape
    writer.write_bits(max_sfb as u64, 6);
    writer.write_bit(false); // predictor_present
}

fn encode_channel(
    writer: &mut BitWriter,
    coefficients: &[f64; AAC_LC_FRAME_SAMPLES],
    scale_factors: &mut [usize; BAND_COUNT],
    max_sfb: usize,
    global_gain: usize,
) {
    let mut band_types = [0_u8; BAND_COUNT];
    for (band, band_type) in band_types.iter_mut().enumerate().take(max_sfb) {
        let scale_factor = scale_factors[band];
        let end = usize::from(SWB_OFFSET_1024_48[band + 1]);
        let mut position = usize::from(SWB_OFFSET_1024_48[band]);
        let mut non_zero = false;
        while position < end {
            if q_int(coefficients[position], scale_factor) != 0
                || q_int(coefficients[position + 1], scale_factor) != 0
            {
                non_zero = true;
                break;
            }
            position += 2;
        }
        *band_type = if non_zero { 11 } else { 0 };
    }
    let mut band = 0;
    while band < max_sfb {
        let band_type = band_types[band];
        let mut run = 1;
        while band + run < max_sfb && band_types[band + run] == band_type && run < 30 {
            run += 1;
        }
        writer.write_bits(u64::from(band_type), 4);
        writer.write_bits(run as u64, 5);
        band += run;
    }
    let mut previous = global_gain as i32;
    for (band, band_type) in band_types.iter().enumerate().take(max_sfb) {
        if *band_type == 0 {
            continue;
        }
        let desired = (scale_factors[band].saturating_sub(60)).min(255) as i32;
        let diff = (desired - previous).clamp(-60, 60);
        previous += diff;
        scale_factors[band] = (previous.max(0) as usize) + 60;
        let index = (diff + 60) as usize;
        writer.write_bits(u64::from(SF_CODES[index]), SF_BITS[index]);
    }
    writer.write_bits(0, 3); // pulse_data_present, tns_data_present, gain_control_data_present
    for (band, band_type) in band_types.iter().enumerate().take(max_sfb) {
        if *band_type == 0 {
            continue;
        }
        let scale_factor = scale_factors[band];
        let end = usize::from(SWB_OFFSET_1024_48[band + 1]);
        let mut position = usize::from(SWB_OFFSET_1024_48[band]);
        while position < end {
            let x0 = coefficients[position];
            let x1 = coefficients[position + 1];
            let q0 = q_int(x0, scale_factor).min(16);
            let q1 = q_int(x1, scale_factor).min(16);
            let index = (q0 * 17 + q1) as usize;
            writer.write_bits(u64::from(CB11_CODES[index]), CB11_BITS[index]);
            if q0 != 0 {
                writer.write_bit(x0 < 0.0);
            }
            if q1 != 0 {
                writer.write_bit(x1 < 0.0);
            }
            for (value, quantized) in [(x0, q0), (x1, q1)] {
                if quantized == 16 {
                    let escaped = q_int(value, scale_factor).clamp(16, 8191);
                    let length = 31 - escaped.leading_zeros();
                    writer.write_bits((1_u64 << (length - 3)) - 2, (length - 3) as u8);
                    writer.write_bits(u64::from(escaped & ((1_u32 << length) - 1)), length as u8);
                }
            }
            position += 2;
        }
    }
}

/// Build one raw AAC-LC access unit (SCE or CPE + optional filler + ID_END).
fn build_frame(
    spectrum: &[[f64; AAC_LC_FRAME_SAMPLES]; 2],
    channels: usize,
    gain: usize,
    filler: usize,
) -> Vec<u8> {
    let mut scale_factors = [[0_usize; BAND_COUNT]; 2];
    for (channel, factors) in scale_factors.iter_mut().enumerate().take(channels) {
        for (band, factor) in factors.iter_mut().enumerate() {
            *factor = safe_sf(band_max(&spectrum[channel], band), gain);
        }
    }
    let mut max_sfb = 0_usize;
    for (channel, factors) in scale_factors.iter().enumerate().take(channels) {
        for (band, factor) in factors.iter().enumerate() {
            if q_int(band_max(&spectrum[channel], band), *factor) >= 1 {
                max_sfb = max_sfb.max(band + 1);
            }
        }
    }
    if max_sfb == 0 {
        max_sfb = 1;
    }
    let mut global_gains = [0_usize; 2];
    for channel in 0..channels {
        let mut global_gain = gain.saturating_sub(60);
        for (band, factors) in scale_factors[channel].iter().enumerate().take(max_sfb) {
            if q_int(band_max(&spectrum[channel], band), *factors) >= 1 {
                global_gain = factors.saturating_sub(60).min(255);
                break;
            }
        }
        global_gains[channel] = global_gain;
    }
    let mut writer = BitWriter::new();
    if channels == 1 {
        writer.write_bits(0, 3); // ID_SCE
        writer.write_bits(0, 4);
        writer.write_bits(global_gains[0] as u64, 8);
        write_ics_info(&mut writer, max_sfb);
        let mut channel_factors = scale_factors[0];
        encode_channel(
            &mut writer,
            &spectrum[0],
            &mut channel_factors,
            max_sfb,
            global_gains[0],
        );
    } else {
        writer.write_bits(1, 3); // ID_CPE
        writer.write_bits(0, 4);
        writer.write_bit(true); // common_window
        write_ics_info(&mut writer, max_sfb);
        writer.write_bits(0, 2); // ms_mask_present = 0
        for channel in 0..2 {
            writer.write_bits(global_gains[channel] as u64, 8);
            let mut channel_factors = scale_factors[channel];
            encode_channel(
                &mut writer,
                &spectrum[channel],
                &mut channel_factors,
                max_sfb,
                global_gains[channel],
            );
        }
    }
    let mut remaining = filler;
    while remaining > 0 {
        let count = remaining.min(269);
        writer.write_bits(6, 3); // ID_FIL
        if count < 15 {
            writer.write_bits(count as u64, 4);
        } else {
            writer.write_bits(15, 4);
            writer.write_bits((count - 14) as u64, 8);
        }
        writer.write_bits(0, 4); // extension_type = fill
        let mut bits_left = count * 8 - 4;
        while bits_left >= 8 {
            writer.write_bits(0, 8);
            bits_left -= 8;
        }
        if bits_left > 0 {
            writer.write_bits(0, bits_left as u8);
        }
        remaining -= count;
    }
    writer.write_bits(7, 3); // ID_END
    writer.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fabs(value: f64) -> f64 {
        if value < 0.0 {
            -value
        } else {
            value
        }
    }

    fn decode_hex(text: &str) -> Vec<u8> {
        fn nibble(byte: u8) -> u8 {
            match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => 0,
            }
        }
        let bytes = text.trim().as_bytes();
        assert!(bytes.len().is_multiple_of(2));
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| (nibble(pair[0]) << 4) | nibble(pair[1]))
            .collect()
    }

    fn interleave(channels: &[Vec<i16>]) -> Vec<u8> {
        let frames = channels[0].len();
        let mut data = Vec::with_capacity(frames * channels.len() * 2);
        for index in 0..frames {
            for channel in channels {
                data.extend_from_slice(&channel[index].to_le_bytes());
            }
        }
        data
    }

    fn encode_fixture(
        parameters: AudioParameters,
        channels: &[Vec<i16>],
        buffer_frames: usize,
    ) -> Vec<u8> {
        let mut encoder = AacLcEncoder::new(parameters.clone()).unwrap();
        let mut output = Vec::new();
        let total = channels[0].len();
        let mut position = 0;
        while position < total {
            let end = (position + buffer_frames).min(total);
            let slice: Vec<Vec<i16>> = channels
                .iter()
                .map(|channel| channel[position..end].to_vec())
                .collect();
            let data = interleave(&slice);
            let frames = encoder
                .encode_s16le(&data, position as i64, 1, parameters.sample_rate)
                .unwrap();
            for frame in frames {
                output.extend_from_slice(&frame.adts);
            }
            position = end;
        }
        for frame in encoder.flush().unwrap() {
            output.extend_from_slice(&frame.adts);
        }
        output
    }

    fn adts_frame_lengths(data: &[u8]) -> Vec<usize> {
        let mut lengths = Vec::new();
        let mut offset = 0;
        while offset < data.len() {
            assert_eq!(data[offset], 0xff);
            assert_eq!(data[offset + 1] & 0xf6, 0xf0);
            let length = ((data[offset + 3] as usize & 3) << 11)
                | ((data[offset + 4] as usize) << 3)
                | ((data[offset + 5] as usize >> 5) & 7);
            lengths.push(length);
            offset += length;
        }
        assert_eq!(offset, data.len());
        lengths
    }

    fn fixture_stereo_48k() -> (AudioParameters, Vec<Vec<i16>>) {
        let mut left = Vec::new();
        let mut right = Vec::new();
        for index in 0..2048_i64 {
            let sample = ((index * 97 + 13) % 2001 - 1000) as i16;
            left.push(sample);
            right.push(sample / 2);
        }
        (
            AudioParameters {
                codec: AudioCodec::AacLc,
                sample_rate: 48_000,
                channels: 2,
                bitrate_bps: 128_000,
            },
            vec![left, right],
        )
    }

    #[test]
    fn pow75_matches_reference_vectors() {
        let vectors: [(f64, u32); 10] = [
            (114.326_441_74, 35),
            (26_224.589_053, 2_061),
            (672.612_403_75, 132),
            (2_171.976_868, 318),
            (125.180_440_47, 37),
            (42.167_092_31, 16),
            (71_162.732_616, 4_357),
            (105.914_533_79, 33),
            (143_194.496_41, 7_361),
            (231.255_469_33, 59),
        ];
        for (input, expected) in vectors {
            let quantized = (pow75(input) + 0.4054) as u32;
            assert_eq!(quantized, expected, "input {input}");
        }
        assert_eq!(pow75(0.0), 0.0);
        assert_eq!(pow75(-1.0), 0.0);
    }

    #[test]
    fn mdct_matches_reference_spectrum() {
        let sequence: Vec<i32> = (0..2048)
            .map(|index| ((index * 37 + 11) % 2001) - 1000)
            .collect();
        let prev: [i32; AAC_LC_FRAME_SAMPLES] = core::array::from_fn(|index| sequence[index]);
        let cur: [i32; AAC_LC_FRAME_SAMPLES] = core::array::from_fn(|index| sequence[1024 + index]);
        let spectrum = mdct_block(&prev, &cur);
        let expected = [
            476_555_172_443.970_7_f64,
            -1_041_154_783_108.895_8,
            5_238_634_284_818.729,
            -3_515_763_452_365.704,
            -1_085_917_934_698.327_4,
            2_670_417_909_504.955_6,
            -1_109_837_640_619.861_8,
            -976_281_509_382.842_8,
        ];
        for (index, reference) in expected.iter().enumerate() {
            let tolerance = 1e-9 * fabs(*reference);
            assert!(
                fabs(spectrum[index] - reference) <= tolerance,
                "bin {index}: got {} expected {reference}",
                spectrum[index]
            );
        }
        let maximum = spectrum
            .iter()
            .map(|value| fabs(*value))
            .fold(0.0_f64, f64::max);
        assert!(
            fabs(maximum - 3.674_4e14) <= 3.674_4e14 * 1e-4,
            "max {maximum}"
        );
    }

    #[test]
    fn golden_stereo_48k_128k_matches_fixture() {
        let (parameters, channels) = fixture_stereo_48k();
        let golden = decode_hex(include_str!("../fixtures/aac_stereo_48k_128k.adts.hex"));
        let encoded = encode_fixture(parameters.clone(), &channels, 1024);
        assert_eq!(encoded, golden);
        assert_eq!(encoded.len(), 696);
        let lengths = adts_frame_lengths(&encoded);
        assert_eq!(lengths.len(), 2);
        for length in lengths {
            assert!(length - 7 <= 341, "AU {} exceeds target 341", length - 7);
        }
        // Buffer chunking must not change the bitstream.
        let chunked = encode_fixture(parameters, &channels, 960);
        assert_eq!(chunked, golden);
    }

    #[test]
    fn golden_mono_48k_64k_matches_fixture() {
        let samples: Vec<i16> = (0..1024_i64)
            .map(|index| ((index * 53 + 7) % 1501 - 750) as i16)
            .collect();
        let parameters = AudioParameters {
            codec: AudioCodec::AacLc,
            sample_rate: 48_000,
            channels: 1,
            bitrate_bps: 64_000,
        };
        let golden = decode_hex(include_str!("../fixtures/aac_mono_48k_64k.adts.hex"));
        let encoded = encode_fixture(parameters, &[samples], 1024);
        assert_eq!(encoded, golden);
        assert_eq!(encoded.len(), 177);
        assert_eq!(adts_frame_lengths(&encoded).len(), 1);
    }

    #[test]
    fn golden_stereo_44k1_128k_matches_fixture() {
        let left: Vec<i16> = (0..1024_i64)
            .map(|index| ((index * 71 + 5) % 1201 - 600) as i16)
            .collect();
        let right: Vec<i16> = (0..1024).map(|index| left[1023 - index]).collect();
        let parameters = AudioParameters {
            codec: AudioCodec::AacLc,
            sample_rate: 44_100,
            channels: 2,
            bitrate_bps: 128_000,
        };
        let golden = decode_hex(include_str!("../fixtures/aac_stereo_44k1_128k.adts.hex"));
        let encoded = encode_fixture(parameters, &[left, right], 1024);
        assert_eq!(encoded, golden);
        assert_eq!(encoded.len(), 378);
        assert_eq!(adts_frame_lengths(&encoded).len(), 1);
    }

    #[test]
    fn golden_silence_48k_128k_matches_fixture() {
        let parameters = AudioParameters {
            codec: AudioCodec::AacLc,
            sample_rate: 48_000,
            channels: 2,
            bitrate_bps: 128_000,
        };
        let silence = vec![0_i16; 1024];
        let golden = decode_hex(include_str!("../fixtures/aac_silence_48k_128k.adts.hex"));
        let encoded = encode_fixture(parameters, &[silence.clone(), silence], 1024);
        assert_eq!(encoded, golden);
        assert_eq!(encoded.len(), 348);
        assert_eq!(adts_frame_lengths(&encoded)[0] - 7, 341);
    }

    #[test]
    fn frames_carry_adts_headers_and_monotonic_pts() {
        let parameters = AudioParameters {
            codec: AudioCodec::AacLc,
            sample_rate: 48_000,
            channels: 2,
            bitrate_bps: 128_000,
        };
        let mut encoder = AacLcEncoder::new(parameters).unwrap();
        assert_eq!(encoder.target_bytes(), 341);
        let mut frames = Vec::new();
        let mut sent = 0_i64;
        for _ in 0..25 {
            let mut buffer = Vec::with_capacity(960 * 4);
            for sample in 0..960 {
                let value: i16 = if (sample < 480) == ((sent / 960) % 2 == 0) {
                    1_000
                } else {
                    -1_000
                };
                buffer.extend_from_slice(&value.to_le_bytes());
                buffer.extend_from_slice(&value.to_le_bytes());
            }
            frames.extend(encoder.encode_s16le(&buffer, sent, 1, 48_000).unwrap());
            sent += 960;
        }
        // 24000 samples -> 23 full frames, flush pads the remaining 448 samples.
        assert_eq!(frames.len(), 23);
        let flushed = encoder.flush().unwrap();
        assert_eq!(flushed.len(), 1);
        frames.extend(flushed);
        assert!(encoder.flush().unwrap().is_empty());
        let mut previous_pts = -1_i64;
        let mut total_samples = 0_u32;
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(frame.samples, 1024);
            assert_eq!(frame.pts, index as i64 * 1024);
            assert!(frame.pts > previous_pts);
            previous_pts = frame.pts;
            assert_eq!(&frame.adts[..2], &[0xff, 0xf1]);
            assert_eq!(frame.adts.len(), frame.access_unit.len() + 7);
            assert!(frame.access_unit.len() <= 341);
            total_samples += frame.samples;
        }
        assert_eq!(total_samples, 24 * 1024);
        assert_eq!(frames.last().unwrap().pts, 23 * 1024);
    }

    #[test]
    fn nanosecond_timebase_aac_pts_is_monotonic() {
        let parameters = AudioParameters {
            codec: AudioCodec::AacLc,
            sample_rate: 48_000,
            channels: 2,
            bitrate_bps: 128_000,
        };
        let mut encoder = AacLcEncoder::new(parameters).unwrap();
        let mut frames = Vec::new();
        for buffer in 0..3 {
            let data = vec![0_u8; 960 * 4];
            frames.extend(
                encoder
                    .encode_s16le(
                        &data,
                        5_000_000 + i64::from(buffer) * 20_000_000,
                        1,
                        1_000_000_000,
                    )
                    .unwrap(),
            );
        }
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].pts, 5_000_000);
        assert_eq!(frames[0].timebase_den, 1_000_000_000);
        assert!(frames[1].pts > frames[0].pts);
        assert_eq!(frames[1].pts - frames[0].pts, 21_333_333);
    }

    #[test]
    fn configuration_and_input_validation() {
        let valid = |codec, rate, channels, bitrate_bps| AudioParameters {
            codec,
            sample_rate: rate,
            channels,
            bitrate_bps,
        };
        assert!(AacLcEncoder::new(valid(AudioCodec::PcmS16Le, 48_000, 2, 128_000)).is_err());
        assert!(AacLcEncoder::new(valid(AudioCodec::AacLc, 22_050, 2, 128_000)).is_err());
        assert!(AacLcEncoder::new(valid(AudioCodec::AacLc, 48_000, 3, 128_000)).is_err());
        assert!(AacLcEncoder::new(valid(AudioCodec::AacLc, 48_000, 2, 8_000)).is_err());
        assert!(AacLcEncoder::new(valid(AudioCodec::AacLc, 48_000, 2, 400_000)).is_err());
        assert!(AacLcEncoder::new(valid(AudioCodec::AacLc, 48_000, 2, 16_000)).is_ok());
        assert!(AacLcEncoder::new(valid(AudioCodec::AacLc, 44_100, 1, 320_000)).is_ok());

        let mut encoder = AacLcEncoder::new(valid(AudioCodec::AacLc, 48_000, 2, 128_000)).unwrap();
        assert!(encoder.encode_s16le(&[0, 1, 2], 0, 1, 48_000).is_err());
        assert!(encoder.encode_s16le(&[], 0, 1, 48_000).unwrap().is_empty());
        assert!(encoder.encode_s16le(&[0; 4], 0, 0, 48_000).is_err());
        assert!(encoder.flush().unwrap().is_empty());
    }

    #[test]
    fn encoder_is_deterministic() {
        let (parameters, channels) = fixture_stereo_48k();
        let first = encode_fixture(parameters.clone(), &channels, 960);
        let second = encode_fixture(parameters, &channels, 512);
        assert_eq!(first, second);
    }
}
