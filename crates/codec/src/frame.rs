use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum PixelFormat {
    Rgba8,
    Bgra8,
    Nv12,
    Yuv420p,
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
