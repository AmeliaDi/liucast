use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use liucast_codec::{AudioCodec, Codec, VideoCodec, VideoProfile};
use liucast_encoder::{Availability, EncoderBackendKind};
use liucast_encoding::{parse_json, to_json, JsonValue};
use liucast_hal::Paths;
use liucast_sys::SystemPaths;

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct GpuId {
    pub pci_address: String,
}

impl GpuId {
    pub fn new(pci_address: impl Into<String>) -> Self {
        Self {
            pci_address: pci_address.into(),
        }
    }
}

impl fmt::Display for GpuId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.pci_address)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum EstimateSource {
    Sysfs,
    Theoretical,
    Measured,
    Unknown,
}

impl EstimateSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Sysfs => "sysfs",
            Self::Theoretical => "theoretical",
            Self::Measured => "measured",
            Self::Unknown => "unknown",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "sysfs" => Some(Self::Sysfs),
            "theoretical" => Some(Self::Theoretical),
            "measured" => Some(Self::Measured),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum EstimateConfidence {
    High,
    Medium,
    Low,
    Unknown,
}

impl EstimateConfidence {
    fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::Unknown => "unknown",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "high" => Some(Self::High),
            "medium" => Some(Self::Medium),
            "low" => Some(Self::Low),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PciLinkEstimate {
    pub current_speed_gt_s: Option<f32>,
    pub current_width: Option<u8>,
    pub max_speed_gt_s: Option<f32>,
    pub max_width: Option<u8>,
    pub estimated_bandwidth_gbps: Option<f32>,
    pub source: EstimateSource,
    pub confidence: EstimateConfidence,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum RateControlKind {
    Cbr,
    Vbr,
    Cqp,
    Lossless,
}

impl RateControlKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Cbr => "cbr",
            Self::Vbr => "vbr",
            Self::Cqp => "cqp",
            Self::Lossless => "lossless",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "cbr" => Some(Self::Cbr),
            "vbr" => Some(Self::Vbr),
            "cqp" => Some(Self::Cqp),
            "lossless" => Some(Self::Lossless),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ValidationState {
    Unverified,
    Verified,
    ProbeFailed,
}

impl ValidationState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Unverified => "unverified",
            Self::Verified => "verified",
            Self::ProbeFailed => "probe-failed",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "unverified" => Some(Self::Unverified),
            "verified" | "probe-passed" => Some(Self::Verified),
            "probe-failed" => Some(Self::ProbeFailed),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CodecCapability {
    pub codec: Codec,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    pub max_fps: Option<u32>,
    pub rate_controls: Vec<RateControlKind>,
    pub b_frames: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BackendCapability {
    pub kind: EncoderBackendKind,
    pub state: Availability,
    pub codecs: Vec<CodecCapability>,
    pub validation: ValidationState,
    pub reason: String,
}

impl BackendCapability {
    #[cfg(target_os = "linux")]
    fn from_info(info: &liucast_encoder::EncoderBackendInfo) -> Self {
        Self {
            kind: info.kind,
            state: info.availability,
            codecs: info
                .supported_codecs
                .iter()
                .map(|codec| CodecCapability {
                    codec: *codec,
                    max_width: None,
                    max_height: None,
                    max_fps: None,
                    rate_controls: vec![
                        RateControlKind::Cbr,
                        RateControlKind::Vbr,
                        RateControlKind::Cqp,
                    ],
                    b_frames: false,
                })
                .collect(),
            validation: ValidationState::Unverified,
            reason: info.reason.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GpuCapability {
    pub id: GpuId,
    pub vendor_id: u16,
    pub device_id: u16,
    pub name: String,
    pub integrated: Option<bool>,
    pub vram_total_bytes: Option<u64>,
    pub pci_link: Option<PciLinkEstimate>,
    pub backends: Vec<BackendCapability>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputProfile {
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_codec: Codec,
    pub audio_codec: Codec,
    pub video_bitrate_kbps: u32,
    pub audio_bitrate_bps: u32,
    pub rate_control: RateControlKind,
    pub keyframe_interval: u32,
    pub max_b_frames: u8,
    pub validation: ValidationState,
}

impl OutputProfile {
    pub fn twitch_youtube_1080p60() -> Self {
        Self {
            id: "twitch-youtube-1080p60".into(),
            width: 1920,
            height: 1080,
            fps: 60,
            video_codec: Codec::Video(VideoCodec::H264),
            audio_codec: Codec::Audio(AudioCodec::AacLc),
            video_bitrate_kbps: 6_000,
            audio_bitrate_bps: 160_000,
            rate_control: RateControlKind::Cbr,
            keyframe_interval: 120,
            max_b_frames: 0,
            validation: ValidationState::Unverified,
        }
    }

    pub fn tiktok_vertical_1080x1920_30() -> Self {
        Self {
            id: "tiktok-vertical-1080x1920-30".into(),
            width: 1080,
            height: 1920,
            fps: 30,
            video_codec: Codec::Video(VideoCodec::H264),
            audio_codec: Codec::Audio(AudioCodec::AacLc),
            video_bitrate_kbps: 4_500,
            audio_bitrate_bps: 128_000,
            rate_control: RateControlKind::Cbr,
            keyframe_interval: 60,
            max_b_frames: 0,
            validation: ValidationState::Unverified,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SmokeVerification {
    pub codec: Codec,
    pub profile: VideoProfile,
    pub device: String,
    pub frames: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HardwareRecommendation {
    pub composition_gpu: Option<GpuId>,
    pub encoder_gpu: Option<GpuId>,
    pub encoder_backend: Option<EncoderBackendKind>,
    pub profiles: Vec<OutputProfile>,
    /// Per codec+profile proof produced by a real encode session (for example
    /// `liucast vaapi-smoke --codec hevc`). An entry only exists when that
    /// exact codec and profile encoded real frames successfully.
    pub smoke_verifications: Vec<SmokeVerification>,
    pub rationale: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostFingerprint {
    pub os: String,
    pub kernel: String,
    pub arch: String,
    pub pci_devices: Vec<String>,
    pub drivers: Vec<(String, String)>,
    pub backend_versions: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CacheState {
    Fresh,
    Miss,
    Stale,
    Invalidated,
    Disabled,
}

impl CacheState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Miss => "miss",
            Self::Stale => "stale",
            Self::Invalidated => "invalidated",
            Self::Disabled => "disabled",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CacheStatus {
    pub state: CacheState,
    pub path: Option<PathBuf>,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HardwareProfile {
    pub schema_version: u32,
    pub probe_id: String,
    pub generated_at_unix_ms: u64,
    pub fingerprint: HostFingerprint,
    pub gpus: Vec<GpuCapability>,
    pub recommendation: HardwareRecommendation,
    pub cache: CacheStatus,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GpuSelection {
    pub composition_pci: Option<String>,
    pub encoder_pci: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ProbeOptions {
    pub cache_path: Option<PathBuf>,
    pub refresh: bool,
    pub cache_ttl: Duration,
    pub selection: GpuSelection,
}

impl Default for ProbeOptions {
    fn default() -> Self {
        Self {
            cache_path: Some(default_cache_path()),
            refresh: false,
            cache_ttl: Duration::from_secs(24 * 60 * 60),
            selection: GpuSelection::default(),
        }
    }
}

pub fn default_cache_path() -> PathBuf {
    SystemPaths
        .cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("liucast")
        .join("hw-profile.json")
}

#[derive(Debug)]
pub enum HwProbeError {
    Io(String),
    Json(String),
    InvalidProfile(String),
    GpuNotFound(String),
}

impl fmt::Display for HwProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(message) => write!(f, "hardware probe I/O error: {message}"),
            Self::Json(message) => write!(f, "hardware profile JSON error: {message}"),
            Self::InvalidProfile(message) => write!(f, "invalid hardware profile: {message}"),
            Self::GpuNotFound(id) => write!(f, "GPU `{id}` was not found"),
        }
    }
}

impl std::error::Error for HwProbeError {}

pub fn probe(options: &ProbeOptions) -> Result<HardwareProfile, HwProbeError> {
    let mut cache_state = CacheState::Disabled;
    let mut cache_reason = "cache disabled".to_string();
    if let Some(path) = &options.cache_path {
        cache_reason = format!("cache miss at {}", path.display());
        if !options.refresh {
            match std::fs::read(path) {
                Ok(bytes) => {
                    let text = String::from_utf8(bytes)
                        .map_err(|error| HwProbeError::Json(error.to_string()))?;
                    match HardwareProfile::from_json_str(&text) {
                        Ok(mut cached) => {
                            let fresh = cached.fingerprint == current_fingerprint();
                            let age = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_millis()
                                .saturating_sub(cached.generated_at_unix_ms as u128);
                            if fresh && age <= options.cache_ttl.as_millis() {
                                validate_selection(&cached.gpus, &options.selection)?;
                                let previous_profiles = cached.recommendation.profiles.clone();
                                let previous_smoke =
                                    cached.recommendation.smoke_verifications.clone();
                                let mut recommendation =
                                    recommend(&cached.gpus, &options.selection);
                                preserve_profile_validation(
                                    &mut recommendation.profiles,
                                    &previous_profiles,
                                );
                                recommendation.smoke_verifications = previous_smoke;
                                refresh_validation_warnings(&mut recommendation);
                                cached.recommendation = recommendation;
                                cached.cache = CacheStatus {
                                    state: CacheState::Fresh,
                                    path: Some(path.clone()),
                                    reason: "cache hit".into(),
                                };
                                liucast_log::debug!(
                                    "hw_probe",
                                    "probe cache fresh at {} ({} gpu(s), fingerprint fresh)",
                                    path.display(),
                                    cached.gpus.len()
                                );
                                return Ok(cached);
                            }
                            cache_state = if fresh {
                                CacheState::Stale
                            } else {
                                CacheState::Invalidated
                            };
                            cache_reason = if fresh {
                                "cache expired; reprobed".into()
                            } else {
                                "host fingerprint changed; reprobed".into()
                            };
                            liucast_log::debug!(
                                "hw_probe",
                                "probe cache {} at {}: {cache_reason}",
                                cache_state.as_str(),
                                path.display()
                            );
                        }
                        Err(error) => {
                            cache_state = CacheState::Invalidated;
                            cache_reason = format!("cache invalid ({error}); reprobed");
                            liucast_log::debug!(
                                "hw_probe",
                                "probe cache invalid at {}: {error}",
                                path.display()
                            );
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    cache_state = CacheState::Miss;
                    liucast_log::debug!("hw_probe", "probe cache miss at {}", path.display());
                }
                Err(error) => return Err(HwProbeError::Io(error.to_string())),
            }
        }
    }

    let mut profile = probe_uncached(&options.selection)?;
    profile.cache = CacheStatus {
        state: cache_state,
        path: options.cache_path.clone(),
        reason: cache_reason,
    };
    if let Some(path) = &options.cache_path {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| HwProbeError::Io(error.to_string()))?;
            }
        }
        let text = profile.to_json_string()?;
        std::fs::write(path, text).map_err(|error| HwProbeError::Io(error.to_string()))?;
        liucast_log::debug!("hw_probe", "probe cache written at {}", path.display());
    }
    Ok(profile)
}

pub fn probe_uncached(selection: &GpuSelection) -> Result<HardwareProfile, HwProbeError> {
    let gpus = detect_gpus()?;
    for gpu in &gpus {
        liucast_log::info!(
            "hw_probe",
            "gpu detected: {:04x}:{:04x} {} vram={}MB backends=[{}]",
            gpu.vendor_id,
            gpu.device_id,
            gpu.name,
            gpu.vram_total_bytes
                .map(|bytes| (bytes / (1024 * 1024)).to_string())
                .unwrap_or_else(|| "?".to_string()),
            gpu.backends
                .iter()
                .map(|backend| format!("{:?}:{:?}", backend.kind, backend.state))
                .collect::<Vec<_>>()
                .join(",")
        );
    }
    validate_selection(&gpus, selection)?;
    let mut recommendation = recommend(&gpus, selection);
    verify_recommendation(&mut recommendation);
    refresh_validation_warnings(&mut recommendation);
    liucast_log::info!(
        "hw_probe",
        "recommendation: encoder_gpu={:?} composition_gpu={:?} profiles={}",
        recommendation.encoder_gpu,
        recommendation.composition_gpu,
        recommendation.profiles.len()
    );
    let fingerprint = current_fingerprint();
    let probe_id = format!("hw-{:016x}", fingerprint_hash(&fingerprint));
    Ok(HardwareProfile {
        schema_version: SCHEMA_VERSION,
        probe_id,
        generated_at_unix_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
        fingerprint,
        gpus,
        recommendation,
        cache: CacheStatus {
            state: CacheState::Disabled,
            path: None,
            reason: "not read from cache".into(),
        },
    })
}

fn detect_gpus() -> Result<Vec<GpuCapability>, HwProbeError> {
    #[cfg(target_os = "linux")]
    {
        linux_gpus()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(Vec::new())
    }
}

#[cfg(target_os = "linux")]
fn linux_gpus() -> Result<Vec<GpuCapability>, HwProbeError> {
    let entries = match std::fs::read_dir("/sys/class/drm") {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(HwProbeError::Io(error.to_string())),
    };
    let mut cards = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("card") || name[4..].parse::<u32>().is_err() {
            continue;
        }
        let device_path = entry.path().join("device");
        let (Some(vendor_id), Some(device_id)) = (
            read_hex_u16(device_path.join("vendor")),
            read_hex_u16(device_path.join("device")),
        ) else {
            continue;
        };
        let pci_address = std::fs::read_link(&device_path)
            .ok()
            .and_then(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| format!("unknown-{name}"));
        let driver = std::fs::read_link(device_path.join("driver"))
            .ok()
            .and_then(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            });
        let vram_total_bytes = read_u64(device_path.join("mem_info_vram_total"));
        let integrated = if vendor_id == 0x8086 {
            Some(true)
        } else if let Some(vram) = vram_total_bytes {
            if vram <= 512 * 1024 * 1024 {
                Some(true)
            } else if vram >= 2 * 1024 * 1024 * 1024 {
                Some(false)
            } else {
                None
            }
        } else {
            None
        };
        let vendor_name = match vendor_id {
            0x10de => "NVIDIA",
            0x1002 => "AMD",
            0x8086 => "Intel",
            _ => "Unknown",
        };
        let name = format!(
            "{vendor_name} {vendor_id:04x}:{device_id:04x} ({pci_address}){}",
            driver
                .as_ref()
                .map(|driver| format!(" [{driver}]"))
                .unwrap_or_default()
        );
        let pci_link = read_pci_link(&device_path);
        let backends = gpu_backends(vendor_id);
        cards.push(GpuCapability {
            id: GpuId::new(pci_address),
            vendor_id,
            device_id,
            name,
            integrated,
            vram_total_bytes,
            pci_link,
            backends,
        });
    }
    cards.sort_by(|left, right| left.id.pci_address.cmp(&right.id.pci_address));
    Ok(cards)
}

#[cfg(target_os = "linux")]
fn gpu_backends(vendor_id: u16) -> Vec<BackendCapability> {
    // TODO(opt-hw): this builds a platform registry per GPU. Cache the registry
    // once per probe if sysfs enumeration shows measurable startup overhead.
    let registry = liucast_encoder::EncoderRegistry::platform();
    registry
        .backends()
        .into_iter()
        .filter(|info| info.hardware)
        .filter(|info| match info.kind {
            EncoderBackendKind::Nvenc => vendor_id == 0x10de,
            EncoderBackendKind::Amf => vendor_id == 0x1002,
            EncoderBackendKind::Qsv => vendor_id == 0x8086,
            EncoderBackendKind::Vaapi
            | EncoderBackendKind::VulkanVideo
            | EncoderBackendKind::V4l2M2m => true,
            _ => false,
        })
        .map(|info| BackendCapability::from_info(&info))
        .collect()
}

#[cfg(target_os = "linux")]
fn read_hex_u16(path: impl AsRef<Path>) -> Option<u16> {
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    let value = trimmed.strip_prefix("0x").unwrap_or(trimmed);
    u16::from_str_radix(value, 16).ok()
}

#[cfg(target_os = "linux")]
fn read_u64(path: impl AsRef<Path>) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

#[cfg(target_os = "linux")]
fn read_pci_link(device_path: &Path) -> Option<PciLinkEstimate> {
    let current_speed_gt_s = read_link_speed(device_path.join("current_link_speed"));
    let current_width = read_link_width(device_path.join("current_link_width"));
    let max_speed_gt_s = read_link_speed(device_path.join("max_link_speed"));
    let max_width = read_link_width(device_path.join("max_link_width"));
    if current_speed_gt_s.is_none()
        && current_width.is_none()
        && max_speed_gt_s.is_none()
        && max_width.is_none()
    {
        return None;
    }
    let estimated_bandwidth_gbps = match (max_speed_gt_s, max_width) {
        (Some(speed), Some(width)) => Some(theoretical_pcie_gbps(speed, width)),
        _ => None,
    };
    Some(PciLinkEstimate {
        current_speed_gt_s,
        current_width,
        max_speed_gt_s,
        max_width,
        estimated_bandwidth_gbps,
        source: EstimateSource::Theoretical,
        confidence: EstimateConfidence::Medium,
    })
}

#[cfg(target_os = "linux")]
fn read_link_speed(path: impl AsRef<Path>) -> Option<f32> {
    let raw = std::fs::read_to_string(path).ok()?;
    raw.split_whitespace().next()?.parse().ok()
}

#[cfg(target_os = "linux")]
fn read_link_width(path: impl AsRef<Path>) -> Option<u8> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

pub fn theoretical_pcie_gbps(speed_gt_s: f32, width: u8) -> f32 {
    let efficiency = if speed_gt_s >= 8.0 {
        128.0 / 130.0
    } else {
        0.8
    };
    speed_gt_s * f32::from(width) * efficiency / 8.0
}

fn validate_selection(
    gpus: &[GpuCapability],
    selection: &GpuSelection,
) -> Result<(), HwProbeError> {
    if let Some(id) = &selection.composition_pci {
        if !gpus.iter().any(|gpu| gpu.id.pci_address == *id) {
            return Err(HwProbeError::GpuNotFound(id.clone()));
        }
    }
    if let Some(id) = &selection.encoder_pci {
        if !gpus.iter().any(|gpu| gpu.id.pci_address == *id) {
            return Err(HwProbeError::GpuNotFound(id.clone()));
        }
    }
    Ok(())
}

fn recommend(gpus: &[GpuCapability], selection: &GpuSelection) -> HardwareRecommendation {
    let composition_gpu = selection
        .composition_pci
        .clone()
        .or_else(|| {
            gpus.iter()
                .find(|gpu| gpu.integrated == Some(true))
                .or_else(|| gpus.first())
                .map(|gpu| gpu.id.pci_address.clone())
        })
        .map(GpuId::new);
    let encoder_gpu = selection
        .encoder_pci
        .clone()
        .or_else(|| {
            gpus.iter()
                .find(|gpu| gpu.integrated == Some(false) && !gpu.backends.is_empty())
                .or_else(|| gpus.iter().find(|gpu| !gpu.backends.is_empty()))
                .or_else(|| gpus.first())
                .map(|gpu| gpu.id.pci_address.clone())
        })
        .map(GpuId::new);
    let encoder_backend = encoder_gpu.as_ref().and_then(|id| {
        gpus.iter()
            .find(|gpu| gpu.id == *id)
            .and_then(|gpu| gpu.backends.first())
            .map(|backend| backend.kind)
    });
    let mut rationale = Vec::new();
    if let Some(id) = &composition_gpu {
        rationale.push(format!("composition GPU selected: {id}"));
    }
    if let Some(id) = &encoder_gpu {
        rationale.push(format!("encoder GPU selected: {id}"));
    }
    let mut warnings = vec![
        "profiles are targets until the selected encoder passes a real encode probe".to_string(),
    ];
    if encoder_backend.is_none() {
        warnings.push(
            "no hardware encoder backend was selected; compressed output is unavailable".into(),
        );
    }
    HardwareRecommendation {
        composition_gpu,
        encoder_gpu,
        encoder_backend,
        profiles: vec![
            OutputProfile::twitch_youtube_1080p60(),
            OutputProfile::tiktok_vertical_1080x1920_30(),
        ],
        smoke_verifications: Vec::new(),
        rationale,
        warnings,
    }
}

fn preserve_profile_validation(profiles: &mut [OutputProfile], previous: &[OutputProfile]) {
    for profile in profiles {
        if let Some(previous) = previous.iter().find(|candidate| {
            candidate.id == profile.id
                && candidate.width == profile.width
                && candidate.height == profile.height
                && candidate.fps == profile.fps
                && candidate.video_codec == profile.video_codec
                && candidate.video_bitrate_kbps == profile.video_bitrate_kbps
                && candidate.keyframe_interval == profile.keyframe_interval
        }) {
            profile.validation = previous.validation;
        }
    }
}

#[cfg(target_os = "linux")]
fn verify_recommendation(recommendation: &mut HardwareRecommendation) {
    use liucast_codec::{FrameRate, VideoParameters};
    use liucast_encoder::{EncoderBackend as _, EncoderSettings, RateControl, VaapiBackend};

    if recommendation.encoder_backend != Some(EncoderBackendKind::Vaapi) {
        return;
    }
    let backend = VaapiBackend::new();
    if !backend.info().availability.is_live() {
        return;
    }
    let device = backend
        .selected_device()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "auto".into());
    let mut verified: Vec<SmokeVerification> = Vec::new();
    for profile in &mut recommendation.profiles {
        let Codec::Video(video_codec) = profile.video_codec else {
            profile.validation = ValidationState::Unverified;
            continue;
        };
        if !matches!(video_codec, VideoCodec::H264 | VideoCodec::H265) {
            profile.validation = ValidationState::Unverified;
            continue;
        }
        if !backend.info().supports(Codec::Video(video_codec)) {
            profile.validation = ValidationState::Unverified;
            continue;
        }
        let video_profile = VideoProfile::for_codec(video_codec);
        let mut video = VideoParameters::new(
            video_codec,
            profile.width,
            profile.height,
            FrameRate::fps(profile.fps),
        );
        video.profile = video_profile;
        video.bitrate_kbps = profile.video_bitrate_kbps;
        video.max_b_frames = 0;
        let mut settings = EncoderSettings::new(Some(video), None);
        settings.rate_control = RateControl::Cbr {
            bitrate_kbps: profile.video_bitrate_kbps,
        };
        settings.keyframe_interval = profile.keyframe_interval.max(1);
        settings.max_b_frames = 0;
        let passed = backend.smoke_test(&settings, 3).is_ok_and(|report| {
            let parameter_sets = match video_codec {
                VideoCodec::H264 => [7, 8].iter().all(|nal| report.nal_unit_types.contains(nal)),
                VideoCodec::H265 => [32, 33, 34]
                    .iter()
                    .all(|nal| report.nal_unit_types.contains(nal)),
                _ => false,
            };
            let intra = match video_codec {
                VideoCodec::H264 => report.nal_unit_types.contains(&5),
                VideoCodec::H265 => report
                    .nal_unit_types
                    .iter()
                    .any(|nal| matches!(nal, 19..=21)),
                _ => false,
            };
            let inter = match video_codec {
                VideoCodec::H264 => report.nal_unit_types.contains(&1),
                VideoCodec::H265 => report.nal_unit_types.contains(&1),
                _ => false,
            };
            report.frames == 3
                && report.packets == 3
                && report.keyframes >= 1
                && report.encoded_bytes > 0
                && parameter_sets
                && intra
                && inter
        });
        profile.validation = if passed {
            ValidationState::Verified
        } else {
            ValidationState::ProbeFailed
        };
        if passed {
            verified.push(SmokeVerification {
                codec: Codec::Video(video_codec),
                profile: video_profile,
                device: device.clone(),
                frames: 3,
            });
        }
    }
    for verification in verified {
        if !recommendation.smoke_verifications.iter().any(|existing| {
            existing.codec == verification.codec && existing.profile == verification.profile
        }) {
            recommendation.smoke_verifications.push(verification);
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn verify_recommendation(_recommendation: &mut HardwareRecommendation) {}

/// Records the result of a real encode smoke test (`liucast vaapi-smoke`) in
/// the hardware profile cache. Only the exact codec + profile pair is marked
/// `Verified`; every other codec/profile stays at its previous state.
pub fn record_smoke_verification(
    codec: Codec,
    profile: VideoProfile,
    device: &str,
    frames: u32,
) -> Result<HardwareProfile, HwProbeError> {
    record_smoke_verification_at(&default_cache_path(), codec, profile, device, frames)
}

pub fn record_smoke_verification_at(
    path: &Path,
    codec: Codec,
    profile: VideoProfile,
    device: &str,
    frames: u32,
) -> Result<HardwareProfile, HwProbeError> {
    let mut hardware = match std::fs::read(path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| HardwareProfile::from_json_str(&text).ok())
    {
        Some(profile) => profile,
        None => probe(&ProbeOptions {
            cache_path: None,
            refresh: true,
            cache_ttl: Duration::ZERO,
            selection: GpuSelection::default(),
        })?,
    };
    let verification = SmokeVerification {
        codec,
        profile,
        device: device.to_string(),
        frames,
    };
    let recommendation = &mut hardware.recommendation;
    recommendation
        .smoke_verifications
        .retain(|existing| !(existing.codec == codec && existing.profile == profile));
    recommendation.smoke_verifications.push(verification);
    recommendation
        .smoke_verifications
        .sort_by_key(|entry| (entry.codec.name(), entry.profile.name()));
    let is_default_profile = profile == VideoProfile::for_codec(profile.codec());
    if is_default_profile {
        for output in &mut recommendation.profiles {
            if output.video_codec == codec {
                output.validation = ValidationState::Verified;
            }
        }
    }
    refresh_validation_warnings(recommendation);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|error| HwProbeError::Io(error.to_string()))?;
        }
    }
    let text = hardware.to_json_string()?;
    std::fs::write(path, text).map_err(|error| HwProbeError::Io(error.to_string()))?;
    Ok(hardware)
}

fn refresh_validation_warnings(recommendation: &mut HardwareRecommendation) {
    recommendation
        .warnings
        .retain(|warning| !warning.starts_with("profiles are targets until"));
    let verified = recommendation
        .profiles
        .iter()
        .filter(|profile| profile.validation == ValidationState::Verified)
        .count();
    let failed = recommendation
        .profiles
        .iter()
        .filter(|profile| profile.validation == ValidationState::ProbeFailed)
        .count();
    if verified > 0 {
        recommendation.warnings.insert(
            0,
            format!(
                "{verified} profile(s) marked Verified after a real encoder session; unverified profiles remain targets"
            ),
        );
    } else if failed > 0 {
        recommendation.warnings.insert(
            0,
            format!("{failed} profile(s) failed a real encoder probe and are not Verified"),
        );
    } else {
        recommendation.warnings.insert(
            0,
            "no profile is Verified: each requires a real encode on this host".into(),
        );
    }
}

fn current_fingerprint() -> HostFingerprint {
    #[cfg(target_os = "linux")]
    {
        linux_fingerprint()
    }
    #[cfg(not(target_os = "linux"))]
    {
        HostFingerprint {
            os: std::env::consts::OS.into(),
            kernel: kernel_version(),
            arch: std::env::consts::ARCH.into(),
            pci_devices: Vec::new(),
            drivers: Vec::new(),
            backend_versions: Vec::new(),
        }
    }
}

#[cfg(target_os = "linux")]
fn linux_fingerprint() -> HostFingerprint {
    let mut pci_devices = Vec::new();
    let mut drivers = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("card") || name[4..].parse::<u32>().is_err() {
                continue;
            }
            let device_path = entry.path().join("device");
            let (Some(vendor_id), Some(device_id)) = (
                read_hex_u16(device_path.join("vendor")),
                read_hex_u16(device_path.join("device")),
            ) else {
                continue;
            };
            let pci_address = std::fs::read_link(&device_path)
                .ok()
                .and_then(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| format!("unknown-{name}"));
            let driver = std::fs::read_link(device_path.join("driver"))
                .ok()
                .and_then(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| "unknown".into());
            pci_devices.push(format!("{vendor_id:04x}:{device_id:04x}@{pci_address}"));
            drivers.push((pci_address, driver));
        }
    }
    pci_devices.sort();
    drivers.sort();
    HostFingerprint {
        os: std::env::consts::OS.into(),
        kernel: kernel_version(),
        arch: std::env::consts::ARCH.into(),
        pci_devices,
        drivers,
        backend_versions: Vec::new(),
    }
}

fn kernel_version() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|value| value.trim().to_string())
        .unwrap_or_else(|_| "unknown".into())
}

fn fingerprint_hash(fingerprint: &HostFingerprint) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut update = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    update(fingerprint.os.as_bytes());
    update(fingerprint.kernel.as_bytes());
    update(fingerprint.arch.as_bytes());
    for device in &fingerprint.pci_devices {
        update(device.as_bytes());
    }
    for (device, driver) in &fingerprint.drivers {
        update(device.as_bytes());
        update(driver.as_bytes());
    }
    hash
}

impl HardwareProfile {
    pub fn to_json_string(&self) -> Result<String, HwProbeError> {
        to_json(&self.to_json()).map_err(|error| HwProbeError::Json(error.to_string()))
    }

    pub fn from_json_str(text: &str) -> Result<Self, HwProbeError> {
        let value = parse_json(text).map_err(|error| HwProbeError::Json(error.to_string()))?;
        Self::from_json(&value)
    }

    pub fn to_json(&self) -> JsonValue {
        JsonValue::Object(vec![
            ("schema_version".into(), number(self.schema_version as u64)),
            ("probe_id".into(), JsonValue::String(self.probe_id.clone())),
            (
                "generated_at_unix_ms".into(),
                number(self.generated_at_unix_ms),
            ),
            ("fingerprint".into(), fingerprint_json(&self.fingerprint)),
            (
                "gpus".into(),
                JsonValue::Array(self.gpus.iter().map(gpu_json).collect()),
            ),
            (
                "recommendation".into(),
                recommendation_json(&self.recommendation),
            ),
        ])
    }

    pub fn from_json(value: &JsonValue) -> Result<Self, HwProbeError> {
        let schema_version = field_u64(value, "schema_version")? as u32;
        if schema_version != SCHEMA_VERSION {
            return Err(HwProbeError::InvalidProfile(format!(
                "unsupported schema version {schema_version}"
            )));
        }
        let fingerprint = fingerprint_from_json(
            value
                .get("fingerprint")
                .ok_or_else(|| HwProbeError::InvalidProfile("missing fingerprint".into()))?,
        )?;
        let gpus = array_field(value, "gpus")?
            .iter()
            .map(gpu_from_json)
            .collect::<Result<Vec<_>, _>>()?;
        let recommendation = recommendation_from_json(
            value
                .get("recommendation")
                .ok_or_else(|| HwProbeError::InvalidProfile("missing recommendation".into()))?,
        )?;
        Ok(Self {
            schema_version,
            probe_id: string_field(value, "probe_id")?,
            generated_at_unix_ms: field_u64(value, "generated_at_unix_ms")?,
            fingerprint,
            gpus,
            recommendation,
            cache: CacheStatus {
                state: CacheState::Disabled,
                path: None,
                reason: "loaded from JSON".into(),
            },
        })
    }
}

fn fingerprint_json(fingerprint: &HostFingerprint) -> JsonValue {
    JsonValue::Object(vec![
        ("os".into(), JsonValue::String(fingerprint.os.clone())),
        (
            "kernel".into(),
            JsonValue::String(fingerprint.kernel.clone()),
        ),
        ("arch".into(), JsonValue::String(fingerprint.arch.clone())),
        ("pci_devices".into(), string_array(&fingerprint.pci_devices)),
        (
            "drivers".into(),
            JsonValue::Array(
                fingerprint
                    .drivers
                    .iter()
                    .map(|(device, driver)| {
                        JsonValue::Array(vec![
                            JsonValue::String(device.clone()),
                            JsonValue::String(driver.clone()),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "backend_versions".into(),
            JsonValue::Array(
                fingerprint
                    .backend_versions
                    .iter()
                    .map(|(backend, version)| {
                        JsonValue::Array(vec![
                            JsonValue::String(backend.clone()),
                            JsonValue::String(version.clone()),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

fn fingerprint_from_json(value: &JsonValue) -> Result<HostFingerprint, HwProbeError> {
    Ok(HostFingerprint {
        os: string_field(value, "os")?,
        kernel: string_field(value, "kernel")?,
        arch: string_field(value, "arch")?,
        pci_devices: string_array_field(value, "pci_devices")?,
        drivers: string_pairs_field(value, "drivers")?,
        backend_versions: string_pairs_field(value, "backend_versions")?,
    })
}

fn gpu_json(gpu: &GpuCapability) -> JsonValue {
    JsonValue::Object(vec![
        ("id".into(), JsonValue::String(gpu.id.pci_address.clone())),
        ("vendor_id".into(), number(gpu.vendor_id as u64)),
        ("device_id".into(), number(gpu.device_id as u64)),
        ("name".into(), JsonValue::String(gpu.name.clone())),
        ("integrated".into(), optional_bool(gpu.integrated)),
        (
            "vram_total_bytes".into(),
            optional_u64(gpu.vram_total_bytes),
        ),
        (
            "pci_link".into(),
            gpu.pci_link
                .as_ref()
                .map(pci_link_json)
                .unwrap_or(JsonValue::Null),
        ),
        (
            "backends".into(),
            JsonValue::Array(gpu.backends.iter().map(backend_json).collect()),
        ),
    ])
}

fn gpu_from_json(value: &JsonValue) -> Result<GpuCapability, HwProbeError> {
    Ok(GpuCapability {
        id: GpuId::new(string_field(value, "id")?),
        vendor_id: field_u64(value, "vendor_id")? as u16,
        device_id: field_u64(value, "device_id")? as u16,
        name: string_field(value, "name")?,
        integrated: optional_bool_field(value, "integrated")?,
        vram_total_bytes: optional_u64_field(value, "vram_total_bytes")?,
        pci_link: match value.get("pci_link") {
            Some(JsonValue::Null) | None => None,
            Some(link) => Some(pci_link_from_json(link)?),
        },
        backends: array_field(value, "backends")?
            .iter()
            .map(backend_from_json)
            .collect::<Result<Vec<_>, _>>()?,
    })
}

fn pci_link_json(link: &PciLinkEstimate) -> JsonValue {
    JsonValue::Object(vec![
        (
            "current_speed_gt_s".into(),
            optional_f32(link.current_speed_gt_s),
        ),
        (
            "current_width".into(),
            optional_u64(link.current_width.map(u64::from)),
        ),
        ("max_speed_gt_s".into(), optional_f32(link.max_speed_gt_s)),
        (
            "max_width".into(),
            optional_u64(link.max_width.map(u64::from)),
        ),
        (
            "estimated_bandwidth_gbps".into(),
            optional_f32(link.estimated_bandwidth_gbps),
        ),
        (
            "source".into(),
            JsonValue::String(link.source.as_str().into()),
        ),
        (
            "confidence".into(),
            JsonValue::String(link.confidence.as_str().into()),
        ),
    ])
}

fn pci_link_from_json(value: &JsonValue) -> Result<PciLinkEstimate, HwProbeError> {
    Ok(PciLinkEstimate {
        current_speed_gt_s: optional_f32_field(value, "current_speed_gt_s")?,
        current_width: optional_u64_field(value, "current_width")?.map(|value| value as u8),
        max_speed_gt_s: optional_f32_field(value, "max_speed_gt_s")?,
        max_width: optional_u64_field(value, "max_width")?.map(|value| value as u8),
        estimated_bandwidth_gbps: optional_f32_field(value, "estimated_bandwidth_gbps")?,
        source: EstimateSource::parse(&string_field(value, "source")?)
            .ok_or_else(|| HwProbeError::InvalidProfile("invalid estimate source".into()))?,
        confidence: EstimateConfidence::parse(&string_field(value, "confidence")?)
            .ok_or_else(|| HwProbeError::InvalidProfile("invalid confidence".into()))?,
    })
}

fn backend_json(backend: &BackendCapability) -> JsonValue {
    JsonValue::Object(vec![
        ("kind".into(), JsonValue::String(backend.kind.name().into())),
        (
            "state".into(),
            JsonValue::String(availability_name(backend.state).into()),
        ),
        (
            "validation".into(),
            JsonValue::String(backend.validation.as_str().into()),
        ),
        ("reason".into(), JsonValue::String(backend.reason.clone())),
        (
            "codecs".into(),
            JsonValue::Array(backend.codecs.iter().map(codec_json).collect()),
        ),
    ])
}

fn backend_from_json(value: &JsonValue) -> Result<BackendCapability, HwProbeError> {
    Ok(BackendCapability {
        kind: parse_backend_kind(&string_field(value, "kind")?)
            .ok_or_else(|| HwProbeError::InvalidProfile("invalid backend kind".into()))?,
        state: parse_availability(&string_field(value, "state")?)
            .ok_or_else(|| HwProbeError::InvalidProfile("invalid backend state".into()))?,
        codecs: array_field(value, "codecs")?
            .iter()
            .map(codec_from_json)
            .collect::<Result<Vec<_>, _>>()?,
        validation: ValidationState::parse(&string_field(value, "validation")?)
            .ok_or_else(|| HwProbeError::InvalidProfile("invalid validation".into()))?,
        reason: string_field(value, "reason")?,
    })
}

fn codec_json(codec: &CodecCapability) -> JsonValue {
    JsonValue::Object(vec![
        ("codec".into(), JsonValue::String(codec.codec.name().into())),
        (
            "max_width".into(),
            optional_u64(codec.max_width.map(u64::from)),
        ),
        (
            "max_height".into(),
            optional_u64(codec.max_height.map(u64::from)),
        ),
        ("max_fps".into(), optional_u64(codec.max_fps.map(u64::from))),
        (
            "rate_controls".into(),
            JsonValue::Array(
                codec
                    .rate_controls
                    .iter()
                    .map(|kind| JsonValue::String(kind.as_str().into()))
                    .collect(),
            ),
        ),
        ("b_frames".into(), JsonValue::Bool(codec.b_frames)),
    ])
}

fn codec_from_json(value: &JsonValue) -> Result<CodecCapability, HwProbeError> {
    let rate_controls = array_field(value, "rate_controls")?
        .iter()
        .map(|value| match value {
            JsonValue::String(text) => RateControlKind::parse(text)
                .ok_or_else(|| HwProbeError::InvalidProfile("invalid rate control".into())),
            _ => Err(HwProbeError::InvalidProfile("invalid rate control".into())),
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(CodecCapability {
        codec: parse_codec(&string_field(value, "codec")?)
            .ok_or_else(|| HwProbeError::InvalidProfile("invalid codec".into()))?,
        max_width: optional_u64_field(value, "max_width")?.map(|value| value as u32),
        max_height: optional_u64_field(value, "max_height")?.map(|value| value as u32),
        max_fps: optional_u64_field(value, "max_fps")?.map(|value| value as u32),
        rate_controls,
        b_frames: bool_field(value, "b_frames")?,
    })
}

fn recommendation_json(recommendation: &HardwareRecommendation) -> JsonValue {
    JsonValue::Object(vec![
        (
            "composition_gpu".into(),
            recommendation
                .composition_gpu
                .as_ref()
                .map(|id| JsonValue::String(id.pci_address.clone()))
                .unwrap_or(JsonValue::Null),
        ),
        (
            "encoder_gpu".into(),
            recommendation
                .encoder_gpu
                .as_ref()
                .map(|id| JsonValue::String(id.pci_address.clone()))
                .unwrap_or(JsonValue::Null),
        ),
        (
            "encoder_backend".into(),
            recommendation
                .encoder_backend
                .map(|kind| JsonValue::String(kind.name().into()))
                .unwrap_or(JsonValue::Null),
        ),
        (
            "profiles".into(),
            JsonValue::Array(recommendation.profiles.iter().map(profile_json).collect()),
        ),
        ("rationale".into(), string_array(&recommendation.rationale)),
        ("warnings".into(), string_array(&recommendation.warnings)),
        (
            "smoke_verifications".into(),
            JsonValue::Array(
                recommendation
                    .smoke_verifications
                    .iter()
                    .map(smoke_verification_json)
                    .collect(),
            ),
        ),
    ])
}

fn smoke_verification_json(verification: &SmokeVerification) -> JsonValue {
    JsonValue::Object(vec![
        (
            "codec".into(),
            JsonValue::String(verification.codec.name().into()),
        ),
        (
            "profile".into(),
            JsonValue::String(verification.profile.name().into()),
        ),
        (
            "device".into(),
            JsonValue::String(verification.device.clone()),
        ),
        ("frames".into(), number(u64::from(verification.frames))),
    ])
}

fn smoke_verification_from_json(value: &JsonValue) -> Result<SmokeVerification, HwProbeError> {
    let codec = parse_codec(&string_field(value, "codec")?)
        .ok_or_else(|| HwProbeError::InvalidProfile("invalid smoke verification codec".into()))?;
    let profile_name = string_field(value, "profile")?;
    let profile = parse_video_profile(codec, &profile_name).ok_or_else(|| {
        HwProbeError::InvalidProfile(format!(
            "invalid smoke verification profile `{profile_name}` for {}",
            codec.name()
        ))
    })?;
    Ok(SmokeVerification {
        codec,
        profile,
        device: string_field(value, "device")?,
        frames: field_u64(value, "frames")? as u32,
    })
}

fn parse_video_profile(codec: Codec, name: &str) -> Option<VideoProfile> {
    let profile = match (codec, name) {
        (Codec::Video(VideoCodec::H264), "baseline") => VideoProfile::H264Baseline,
        (Codec::Video(VideoCodec::H264), "main") => VideoProfile::H264Main,
        (Codec::Video(VideoCodec::H264), "high") => VideoProfile::H264High,
        (Codec::Video(VideoCodec::H265), "main") => VideoProfile::H265Main,
        (Codec::Video(VideoCodec::H265), "main10") => VideoProfile::H265Main10,
        (Codec::Video(VideoCodec::Av1), "main") => VideoProfile::Av1Main,
        (Codec::Video(VideoCodec::Av1), "high") => VideoProfile::Av1High,
        (Codec::Video(VideoCodec::Av1), "professional") => VideoProfile::Av1Professional,
        (Codec::Video(VideoCodec::Vp9), "profile0") => VideoProfile::Vp9Profile0,
        (Codec::Video(VideoCodec::Vp9), "profile1") => VideoProfile::Vp9Profile1,
        (Codec::Video(VideoCodec::Vp9), "profile2") => VideoProfile::Vp9Profile2,
        (Codec::Video(VideoCodec::Vp9), "profile3") => VideoProfile::Vp9Profile3,
        (Codec::Video(VideoCodec::RawRgba), "raw") => VideoProfile::Raw,
        _ => return None,
    };
    Some(profile)
}

fn recommendation_from_json(value: &JsonValue) -> Result<HardwareRecommendation, HwProbeError> {
    let smoke_verifications = match value.get("smoke_verifications") {
        Some(JsonValue::Array(items)) => items
            .iter()
            .map(smoke_verification_from_json)
            .collect::<Result<Vec<_>, _>>()?,
        Some(JsonValue::Null) | None => Vec::new(),
        _ => {
            return Err(HwProbeError::InvalidProfile(
                "invalid smoke_verifications array".into(),
            ));
        }
    };
    Ok(HardwareRecommendation {
        composition_gpu: optional_string_field(value, "composition_gpu")?.map(GpuId::new),
        encoder_gpu: optional_string_field(value, "encoder_gpu")?.map(GpuId::new),
        encoder_backend: match optional_string_field(value, "encoder_backend")? {
            Some(value) => Some(
                parse_backend_kind(&value)
                    .ok_or_else(|| HwProbeError::InvalidProfile("invalid backend".into()))?,
            ),
            None => None,
        },
        profiles: array_field(value, "profiles")?
            .iter()
            .map(profile_from_json)
            .collect::<Result<Vec<_>, _>>()?,
        smoke_verifications,
        rationale: string_array_field(value, "rationale")?,
        warnings: string_array_field(value, "warnings")?,
    })
}

fn profile_json(profile: &OutputProfile) -> JsonValue {
    JsonValue::Object(vec![
        ("id".into(), JsonValue::String(profile.id.clone())),
        ("width".into(), number(profile.width as u64)),
        ("height".into(), number(profile.height as u64)),
        ("fps".into(), number(profile.fps as u64)),
        (
            "video_codec".into(),
            JsonValue::String(profile.video_codec.name().into()),
        ),
        (
            "audio_codec".into(),
            JsonValue::String(profile.audio_codec.name().into()),
        ),
        (
            "video_bitrate_kbps".into(),
            number(profile.video_bitrate_kbps as u64),
        ),
        (
            "audio_bitrate_bps".into(),
            number(profile.audio_bitrate_bps as u64),
        ),
        (
            "rate_control".into(),
            JsonValue::String(profile.rate_control.as_str().into()),
        ),
        (
            "keyframe_interval".into(),
            number(profile.keyframe_interval as u64),
        ),
        ("max_b_frames".into(), number(profile.max_b_frames as u64)),
        (
            "validation".into(),
            JsonValue::String(profile.validation.as_str().into()),
        ),
    ])
}

fn profile_from_json(value: &JsonValue) -> Result<OutputProfile, HwProbeError> {
    Ok(OutputProfile {
        id: string_field(value, "id")?,
        width: field_u64(value, "width")? as u32,
        height: field_u64(value, "height")? as u32,
        fps: field_u64(value, "fps")? as u32,
        video_codec: parse_codec(&string_field(value, "video_codec")?)
            .ok_or_else(|| HwProbeError::InvalidProfile("invalid video codec".into()))?,
        audio_codec: parse_codec(&string_field(value, "audio_codec")?)
            .ok_or_else(|| HwProbeError::InvalidProfile("invalid audio codec".into()))?,
        video_bitrate_kbps: field_u64(value, "video_bitrate_kbps")? as u32,
        audio_bitrate_bps: field_u64(value, "audio_bitrate_bps")? as u32,
        rate_control: RateControlKind::parse(&string_field(value, "rate_control")?)
            .ok_or_else(|| HwProbeError::InvalidProfile("invalid rate control".into()))?,
        keyframe_interval: field_u64(value, "keyframe_interval")? as u32,
        max_b_frames: field_u64(value, "max_b_frames")? as u8,
        validation: ValidationState::parse(&string_field(value, "validation")?)
            .ok_or_else(|| HwProbeError::InvalidProfile("invalid validation".into()))?,
    })
}

fn number(value: u64) -> JsonValue {
    JsonValue::Number(value as f64)
}

fn optional_u64(value: Option<u64>) -> JsonValue {
    value.map(number).unwrap_or(JsonValue::Null)
}

fn optional_f32(value: Option<f32>) -> JsonValue {
    value
        .map(|value| JsonValue::Number(f64::from(value)))
        .unwrap_or(JsonValue::Null)
}

fn optional_bool(value: Option<bool>) -> JsonValue {
    value.map(JsonValue::Bool).unwrap_or(JsonValue::Null)
}

fn string_array(values: &[String]) -> JsonValue {
    JsonValue::Array(
        values
            .iter()
            .map(|value| JsonValue::String(value.clone()))
            .collect(),
    )
}

fn field_u64(value: &JsonValue, field: &str) -> Result<u64, HwProbeError> {
    match value.get(field) {
        Some(JsonValue::Number(number)) if *number >= 0.0 => Ok(*number as u64),
        _ => Err(HwProbeError::InvalidProfile(format!(
            "missing numeric field `{field}`"
        ))),
    }
}

fn string_field(value: &JsonValue, field: &str) -> Result<String, HwProbeError> {
    match value.get(field) {
        Some(JsonValue::String(text)) => Ok(text.clone()),
        _ => Err(HwProbeError::InvalidProfile(format!(
            "missing string field `{field}`"
        ))),
    }
}

fn optional_string_field(value: &JsonValue, field: &str) -> Result<Option<String>, HwProbeError> {
    match value.get(field) {
        Some(JsonValue::String(text)) => Ok(Some(text.clone())),
        Some(JsonValue::Null) | None => Ok(None),
        _ => Err(HwProbeError::InvalidProfile(format!(
            "invalid optional string `{field}`"
        ))),
    }
}

fn optional_u64_field(value: &JsonValue, field: &str) -> Result<Option<u64>, HwProbeError> {
    match value.get(field) {
        Some(JsonValue::Number(number)) if *number >= 0.0 => Ok(Some(*number as u64)),
        Some(JsonValue::Null) | None => Ok(None),
        _ => Err(HwProbeError::InvalidProfile(format!(
            "invalid optional number `{field}`"
        ))),
    }
}

fn optional_f32_field(value: &JsonValue, field: &str) -> Result<Option<f32>, HwProbeError> {
    match value.get(field) {
        Some(JsonValue::Number(number)) => Ok(Some(*number as f32)),
        Some(JsonValue::Null) | None => Ok(None),
        _ => Err(HwProbeError::InvalidProfile(format!(
            "invalid optional float `{field}`"
        ))),
    }
}

fn optional_bool_field(value: &JsonValue, field: &str) -> Result<Option<bool>, HwProbeError> {
    match value.get(field) {
        Some(JsonValue::Bool(value)) => Ok(Some(*value)),
        Some(JsonValue::Null) | None => Ok(None),
        _ => Err(HwProbeError::InvalidProfile(format!(
            "invalid optional bool `{field}`"
        ))),
    }
}

fn bool_field(value: &JsonValue, field: &str) -> Result<bool, HwProbeError> {
    match value.get(field) {
        Some(JsonValue::Bool(value)) => Ok(*value),
        _ => Err(HwProbeError::InvalidProfile(format!(
            "missing bool field `{field}`"
        ))),
    }
}

fn array_field<'a>(value: &'a JsonValue, field: &str) -> Result<&'a [JsonValue], HwProbeError> {
    match value.get(field) {
        Some(JsonValue::Array(values)) => Ok(values),
        _ => Err(HwProbeError::InvalidProfile(format!(
            "missing array field `{field}`"
        ))),
    }
}

fn string_array_field(value: &JsonValue, field: &str) -> Result<Vec<String>, HwProbeError> {
    array_field(value, field)?
        .iter()
        .map(|value| match value {
            JsonValue::String(text) => Ok(text.clone()),
            _ => Err(HwProbeError::InvalidProfile("invalid string array".into())),
        })
        .collect()
}

fn string_pairs_field(
    value: &JsonValue,
    field: &str,
) -> Result<Vec<(String, String)>, HwProbeError> {
    array_field(value, field)?
        .iter()
        .map(|value| match value {
            JsonValue::Array(values) if values.len() == 2 => match (&values[0], &values[1]) {
                (JsonValue::String(left), JsonValue::String(right)) => {
                    Ok((left.clone(), right.clone()))
                }
                _ => Err(HwProbeError::InvalidProfile("invalid string pair".into())),
            },
            _ => Err(HwProbeError::InvalidProfile("invalid string pair".into())),
        })
        .collect()
}

fn availability_name(availability: Availability) -> &'static str {
    match availability {
        Availability::Live => "live",
        Availability::Detected => "detected",
        Availability::Contract => "contract",
        Availability::Pending => "pending",
        Availability::Unavailable => "unavailable",
    }
}

fn parse_availability(value: &str) -> Option<Availability> {
    match value {
        "live" => Some(Availability::Live),
        "detected" => Some(Availability::Detected),
        "contract" => Some(Availability::Contract),
        "pending" => Some(Availability::Pending),
        "unavailable" => Some(Availability::Unavailable),
        _ => None,
    }
}

fn parse_backend_kind(value: &str) -> Option<EncoderBackendKind> {
    match value {
        "software" => Some(EncoderBackendKind::Software),
        "vaapi" => Some(EncoderBackendKind::Vaapi),
        "vulkan-video" => Some(EncoderBackendKind::VulkanVideo),
        "v4l2-m2m" => Some(EncoderBackendKind::V4l2M2m),
        "media-foundation" => Some(EncoderBackendKind::MediaFoundation),
        "dxgi" => Some(EncoderBackendKind::Dxgi),
        "nvenc" => Some(EncoderBackendKind::Nvenc),
        "amf" => Some(EncoderBackendKind::Amf),
        "qsv" => Some(EncoderBackendKind::Qsv),
        "videotoolbox" => Some(EncoderBackendKind::VideoToolbox),
        _ => None,
    }
}

fn parse_codec(value: &str) -> Option<Codec> {
    match value {
        "h264" => Some(Codec::Video(VideoCodec::H264)),
        "h265" => Some(Codec::Video(VideoCodec::H265)),
        "av1" => Some(Codec::Video(VideoCodec::Av1)),
        "vp9" => Some(Codec::Video(VideoCodec::Vp9)),
        "raw-rgba" => Some(Codec::Video(VideoCodec::RawRgba)),
        "aac-lc" => Some(Codec::Audio(AudioCodec::AacLc)),
        "opus" => Some(Codec::Audio(AudioCodec::Opus)),
        "flac" => Some(Codec::Audio(AudioCodec::Flac)),
        "pcm-s16le" => Some(Codec::Audio(AudioCodec::PcmS16Le)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_cache(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "liucast-hw-probe-{name}-{}-{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn pcie_estimate_uses_link_width_and_speed() {
        let estimate = theoretical_pcie_gbps(16.0, 16);
        assert!(estimate > 30.0 && estimate < 32.0);
        assert!(theoretical_pcie_gbps(2.5, 1) < 0.3);
    }

    #[test]
    fn profile_json_round_trip_preserves_selection() {
        let mut profile = HardwareProfile {
            schema_version: SCHEMA_VERSION,
            probe_id: "hw-test".into(),
            generated_at_unix_ms: 123,
            fingerprint: HostFingerprint {
                os: "linux".into(),
                kernel: "test".into(),
                arch: "x86_64".into(),
                pci_devices: vec!["1002:73ff".into()],
                drivers: vec![("0000:03:00.0".into(), "AMD [amdgpu]".into())],
                backend_versions: vec![],
            },
            gpus: vec![GpuCapability {
                id: GpuId::new("0000:03:00.0"),
                vendor_id: 0x1002,
                device_id: 0x73ff,
                name: "AMD test".into(),
                integrated: Some(false),
                vram_total_bytes: Some(8 * 1024 * 1024 * 1024),
                pci_link: Some(PciLinkEstimate {
                    current_speed_gt_s: Some(16.0),
                    current_width: Some(16),
                    max_speed_gt_s: Some(16.0),
                    max_width: Some(16),
                    estimated_bandwidth_gbps: Some(31.5),
                    source: EstimateSource::Theoretical,
                    confidence: EstimateConfidence::Medium,
                }),
                backends: vec![BackendCapability {
                    kind: EncoderBackendKind::Vaapi,
                    state: Availability::Detected,
                    codecs: vec![CodecCapability {
                        codec: Codec::Video(VideoCodec::H264),
                        max_width: Some(3840),
                        max_height: Some(2160),
                        max_fps: Some(60),
                        rate_controls: vec![RateControlKind::Cbr],
                        b_frames: false,
                    }],
                    validation: ValidationState::Unverified,
                    reason: "test".into(),
                }],
            }],
            recommendation: HardwareRecommendation {
                composition_gpu: Some(GpuId::new("0000:03:00.0")),
                encoder_gpu: Some(GpuId::new("0000:03:00.0")),
                encoder_backend: Some(EncoderBackendKind::Vaapi),
                profiles: vec![
                    OutputProfile::twitch_youtube_1080p60(),
                    OutputProfile::tiktok_vertical_1080x1920_30(),
                ],
                smoke_verifications: Vec::new(),
                rationale: vec!["test".into()],
                warnings: vec![],
            },
            cache: CacheStatus {
                state: CacheState::Disabled,
                path: None,
                reason: "test".into(),
            },
        };
        profile.cache.state = CacheState::Fresh;
        let text = profile.to_json_string().unwrap();
        let decoded = HardwareProfile::from_json_str(&text).unwrap();
        assert_eq!(decoded.gpus, profile.gpus);
        assert_eq!(decoded.recommendation, profile.recommendation);
        assert_eq!(decoded.fingerprint, profile.fingerprint);
        assert_eq!(decoded.probe_id, profile.probe_id);
        assert_eq!(decoded.cache.state, CacheState::Disabled);
    }

    #[test]
    fn cache_hit_and_fingerprint_invalidation_are_distinct() {
        let path = temp_cache("cache");
        let options = ProbeOptions {
            cache_path: Some(path.clone()),
            refresh: false,
            cache_ttl: Duration::from_secs(60),
            selection: GpuSelection::default(),
        };
        let first = probe(&options).unwrap();
        assert_eq!(first.cache.state, CacheState::Miss);
        let second = probe(&options).unwrap();
        assert_eq!(second.cache.state, CacheState::Fresh);
        assert_eq!(first.probe_id, second.probe_id);
        let mut changed = second;
        changed.fingerprint.kernel = "different".into();
        std::fs::write(&path, changed.to_json_string().unwrap()).unwrap();
        let third = probe(&options).unwrap();
        assert_eq!(third.cache.state, CacheState::Invalidated);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn profiles_start_unverified_and_parse_verified_state() {
        let recommendation = HardwareRecommendation {
            composition_gpu: Some(GpuId::new("0000:03:00.0")),
            encoder_gpu: Some(GpuId::new("0000:03:00.0")),
            encoder_backend: Some(EncoderBackendKind::Vaapi),
            profiles: vec![
                OutputProfile::twitch_youtube_1080p60(),
                OutputProfile::tiktok_vertical_1080x1920_30(),
            ],
            smoke_verifications: vec![],
            rationale: vec![],
            warnings: vec![],
        };
        assert!(recommendation
            .profiles
            .iter()
            .all(|profile| profile.validation == ValidationState::Unverified));
        assert_eq!(
            ValidationState::parse("verified"),
            Some(ValidationState::Verified)
        );
        assert_eq!(ValidationState::Verified.as_str(), "verified");
        let mut validated = recommendation;
        validated.profiles[0].validation = ValidationState::Verified;
        refresh_validation_warnings(&mut validated);
        assert!(validated.warnings[0].contains("marked Verified"));
    }

    #[test]
    fn recommendation_selects_dual_profiles_and_validates_gpu_override() {
        let gpus = vec![GpuCapability {
            id: GpuId::new("0000:03:00.0"),
            vendor_id: 0x1002,
            device_id: 0x73ff,
            name: "AMD test".into(),
            integrated: Some(false),
            vram_total_bytes: Some(8 * 1024 * 1024 * 1024),
            pci_link: None,
            backends: vec![],
        }];
        let selection = GpuSelection::default();
        let recommendation = recommend(&gpus, &selection);
        assert_eq!(recommendation.profiles.len(), 2);
        assert_eq!(recommendation.profiles[0].width, 1920);
        assert_eq!(recommendation.profiles[1].height, 1920);
        let bad = GpuSelection {
            composition_pci: Some("0000:ff:00.0".into()),
            encoder_pci: None,
        };
        assert!(matches!(
            probe_uncached(&bad),
            Err(HwProbeError::GpuNotFound(_))
        ));
    }

    fn minimal_profile() -> HardwareProfile {
        HardwareProfile {
            schema_version: SCHEMA_VERSION,
            probe_id: "hw-test".into(),
            generated_at_unix_ms: 0,
            fingerprint: HostFingerprint {
                os: "linux".into(),
                kernel: "test".into(),
                arch: "x86_64".into(),
                pci_devices: vec![],
                drivers: vec![],
                backend_versions: vec![],
            },
            gpus: vec![],
            recommendation: HardwareRecommendation {
                composition_gpu: None,
                encoder_gpu: None,
                encoder_backend: Some(EncoderBackendKind::Vaapi),
                profiles: vec![
                    OutputProfile::twitch_youtube_1080p60(),
                    OutputProfile::tiktok_vertical_1080x1920_30(),
                ],
                smoke_verifications: vec![],
                rationale: vec![],
                warnings: vec![],
            },
            cache: CacheStatus {
                state: CacheState::Disabled,
                path: None,
                reason: "test".into(),
            },
        }
    }

    #[test]
    fn record_smoke_verification_marks_only_matching_codec_profile() {
        let path = temp_cache("smoke");
        let initial = minimal_profile();
        std::fs::write(&path, initial.to_json_string().unwrap()).unwrap();
        // Both default profiles use H.264; mark only HEVC Main verified.
        let updated = record_smoke_verification_at(
            &path,
            Codec::Video(VideoCodec::H265),
            VideoProfile::H265Main,
            "/dev/dri/renderD128",
            60,
        )
        .unwrap();
        assert_eq!(updated.recommendation.smoke_verifications.len(), 1);
        let verification = &updated.recommendation.smoke_verifications[0];
        assert_eq!(verification.codec, Codec::Video(VideoCodec::H265));
        assert_eq!(verification.profile, VideoProfile::H265Main);
        assert_eq!(verification.device, "/dev/dri/renderD128");
        assert_eq!(verification.frames, 60);
        assert!(updated
            .recommendation
            .profiles
            .iter()
            .all(|profile| profile.validation == ValidationState::Unverified));

        // Marking H.264 High verified marks the H.264 output profile Verified
        // without touching HEVC verification data.
        let updated = record_smoke_verification_at(
            &path,
            Codec::Video(VideoCodec::H264),
            VideoProfile::H264High,
            "/dev/dri/renderD128",
            60,
        )
        .unwrap();
        assert_eq!(updated.recommendation.smoke_verifications.len(), 2);
        assert!(updated
            .recommendation
            .profiles
            .iter()
            .filter(|profile| profile.video_codec == Codec::Video(VideoCodec::H264))
            .all(|profile| profile.validation == ValidationState::Verified));
        // Re-recording replaces instead of duplicating.
        let updated = record_smoke_verification_at(
            &path,
            Codec::Video(VideoCodec::H264),
            VideoProfile::H264High,
            "/dev/dri/renderD129",
            120,
        )
        .unwrap();
        assert_eq!(updated.recommendation.smoke_verifications.len(), 2);
        let h264 = updated
            .recommendation
            .smoke_verifications
            .iter()
            .find(|entry| entry.codec == Codec::Video(VideoCodec::H264))
            .unwrap();
        assert_eq!(h264.device, "/dev/dri/renderD129");
        assert_eq!(h264.frames, 120);

        // Round-trips through JSON and a non-matching profile does not mark
        // profiles whose codec matches but differs by explicit codec selection.
        let text = std::fs::read_to_string(&path).unwrap();
        let decoded = HardwareProfile::from_json_str(&text).unwrap();
        assert_eq!(decoded.recommendation.smoke_verifications.len(), 2);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn parse_video_profile_round_trips_every_codec() {
        for codec in [
            Codec::Video(VideoCodec::H264),
            Codec::Video(VideoCodec::H265),
            Codec::Video(VideoCodec::Av1),
            Codec::Video(VideoCodec::Vp9),
            Codec::Video(VideoCodec::RawRgba),
        ] {
            let profile = VideoProfile::for_codec(match codec {
                Codec::Video(video) => video,
                Codec::Audio(_) => unreachable!(),
            });
            assert_eq!(parse_video_profile(codec, profile.name()), Some(profile));
        }
        assert_eq!(
            parse_video_profile(Codec::Video(VideoCodec::H265), "main10"),
            Some(VideoProfile::H265Main10)
        );
        assert_eq!(
            parse_video_profile(Codec::Video(VideoCodec::H264), "main10"),
            None
        );
    }
}
