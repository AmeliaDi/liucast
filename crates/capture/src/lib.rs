mod inspect;
#[cfg(target_os = "linux")]
mod linux;
mod native;
#[cfg(any(target_os = "windows", test))]
mod wasapi_format;
#[cfg(target_os = "windows")]
mod windows;

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::time::Instant;

use liucast_codec::{AudioSampleFormat, PixelFormat, RawAudioBuffer, RawVideoFrame};

pub use inspect::{
    inspect_peripherals, AudioInspect, DisplayInspect, DrmCardInspect, PeripheralInspect,
};

/// Returns available V4L2 video devices as `(path, name)` pairs.
/// On non-Linux platforms returns an empty vec.
pub fn list_video_devices() -> Vec<(String, String)> {
    #[cfg(target_os = "linux")]
    {
        linux::enumerate_video_devices()
            .into_iter()
            .map(|d| (d.path.to_string_lossy().into_owned(), d.name))
            .collect()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CaptureBackendKind {
    Synthetic,
    PipeWire,
    WaylandPortal,
    DrmKms,
    V4l2,
    DxgiDesktopDuplication,
    WindowsGraphicsCapture,
    Alsa,
    Wasapi,
    ScreenCaptureKit,
    CoreAudio,
}

impl CaptureBackendKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Synthetic => "synthetic",
            Self::PipeWire => "pipewire",
            Self::WaylandPortal => "wayland-portal",
            Self::DrmKms => "drm-kms",
            Self::V4l2 => "v4l2",
            Self::DxgiDesktopDuplication => "dxgi-desktop-duplication",
            Self::WindowsGraphicsCapture => "windows-graphics-capture",
            Self::Alsa => "alsa",
            Self::Wasapi => "wasapi",
            Self::ScreenCaptureKit => "screencapturekit",
            Self::CoreAudio => "coreaudio",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CaptureAvailability {
    Live,
    Detected,
    Contract,
    /// Platform backend is planned but not implemented.
    Pending,
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CaptureBackendInfo {
    pub kind: CaptureBackendKind,
    pub name: String,
    pub video: bool,
    pub audio: bool,
    pub availability: CaptureAvailability,
    pub reason: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VideoCaptureSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub format: PixelFormat,
    /// Optional backend-specific source target (PipeWire node name/id).
    pub source: Option<String>,
}

impl VideoCaptureSettings {
    pub fn new(width: u32, height: u32, fps: u32) -> Self {
        Self {
            width,
            height,
            fps: fps.max(1),
            format: PixelFormat::Rgba8,
            source: None,
        }
    }

    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AudioCaptureSettings {
    pub sample_rate: u32,
    pub channels: u16,
    /// Optional backend-specific device name (ALSA PCM name).
    pub device: Option<String>,
}

impl AudioCaptureSettings {
    pub fn new(sample_rate: u32, channels: u16) -> Self {
        Self {
            sample_rate: sample_rate.max(1),
            channels: channels.max(1),
            device: None,
        }
    }

    pub fn with_device(mut self, device: impl Into<String>) -> Self {
        self.device = Some(device.into());
        self
    }
}

#[derive(Debug)]
pub enum CaptureError {
    InvalidConfig(String),
    NotLive {
        backend: CaptureBackendKind,
        reason: String,
    },
    Backend(String),
    Timeout,
    UnsupportedFormat {
        format: PixelFormat,
    },
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(f, "invalid capture configuration: {message}"),
            Self::NotLive { backend, reason } => {
                write!(f, "{} is not live: {reason}", backend.name())
            }
            Self::Backend(message) => write!(f, "capture backend error: {message}"),
            Self::Timeout => write!(f, "capture timed out waiting for a frame"),
            Self::UnsupportedFormat { format } => {
                write!(f, "capture backend does not produce {format:?} frames")
            }
        }
    }
}

impl std::error::Error for CaptureError {}

pub trait VideoCaptureSource: Send {
    fn info(&self) -> CaptureBackendInfo;
    fn next_frame(&mut self) -> Result<RawVideoFrame, CaptureError>;

    /// Wall-clock instant when the most recently returned frame arrived from
    /// the capture backend. Used to synchronize video with audio and to
    /// measure end-to-end capture-to-sink latency.
    fn last_frame_instant(&self) -> Option<Instant> {
        None
    }
}

pub trait AudioCaptureSource: Send {
    fn info(&self) -> CaptureBackendInfo;
    fn next_buffer(&mut self) -> Result<RawAudioBuffer, CaptureError>;

    /// Wall-clock instant corresponding to the first sample of the most
    /// recently returned buffer.
    fn last_buffer_start_instant(&self) -> Option<Instant> {
        None
    }
}

pub trait CaptureBackend: Send + Sync {
    fn info(&self) -> CaptureBackendInfo;

    fn open_video(
        &self,
        _settings: &VideoCaptureSettings,
    ) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
        Err(CaptureError::NotLive {
            backend: self.info().kind,
            reason: "video capture is not supported by this backend".into(),
        })
    }

    fn open_audio(
        &self,
        _settings: &AudioCaptureSettings,
    ) -> Result<Box<dyn AudioCaptureSource>, CaptureError> {
        Err(CaptureError::NotLive {
            backend: self.info().kind,
            reason: "audio capture is not supported by this backend".into(),
        })
    }
}

#[derive(Default)]
pub struct SyntheticCaptureBackend;

impl CaptureBackend for SyntheticCaptureBackend {
    fn info(&self) -> CaptureBackendInfo {
        CaptureBackendInfo {
            kind: CaptureBackendKind::Synthetic,
            name: "LiuCast synthetic capture".into(),
            video: true,
            audio: true,
            availability: CaptureAvailability::Live,
            reason: "deterministic RGBA/PCM source for tests and previews".into(),
        }
    }

    fn open_video(
        &self,
        settings: &VideoCaptureSettings,
    ) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
        if settings.width == 0 || settings.height == 0 {
            return Err(CaptureError::InvalidConfig(
                "synthetic video dimensions must be non-zero".into(),
            ));
        }
        Ok(Box::new(SyntheticVideoSource {
            settings: settings.clone(),
            frame_index: 0,
            info: self.info(),
        }))
    }

    fn open_audio(
        &self,
        settings: &AudioCaptureSettings,
    ) -> Result<Box<dyn AudioCaptureSource>, CaptureError> {
        Ok(Box::new(SyntheticAudioSource {
            settings: settings.clone(),
            sample_index: 0,
            info: self.info(),
        }))
    }
}

struct SyntheticVideoSource {
    settings: VideoCaptureSettings,
    frame_index: u64,
    info: CaptureBackendInfo,
}

impl VideoCaptureSource for SyntheticVideoSource {
    fn info(&self) -> CaptureBackendInfo {
        self.info.clone()
    }

    // TODO(opt-hw): synthetic fill is a test-pattern generator; replace it with
    // capture-backed DMA-BUF/D3D11 textures and SIMD/NEON color conversion in production.
    fn next_frame(&mut self) -> Result<RawVideoFrame, CaptureError> {
        let bytes_per_pixel = match self.settings.format {
            PixelFormat::Rgba8 | PixelFormat::Bgra8 | PixelFormat::Bgrx8 | PixelFormat::Rgbx8 => 4,
            PixelFormat::Nv12 => 3,
            PixelFormat::Yuv420p => 3,
            PixelFormat::P010 => {
                return Err(CaptureError::UnsupportedFormat {
                    format: self.settings.format,
                });
            }
        };
        let stride = match self.settings.format {
            PixelFormat::Rgba8 | PixelFormat::Bgra8 | PixelFormat::Bgrx8 | PixelFormat::Rgbx8 => {
                self.settings.width as usize * 4
            }
            PixelFormat::Nv12 => self.settings.width as usize,
            PixelFormat::Yuv420p => self.settings.width as usize,
            PixelFormat::P010 => {
                return Err(CaptureError::UnsupportedFormat {
                    format: self.settings.format,
                });
            }
        };
        let height = self.settings.height as usize;
        let len = if self.settings.format == PixelFormat::Nv12
            || self.settings.format == PixelFormat::Yuv420p
        {
            stride * height * bytes_per_pixel / 2
        } else {
            stride * height
        };
        let mut data = vec![0; len];
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = (index as u64).wrapping_add(self.frame_index.wrapping_mul(7)) as u8;
        }
        let pts = self.frame_index as i64;
        self.frame_index = self.frame_index.wrapping_add(1);
        Ok(RawVideoFrame {
            width: self.settings.width,
            height: self.settings.height,
            format: self.settings.format,
            stride,
            pts,
            dts: pts,
            timebase_num: 1,
            timebase_den: self.settings.fps,
            data,
        })
    }
}

struct SyntheticAudioSource {
    settings: AudioCaptureSettings,
    sample_index: u64,
    info: CaptureBackendInfo,
}

impl AudioCaptureSource for SyntheticAudioSource {
    fn info(&self) -> CaptureBackendInfo {
        self.info.clone()
    }

    fn next_buffer(&mut self) -> Result<RawAudioBuffer, CaptureError> {
        let samples = (self.settings.sample_rate / 50).max(1) as usize;
        let channels = self.settings.channels as usize;
        let mut data = Vec::with_capacity(samples * channels * 2);
        for sample in 0..samples {
            let phase = (self.sample_index as usize + sample) % 48;
            let value = if phase < 24 { 512_i16 } else { -512_i16 };
            for _ in 0..channels {
                data.extend_from_slice(&value.to_le_bytes());
            }
        }
        let pts = self.sample_index as i64;
        self.sample_index += samples as u64;
        Ok(RawAudioBuffer {
            sample_rate: self.settings.sample_rate,
            channels: self.settings.channels,
            format: AudioSampleFormat::PcmS16Le,
            pts,
            timebase_num: 1,
            timebase_den: self.settings.sample_rate,
            data,
        })
    }
}

#[cfg_attr(any(target_os = "linux", target_os = "windows"), allow(dead_code))]
pub(crate) struct NativeCaptureBackend {
    info: CaptureBackendInfo,
}

impl CaptureBackend for NativeCaptureBackend {
    fn info(&self) -> CaptureBackendInfo {
        self.info.clone()
    }

    fn open_video(
        &self,
        _settings: &VideoCaptureSettings,
    ) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
        Err(CaptureError::NotLive {
            backend: self.info.kind,
            reason: self.info.reason.clone(),
        })
    }

    fn open_audio(
        &self,
        _settings: &AudioCaptureSettings,
    ) -> Result<Box<dyn AudioCaptureSource>, CaptureError> {
        Err(CaptureError::NotLive {
            backend: self.info.kind,
            reason: self.info.reason.clone(),
        })
    }
}

pub struct CaptureRegistry {
    backends: Vec<Box<dyn CaptureBackend>>,
}

impl Default for CaptureRegistry {
    fn default() -> Self {
        Self::platform()
    }
}

impl CaptureRegistry {
    pub fn new(backends: Vec<Box<dyn CaptureBackend>>) -> Self {
        Self { backends }
    }

    pub fn platform() -> Self {
        let mut backends = native::backends();
        backends.push(Box::new(SyntheticCaptureBackend));
        Self { backends }
    }

    pub fn backends(&self) -> Vec<CaptureBackendInfo> {
        self.backends.iter().map(|backend| backend.info()).collect()
    }

    pub fn open_video(
        &self,
        kind: CaptureBackendKind,
        settings: &VideoCaptureSettings,
    ) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
        let backend = self
            .backends
            .iter()
            .find(|backend| backend.info().kind == kind)
            .ok_or(CaptureError::InvalidConfig(
                "capture backend is not registered".into(),
            ))?;
        let info = backend.info();
        if info.availability != CaptureAvailability::Live {
            return Err(CaptureError::NotLive {
                backend: info.kind,
                reason: info.reason,
            });
        }
        backend.open_video(settings)
    }

    pub fn open_audio(
        &self,
        kind: CaptureBackendKind,
        settings: &AudioCaptureSettings,
    ) -> Result<Box<dyn AudioCaptureSource>, CaptureError> {
        let backend = self
            .backends
            .iter()
            .find(|backend| backend.info().kind == kind)
            .ok_or(CaptureError::InvalidConfig(
                "capture backend is not registered".into(),
            ))?;
        let info = backend.info();
        if info.availability != CaptureAvailability::Live {
            return Err(CaptureError::NotLive {
                backend: info.kind,
                reason: info.reason,
            });
        }
        backend.open_audio(settings)
    }
}

struct MixerSource {
    volume: f32,
    muted: bool,
    queue: VecDeque<i16>,
}

pub struct AudioMixer {
    sample_rate: u32,
    channels: u16,
    sources: BTreeMap<u64, MixerSource>,
    pts: i64,
}

impl AudioMixer {
    pub fn new(sample_rate: u32, channels: u16) -> Result<Self, CaptureError> {
        if sample_rate == 0 || channels == 0 {
            return Err(CaptureError::InvalidConfig(
                "mixer sample rate and channels must be non-zero".into(),
            ));
        }
        Ok(Self {
            sample_rate,
            channels,
            sources: BTreeMap::new(),
            pts: 0,
        })
    }

    pub fn add_source(&mut self, id: u64, volume: f32, muted: bool) -> Result<(), CaptureError> {
        if self.sources.contains_key(&id) {
            return Err(CaptureError::InvalidConfig(
                "mixer source already exists".into(),
            ));
        }
        self.sources.insert(
            id,
            MixerSource {
                volume: volume.clamp(0.0, 4.0),
                muted,
                queue: VecDeque::new(),
            },
        );
        Ok(())
    }

    pub fn set_volume(&mut self, id: u64, volume: f32) -> Result<(), CaptureError> {
        let source = self
            .sources
            .get_mut(&id)
            .ok_or(CaptureError::InvalidConfig("unknown mixer source".into()))?;
        source.volume = volume.clamp(0.0, 4.0);
        Ok(())
    }

    pub fn set_muted(&mut self, id: u64, muted: bool) -> Result<(), CaptureError> {
        self.sources
            .get_mut(&id)
            .ok_or(CaptureError::InvalidConfig("unknown mixer source".into()))?
            .muted = muted;
        Ok(())
    }

    pub fn push_s16(&mut self, id: u64, samples: &[i16]) -> Result<(), CaptureError> {
        if !samples.len().is_multiple_of(self.channels as usize) {
            return Err(CaptureError::InvalidConfig(
                "interleaved sample count must be divisible by channel count".into(),
            ));
        }
        let source = self
            .sources
            .get_mut(&id)
            .ok_or(CaptureError::InvalidConfig("unknown mixer source".into()))?;
        source.queue.extend(samples.iter().copied());
        Ok(())
    }

    /// Pushes interleaved little-endian S16_LE PCM bytes directly from a
    /// capture buffer without building an intermediate `Vec<i16>`.
    pub fn push_s16le(&mut self, id: u64, bytes: &[u8]) -> Result<(), CaptureError> {
        if !bytes.len().is_multiple_of(2) {
            return Err(CaptureError::InvalidConfig(
                "S16_LE PCM byte count must be even".into(),
            ));
        }
        let sample_count = bytes.len() / 2;
        if !sample_count.is_multiple_of(self.channels as usize) {
            return Err(CaptureError::InvalidConfig(
                "interleaved sample count must be divisible by channel count".into(),
            ));
        }
        let source = self
            .sources
            .get_mut(&id)
            .ok_or(CaptureError::InvalidConfig("unknown mixer source".into()))?;
        source.queue.reserve(sample_count);
        for chunk in bytes.as_chunks::<2>().0 {
            source
                .queue
                .push_back(i16::from_le_bytes([chunk[0], chunk[1]]));
        }
        Ok(())
    }

    // TODO(opt-hw): sample mixing and VecDeque draining are scalar; evaluate
    // SIMD/NEON accumulation and lock-free ring buffers once real audio capture is live.
    pub fn mix(&mut self, frames: usize) -> Result<RawAudioBuffer, CaptureError> {
        let channels = self.channels as usize;
        let sample_count = frames
            .checked_mul(channels)
            .ok_or_else(|| CaptureError::InvalidConfig("mixer output size overflow".into()))?;
        let mut mixed = vec![0.0_f32; sample_count];
        for source in self.sources.values_mut() {
            if source.muted {
                for _ in 0..sample_count {
                    let _ = source.queue.pop_front();
                }
                continue;
            }
            for slot in &mut mixed {
                if let Some(sample) = source.queue.pop_front() {
                    *slot += f32::from(sample) * source.volume;
                }
            }
        }
        let mut data = Vec::with_capacity(sample_count * 2);
        for sample in mixed {
            let clamped = sample.clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            data.extend_from_slice(&clamped.to_le_bytes());
        }
        let buffer = RawAudioBuffer {
            sample_rate: self.sample_rate,
            channels: self.channels,
            format: AudioSampleFormat::PcmS16Le,
            pts: self.pts,
            timebase_num: 1,
            timebase_den: self.sample_rate,
            data,
        };
        self.pts += frames as i64;
        Ok(buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_sources_produce_video_and_audio() {
        let registry = CaptureRegistry::platform();
        let mut video = registry
            .open_video(
                CaptureBackendKind::Synthetic,
                &VideoCaptureSettings::new(8, 4, 30),
            )
            .unwrap();
        let frame = video.next_frame().unwrap();
        assert_eq!(frame.width, 8);
        assert_eq!(frame.stride, 32);
        assert_eq!(frame.data.len(), 128);
        let mut audio = registry
            .open_audio(
                CaptureBackendKind::Synthetic,
                &AudioCaptureSettings::new(48_000, 2),
            )
            .unwrap();
        let buffer = audio.next_buffer().unwrap();
        assert_eq!(buffer.data.len(), 48_000 / 50 * 2 * 2);
        assert!(registry
            .backends()
            .iter()
            .any(|info| info.availability == CaptureAvailability::Live
                && info.kind == CaptureBackendKind::Synthetic));
    }

    #[test]
    fn mixer_combines_sources_with_gain_mute_and_clipping() {
        let mut mixer = AudioMixer::new(48_000, 1).unwrap();
        mixer.add_source(1, 1.0, false).unwrap();
        mixer.add_source(2, 0.5, false).unwrap();
        mixer.push_s16(1, &[30_000, -30_000, 10_000]).unwrap();
        mixer.push_s16(2, &[30_000, -30_000, 10_000]).unwrap();
        let mixed = mixer.mix(3).unwrap();
        let samples: Vec<i16> = mixed
            .data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes| i16::from_le_bytes([bytes[0], bytes[1]]))
            .collect();
        assert_eq!(samples, [i16::MAX, i16::MIN, 15_000]);
        mixer.set_muted(1, true).unwrap();
        mixer.push_s16(1, &[1000]).unwrap();
        assert_eq!(mixer.mix(1).unwrap().data, [0, 0]);
    }

    #[test]
    fn native_backends_are_not_opened_when_runtime_is_pending() {
        let registry = CaptureRegistry::platform();
        for info in registry.backends() {
            if info.availability != CaptureAvailability::Live {
                let result = registry.open_video(info.kind, &VideoCaptureSettings::new(2, 2, 30));
                assert!(matches!(result, Err(CaptureError::NotLive { .. })));
                let audio = registry.open_audio(info.kind, &AudioCaptureSettings::new(48_000, 2));
                assert!(matches!(audio, Err(CaptureError::NotLive { .. })));
            }
        }
    }

    #[test]
    fn non_live_backend_is_rejected_without_invoking_it() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        struct PendingBackend {
            opens: Arc<AtomicUsize>,
        }

        impl CaptureBackend for PendingBackend {
            fn info(&self) -> CaptureBackendInfo {
                CaptureBackendInfo {
                    kind: CaptureBackendKind::PipeWire,
                    name: "pending test backend".into(),
                    video: true,
                    audio: true,
                    availability: CaptureAvailability::Contract,
                    reason: "runtime dependency missing".into(),
                }
            }

            fn open_video(
                &self,
                _settings: &VideoCaptureSettings,
            ) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
                self.opens.fetch_add(1, Ordering::SeqCst);
                Err(CaptureError::Backend("should not be called".into()))
            }

            fn open_audio(
                &self,
                _settings: &AudioCaptureSettings,
            ) -> Result<Box<dyn AudioCaptureSource>, CaptureError> {
                self.opens.fetch_add(1, Ordering::SeqCst);
                Err(CaptureError::Backend("should not be called".into()))
            }
        }

        let opens = Arc::new(AtomicUsize::new(0));
        let registry = CaptureRegistry::new(vec![Box::new(PendingBackend {
            opens: Arc::clone(&opens),
        })]);
        let video = registry.open_video(
            CaptureBackendKind::PipeWire,
            &VideoCaptureSettings::new(2, 2, 30),
        );
        assert!(matches!(video, Err(CaptureError::NotLive { .. })));
        let audio = registry.open_audio(
            CaptureBackendKind::PipeWire,
            &AudioCaptureSettings::new(48_000, 2),
        );
        assert!(matches!(audio, Err(CaptureError::NotLive { .. })));
        assert_eq!(opens.load(Ordering::SeqCst), 0);
    }
}
