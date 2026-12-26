use alloc::vec::Vec;

use crate::Codec;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum BitstreamFormat {
    AnnexB,
    Avcc,
    Hvcc,
    Obu,
    Vp9,
    AacRaw,
    AacAdts,
    OpusPacket,
    FlacFrame,
    PcmS16Le,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncodedPacket {
    pub codec: Codec,
    pub track_id: u64,
    pub pts: i64,
    pub dts: i64,
    pub timebase_num: u32,
    pub timebase_den: u32,
    pub duration: u64,
    pub keyframe: bool,
    pub format: BitstreamFormat,
    pub data: Vec<u8>,
}

impl EncodedPacket {
    pub fn new(codec: Codec, pts: i64, data: Vec<u8>) -> Self {
        Self {
            codec,
            track_id: 0,
            pts,
            dts: pts,
            timebase_num: 1,
            timebase_den: 1_000,
            duration: 0,
            keyframe: false,
            format: BitstreamFormat::Unknown,
            data,
        }
    }

    pub fn with_dts(mut self, dts: i64) -> Self {
        self.dts = dts;
        self
    }

    pub fn with_track(mut self, track_id: u64) -> Self {
        self.track_id = track_id;
        self
    }

    pub fn with_timebase(mut self, numerator: u32, denominator: u32) -> Self {
        self.timebase_num = numerator;
        self.timebase_den = denominator;
        self
    }

    pub fn with_format(mut self, format: BitstreamFormat) -> Self {
        self.format = format;
        self
    }

    pub fn with_keyframe(mut self, keyframe: bool) -> Self {
        self.keyframe = keyframe;
        self
    }

    pub fn with_duration(mut self, duration: u64) -> Self {
        self.duration = duration;
        self
    }

    pub fn composition_offset(&self) -> i64 {
        self.pts - self.dts
    }

    pub fn rescaled_to(&self, numerator: u32, denominator: u32) -> Self {
        let scale = |value: i64| -> i64 {
            if self.timebase_num == numerator && self.timebase_den == denominator {
                return value;
            }
            let scale_num = i128::from(self.timebase_num) * i128::from(denominator);
            let scale_den = i128::from(self.timebase_den.max(1)) * i128::from(numerator.max(1));
            let value = i128::from(value) * scale_num;
            if value >= 0 {
                (value / scale_den) as i64
            } else {
                -((-value) / scale_den) as i64
            }
        };
        Self {
            pts: scale(self.pts),
            dts: scale(self.dts),
            duration: scale(self.duration as i64).max(0) as u64,
            timebase_num: numerator,
            timebase_den: denominator,
            ..self.clone()
        }
    }

    pub fn timestamp_ms(&self, timestamp: i64) -> u64 {
        if timestamp <= 0 {
            return 0;
        }
        let value = i128::from(timestamp) * i128::from(self.timebase_num) * 1_000
            / i128::from(self.timebase_den.max(1));
        value.min(i128::from(u64::MAX)) as u64
    }

    pub fn pts_ms(&self) -> u64 {
        self.timestamp_ms(self.pts)
    }

    pub fn dts_ms(&self) -> u64 {
        self.timestamp_ms(self.dts)
    }

    pub fn validate(&self) -> Result<(), crate::CodecError> {
        if self.timebase_num == 0 || self.timebase_den == 0 {
            return Err(crate::CodecError::Invalid(
                "packet timebase must be non-zero",
            ));
        }
        if self.dts > self.pts {
            return Err(crate::CodecError::Invalid("packet DTS exceeds PTS"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn timestamps_rescale_and_keep_composition_offset() {
        let packet = EncodedPacket::new(Codec::Video(crate::VideoCodec::H264), 90_000, vec![1])
            .with_dts(89_000)
            .with_timebase(1, 90_000)
            .with_duration(1_500);
        assert_eq!(packet.composition_offset(), 1_000);
        let rescaled = packet.rescaled_to(1, 1_000);
        assert_eq!(rescaled.pts, 1_000);
        assert_eq!(rescaled.dts, 988);
        assert_eq!(rescaled.duration, 16);
        assert_eq!(rescaled.pts_ms(), 1_000);
        rescaled.validate().unwrap();
    }
}
