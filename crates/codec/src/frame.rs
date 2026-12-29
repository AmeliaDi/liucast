use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum PixelFormat {
    Rgba8,
    Bgra8,
    /// Packed blue-first 4-byte layout whose 4th byte is padding (XRGB8888).
    Bgrx8,
    /// Packed red-first 4-byte layout whose 4th byte is padding (RGBX8888).
    Rgbx8,
    Nv12,
    Yuv420p,
    /// 10-bit 4:2:0 semi-planar (`P010`): little-endian `u16` samples whose
    /// top 10 bits carry the value (`v10 = v8 << 2` for studio range).
    P010,
}

impl PixelFormat {
    /// True for packed 8-bit layouts with 4 bytes per pixel (RGBA family).
    pub const fn is_4byte(self) -> bool {
        matches!(self, Self::Rgba8 | Self::Bgra8 | Self::Bgrx8 | Self::Rgbx8)
    }

    /// True when the 4th byte is padding instead of an alpha channel.
    pub const fn has_padding_byte(self) -> bool {
        matches!(self, Self::Bgrx8 | Self::Rgbx8)
    }

    /// True when the channels are stored blue-first (BGRA/BGRX).
    pub const fn is_blue_first(self) -> bool {
        matches!(self, Self::Bgra8 | Self::Bgrx8)
    }

    /// Bytes per pixel for packed layouts, `0` for planar/YUV formats.
    pub const fn packed_bytes(self) -> usize {
        if self.is_4byte() {
            4
        } else {
            0
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawVideoFrame {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub stride: usize,
    pub pts: i64,
    pub dts: i64,
    pub timebase_num: u32,
    pub timebase_den: u32,
    pub data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum AudioSampleFormat {
    PcmS16Le,
    PcmF32Le,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawAudioBuffer {
    pub sample_rate: u32,
    pub channels: u16,
    pub format: AudioSampleFormat,
    pub pts: i64,
    pub timebase_num: u32,
    pub timebase_den: u32,
    pub data: Vec<u8>,
}
