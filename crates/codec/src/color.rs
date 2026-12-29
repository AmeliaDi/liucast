//! Bitstream color metadata (ITU-T H.273 code points) shared by the parameter
//! sets emitted in `video.rs`.
//!
//! The codec crate is `no_std` and does not depend on `liucast-video`, so the
//! mapping from `liucast_video::ColorInfo` lives in the encoder/app layer and
//! reaches this module as plain code points.

/// Color description carried by SPS VUI (H.264/H.265) or `color_config`
/// (AV1). Defaults to BT.709 primaries/transfer/matrix with studio range,
/// matching the historical hardcoded parameter sets.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct VideoColorInfo {
    /// `colour_primaries` (H.273). `1` = BT.709, `9` = BT.2020.
    pub primaries: u8,
    /// `transfer_characteristics` (H.273). `1` = SDR/BT.709, `16` = PQ,
    /// `18` = HLG.
    pub transfer: u8,
    /// `matrix_coeffs` (H.273). `1` = BT.709, `9` = BT.2020 non-constant.
    pub matrix: u8,
    /// `video_full_range_flag` / AV1 `color_range`.
    pub full_range: bool,
}

impl VideoColorInfo {
    /// BT.709 primaries/transfer/matrix, studio (limited) range.
    pub const BT709_LIMITED: Self = Self {
        primaries: 1,
        transfer: 1,
        matrix: 1,
        full_range: false,
    };

    /// BT.709 primaries/transfer/matrix, full range.
    pub const BT709_FULL: Self = Self {
        full_range: true,
        ..Self::BT709_LIMITED
    };

    /// BT.2020 primaries, SDR transfer, BT.2020 matrix, studio range.
    pub const BT2020_SDR_LIMITED: Self = Self {
        primaries: 9,
        transfer: 1,
        matrix: 9,
        full_range: false,
    };

    /// BT.2020 primaries, PQ (SMPTE ST 2084) transfer, BT.2020 matrix, studio
    /// range (the HDR10 broadcast convention).
    pub const BT2020_PQ_LIMITED: Self = Self {
        primaries: 9,
        transfer: 16,
        matrix: 9,
        full_range: false,
    };

    /// BT.2020 primaries, HLG transfer, BT.2020 matrix, studio range.
    pub const BT2020_HLG_LIMITED: Self = Self {
        primaries: 9,
        transfer: 18,
        matrix: 9,
        full_range: false,
    };
}

impl Default for VideoColorInfo {
    fn default() -> Self {
        Self::BT709_LIMITED
    }
}

impl VideoColorInfo {
    pub const fn new(primaries: u8, transfer: u8, matrix: u8, full_range: bool) -> Self {
        Self {
            primaries,
            transfer,
            matrix,
            full_range,
        }
    }

    /// Builds the metadata from the enum-style selectors used by the CLI and
    /// UI: `matrix` `0=BT.709/1=BT.2020`, `range` `0=limited/1=full`,
    /// `transfer` `0=SDR/1=PQ/2=HLG`. Invalid selectors clamp to BT.709/SDR.
    pub const fn from_selectors(matrix: u8, range: u8, transfer: u8) -> Self {
        let primaries_matrix = if matrix == 0 { 1 } else { 9 };
        let transfer_code = match transfer {
            1 => 16,
            2 => 18,
            _ => 1,
        };
        Self {
            primaries: primaries_matrix,
            transfer: transfer_code,
            matrix: primaries_matrix,
            full_range: range != 0,
        }
    }

    /// True when this is the legacy BT.709 studio-range header.
    pub const fn is_bt709_limited(self) -> bool {
        self.primaries == 1 && self.transfer == 1 && self.matrix == 1 && !self.full_range
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selectors_map_to_h273_code_points() {
        assert_eq!(
            VideoColorInfo::from_selectors(0, 0, 0),
            VideoColorInfo::BT709_LIMITED
        );
        assert_eq!(
            VideoColorInfo::from_selectors(0, 1, 0),
            VideoColorInfo::BT709_FULL
        );
        assert_eq!(
            VideoColorInfo::from_selectors(1, 0, 1),
            VideoColorInfo::BT2020_PQ_LIMITED
        );
        assert_eq!(
            VideoColorInfo::from_selectors(1, 0, 2),
            VideoColorInfo::BT2020_HLG_LIMITED
        );
        assert_eq!(
            VideoColorInfo::from_selectors(1, 0, 0),
            VideoColorInfo::BT2020_SDR_LIMITED
        );
        // Out-of-range selectors fall back honestly to BT.709/SDR.
        assert_eq!(
            VideoColorInfo::from_selectors(7, 2, 9),
            VideoColorInfo::new(9, 1, 9, true)
        );
    }

    #[test]
    fn defaults_are_bt709_limited() {
        assert_eq!(VideoColorInfo::default(), VideoColorInfo::BT709_LIMITED);
        assert!(VideoColorInfo::default().is_bt709_limited());
        const { assert!(!VideoColorInfo::BT2020_PQ_LIMITED.full_range) };
        assert_eq!(VideoColorInfo::BT2020_PQ_LIMITED.primaries, 9);
        assert_eq!(VideoColorInfo::BT2020_PQ_LIMITED.transfer, 16);
        assert_eq!(VideoColorInfo::BT2020_HLG_LIMITED.transfer, 18);
    }
}
