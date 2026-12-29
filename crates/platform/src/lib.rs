pub mod tiktok_bridge;
pub mod twitch_chat;
pub mod youtube_chat;

use std::fmt;

use liucast_auth::OAuthProvider;
use liucast_codec::{AudioCodec, Codec, VideoCodec};
use liucast_rtmp::RtmpUrl;
use liucast_secrets::{SecretKey, SecretStore};
use liucast_stream::{Canvas, OutputConfig, TransportKind};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum PlatformKind {
    Twitch,
    YouTube,
    TikTok,
    Rtmp,
    Rtmps,
}

impl PlatformKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Twitch => "twitch",
            Self::YouTube => "youtube",
            Self::TikTok => "tiktok",
            Self::Rtmp => "rtmp",
            Self::Rtmps => "rtmps",
        }
    }

    pub fn descriptor(self) -> PlatformDescriptor {
        match self {
            Self::Twitch => PlatformDescriptor {
                kind: self,
                display_name: "Twitch",
                default_ingest_url: "rtmp://live.twitch.tv/app",
                oauth_provider: Some(OAuthProvider::Twitch),
                api_access: ApiAccess::Public,
                supports_rtmps: true,
                notes: "Manual RTMP/RTMPS ingest is available; OAuth is for account APIs.",
            },
            Self::YouTube => PlatformDescriptor {
                kind: self,
                display_name: "YouTube",
                default_ingest_url: "rtmp://a.rtmp.youtube.com/live2",
                oauth_provider: Some(OAuthProvider::YouTube),
                api_access: ApiAccess::Public,
                supports_rtmps: true,
                notes: "Manual RTMP/RTMPS ingest is available; broadcast management needs OAuth.",
            },
            Self::TikTok => PlatformDescriptor {
                kind: self,
                display_name: "TikTok",
                default_ingest_url: "",
                oauth_provider: Some(OAuthProvider::TikTok),
                api_access: ApiAccess::RequiresApproval,
                supports_rtmps: true,
                notes: "Live API and ingest access require approval; no public access is assumed.",
            },
            Self::Rtmp => PlatformDescriptor {
                kind: self,
                display_name: "Custom RTMP",
                default_ingest_url: "rtmp://localhost/live",
                oauth_provider: None,
                api_access: ApiAccess::Public,
                supports_rtmps: false,
                notes: "Generic RTMP ingest with a manually supplied stream key.",
            },
            Self::Rtmps => PlatformDescriptor {
                kind: self,
                display_name: "Custom RTMPS",
                default_ingest_url: "rtmps://localhost/live",
                oauth_provider: None,
                api_access: ApiAccess::Public,
                supports_rtmps: true,
                notes: if cfg!(any(target_os = "linux", target_os = "windows")) {
                    "RTMPS uses fail-closed TLS 1.3 with Linux/Windows system roots; verify the ingest with `liucast preflight`."
                } else {
                    "RTMPS needs the native TLS 1.3 backend, unavailable on this target; it fails closed."
                },
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ApiAccess {
    Public,
    RequiresApproval,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlatformDescriptor {
    pub kind: PlatformKind,
    pub display_name: &'static str,
    pub default_ingest_url: &'static str,
    pub oauth_provider: Option<OAuthProvider>,
    pub api_access: ApiAccess,
    pub supports_rtmps: bool,
    pub notes: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlatformOutput {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_codec: Codec,
    pub audio_codec: Codec,
    pub video_bitrate_kbps: u32,
    pub audio_bitrate_bps: u32,
}

impl PlatformOutput {
    pub fn twitch_youtube_1080p60() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 60,
            video_codec: Codec::Video(VideoCodec::H264),
            audio_codec: Codec::Audio(AudioCodec::AacLc),
            video_bitrate_kbps: 6_000,
            audio_bitrate_bps: 160_000,
        }
    }

    pub fn tiktok_vertical_1080x1920_30() -> Self {
        Self {
            width: 1080,
            height: 1920,
            fps: 30,
            video_codec: Codec::Video(VideoCodec::H264),
            audio_codec: Codec::Audio(AudioCodec::AacLc),
            video_bitrate_kbps: 4_500,
            audio_bitrate_bps: 128_000,
        }
    }
}

#[derive(Clone)]
pub struct ConnectionRequest {
    pub platform: PlatformKind,
    pub ingest_url: String,
    pub stream_key: String,
    pub credential_id: String,
    pub output: PlatformOutput,
    /// Test-only override for RAW/synthetic external destinations.
    pub allow_synthetic: bool,
}

impl fmt::Debug for ConnectionRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionRequest")
            .field("platform", &self.platform)
            .field("ingest_url", &self.ingest_url)
            .field("stream_key", &"<redacted>")
            .field("credential_id", &self.credential_id)
            .field("output", &self.output)
            .field("allow_synthetic", &self.allow_synthetic)
            .finish()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ValidationReport {
    pub ok: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub required_actions: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ConnectionPlan {
    pub descriptor: PlatformDescriptor,
    pub transport: TransportKind,
    pub output: OutputConfig,
    pub validation: ValidationReport,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlatformError {
    Invalid(Vec<String>),
    Unsupported(String),
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(errors) => {
                write!(f, "invalid platform connection: {}", errors.join("; "))
            }
            Self::Unsupported(message) => write!(f, "unsupported platform connection: {message}"),
        }
    }
}

impl std::error::Error for PlatformError {}

pub trait PlatformConnector {
    fn descriptor(&self) -> PlatformDescriptor;
    fn validate(&self, request: &ConnectionRequest) -> ValidationReport;
    fn build_plan(&self, request: &ConnectionRequest) -> Result<ConnectionPlan, PlatformError>;
}

pub struct GenericConnector {
    kind: PlatformKind,
}

impl GenericConnector {
    pub fn new(kind: PlatformKind) -> Self {
        Self { kind }
    }
}

impl PlatformConnector for GenericConnector {
    fn descriptor(&self) -> PlatformDescriptor {
        self.kind.descriptor()
    }

    fn validate(&self, request: &ConnectionRequest) -> ValidationReport {
        let descriptor = self.descriptor();
        let mut report = ValidationReport::default();
        if request.platform != self.kind {
            report.errors.push(format!(
                "request platform does not match {}",
                descriptor.display_name
            ));
        }
        if request.stream_key.trim().is_empty() {
            report.errors.push("stream key is required".into());
        }
        if request.stream_key.as_bytes().contains(&0) {
            report.errors.push("stream key contains a NUL byte".into());
        }
        if request.ingest_url.trim().is_empty() {
            report.errors.push("ingest URL is required".into());
        } else if request.stream_key.len() >= 6 && request.ingest_url.contains(&request.stream_key)
        {
            report
                .errors
                .push("stream key must not be embedded in the ingest URL".into());
        } else {
            match RtmpUrl::parse(&request.ingest_url, "validation-key") {
                Ok(url) => {
                    if self.kind == PlatformKind::Rtmp && url.tls {
                        report
                            .errors
                            .push("use the RTMPS connector for an rtmps:// URL".into());
                    }
                    if self.kind == PlatformKind::Rtmps && !url.tls {
                        report
                            .errors
                            .push("RTMPS connector requires an rtmps:// URL".into());
                    }
                    if url.tls {
                        if cfg!(any(target_os = "linux", target_os = "windows")) {
                            report.warnings.push(
                                "RTMPS uses TLS 1.3 fail-closed; verify the endpoint handshake with `liucast preflight` before emitting"
                                    .into(),
                            );
                            report.required_actions.push(
                                "run `liucast preflight` to verify TLS 1.3, capture, encoder and keyring credentials"
                                    .into(),
                            );
                        } else {
                            report.warnings.push(
                                "RTMPS is not live because the native TLS backend is unavailable"
                                    .into(),
                            );
                            report
                                .required_actions
                                .push("provide a native TLS backend or use plain RTMP".into());
                        }
                    }
                }
                Err(error) => report.errors.push(error.to_string()),
            }
        }
        if descriptor.api_access == ApiAccess::RequiresApproval {
            report.warnings.push(descriptor.notes.into());
            report
                .required_actions
                .push("confirm approved TikTok Live API/ingest access for this account".into());
        }
        if request.output.width == 0 || request.output.height == 0 || request.output.fps == 0 {
            report
                .errors
                .push("output width, height and fps must be non-zero".into());
        }
        if request.output.video_bitrate_kbps == 0 || request.output.audio_bitrate_bps == 0 {
            report
                .errors
                .push("output bitrates must be non-zero".into());
        }
        if request.output.video_codec != Codec::Video(VideoCodec::H264) {
            report
                .errors
                .push("RTMP/FLV output currently requires H.264 video".into());
        }
        if request.output.video_codec == Codec::Video(VideoCodec::RawRgba)
            && !request.allow_synthetic
        {
            report.errors.push(
                "RAW/synthetic video is blocked for external destinations unless --allow-synthetic is set for tests"
                    .into(),
            );
        }
        if request.output.audio_codec != Codec::Audio(AudioCodec::AacLc) {
            report
                .errors
                .push("RTMP/FLV output currently requires AAC-LC audio".into());
        }
        report.ok = report.errors.is_empty();
        report
    }

    fn build_plan(&self, request: &ConnectionRequest) -> Result<ConnectionPlan, PlatformError> {
        let validation = self.validate(request);
        if !validation.ok {
            return Err(PlatformError::Invalid(validation.errors.clone()));
        }
        let descriptor = self.descriptor();
        let transport = if request.ingest_url.starts_with("rtmps://") {
            TransportKind::Rtmps
        } else {
            TransportKind::Rtmp
        };
        let mut output = OutputConfig::new(
            1,
            descriptor.display_name,
            Canvas::new(
                request.output.width,
                request.output.height,
                request.output.fps,
            ),
        );
        output.destination = request.ingest_url.clone();
        output.transport = transport;
        output.credential_id = request.credential_id.clone();
        output.video_codec = request.output.video_codec;
        output.audio_codec = request.output.audio_codec;
        output.video_bitrate_kbps = request.output.video_bitrate_kbps;
        output.audio_bitrate_bps = request.output.audio_bitrate_bps;
        output.allow_synthetic = request.allow_synthetic;
        Ok(ConnectionPlan {
            descriptor,
            transport,
            output,
            validation,
        })
    }
}

pub struct PlatformRegistry {
    connectors: Vec<Box<dyn PlatformConnector>>,
}

impl Default for PlatformRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformRegistry {
    pub fn new() -> Self {
        Self {
            connectors: vec![
                Box::new(GenericConnector::new(PlatformKind::Twitch)),
                Box::new(GenericConnector::new(PlatformKind::YouTube)),
                Box::new(GenericConnector::new(PlatformKind::TikTok)),
                Box::new(GenericConnector::new(PlatformKind::Rtmp)),
                Box::new(GenericConnector::new(PlatformKind::Rtmps)),
            ],
        }
    }

    pub fn descriptors(&self) -> Vec<PlatformDescriptor> {
        self.connectors
            .iter()
            .map(|connector| connector.descriptor())
            .collect()
    }

    pub fn connector(&self, kind: PlatformKind) -> Option<&dyn PlatformConnector> {
        self.connectors
            .iter()
            .find(|connector| connector.descriptor().kind == kind)
            .map(|connector| connector.as_ref())
    }
}

pub struct PlatformCredentialStore<S> {
    store: S,
}

impl<S: SecretStore> PlatformCredentialStore<S> {
    pub fn new(store: S) -> Self {
        Self { store }
    }

    pub fn save(&self, platform: PlatformKind, key: &str) -> Result<(), PlatformError> {
        if key.trim().is_empty() {
            return Err(PlatformError::Invalid(vec![
                "stream key cannot be empty".into()
            ]));
        }
        self.store
            .set(secret_key(platform), key)
            .map_err(|error| PlatformError::Unsupported(error.to_string()))
    }

    pub fn load(&self, platform: PlatformKind) -> Result<Option<String>, PlatformError> {
        self.store
            .get(secret_key(platform))
            .map_err(|error| PlatformError::Unsupported(error.to_string()))
    }

    pub fn delete(&self, platform: PlatformKind) -> Result<(), PlatformError> {
        self.store
            .delete(secret_key(platform))
            .map_err(|error| PlatformError::Unsupported(error.to_string()))
    }
}

fn secret_key(platform: PlatformKind) -> SecretKey {
    match platform {
        PlatformKind::Twitch => SecretKey::TwitchStreamKey,
        PlatformKind::YouTube => SecretKey::YouTubeStreamKey,
        PlatformKind::TikTok => SecretKey::TikTokStreamKey,
        PlatformKind::Rtmp | PlatformKind::Rtmps => SecretKey::GenericStreamKey,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_secrets::MemorySecretStore;

    fn request(platform: PlatformKind) -> ConnectionRequest {
        let descriptor = platform.descriptor();
        ConnectionRequest {
            platform,
            ingest_url: if descriptor.default_ingest_url.is_empty() {
                "rtmp://ingest.example.com/live".into()
            } else {
                descriptor.default_ingest_url.into()
            },
            stream_key: "secret-key".into(),
            credential_id: format!("{}-main", platform.name()),
            output: PlatformOutput::twitch_youtube_1080p60(),
            allow_synthetic: false,
        }
    }

    #[test]
    fn registry_marks_tiktok_as_requiring_approval() {
        let registry = PlatformRegistry::new();
        let descriptors = registry.descriptors();
        assert_eq!(descriptors.len(), 5);
        let tiktok = descriptors
            .iter()
            .find(|descriptor| descriptor.kind == PlatformKind::TikTok)
            .unwrap();
        assert_eq!(tiktok.api_access, ApiAccess::RequiresApproval);
        assert!(tiktok.default_ingest_url.is_empty());
    }

    #[test]
    fn valid_twitch_request_builds_an_output_config() {
        let registry = PlatformRegistry::new();
        let connector = registry.connector(PlatformKind::Twitch).unwrap();
        let mut request = request(PlatformKind::Twitch);
        request.output = PlatformOutput::tiktok_vertical_1080x1920_30();
        let plan = connector.build_plan(&request).unwrap();
        assert_eq!(plan.transport, TransportKind::Rtmp);
        assert_eq!(plan.output.canvas.width, 1080);
        assert_eq!(plan.output.canvas.height, 1920);
        assert_eq!(plan.output.canvas.fps, 30);
        assert_eq!(plan.output.credential_id, "twitch-main");
        assert!(plan.validation.ok);
    }

    #[test]
    fn rtmps_and_tiktok_surface_required_actions_without_claiming_live_support() {
        let registry = PlatformRegistry::new();
        let rtmps = registry.connector(PlatformKind::Rtmps).unwrap();
        let report = rtmps.validate(&request(PlatformKind::Rtmps));
        assert!(report.ok);
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("TLS")));
        assert!(!report.required_actions.is_empty());

        let tiktok = registry.connector(PlatformKind::TikTok).unwrap();
        let report = tiktok.validate(&request(PlatformKind::TikTok));
        assert!(report.ok);
        assert!(report
            .required_actions
            .iter()
            .any(|action| action.contains("TikTok")));
    }

    #[test]
    fn rtmps_descriptor_matches_the_tls_backend_state() {
        let registry = PlatformRegistry::new();
        let notes = registry
            .connector(PlatformKind::Rtmps)
            .unwrap()
            .descriptor()
            .notes;
        if cfg!(any(target_os = "linux", target_os = "windows")) {
            assert!(notes.contains("TLS 1.3"));
            assert!(notes.contains("preflight"));
            assert!(!notes.contains("not live"));
        } else {
            assert!(notes.contains("fails closed"));
        }
    }

    #[test]
    fn invalid_keys_urls_and_codecs_are_rejected() {
        let registry = PlatformRegistry::new();
        let connector = registry.connector(PlatformKind::Rtmp).unwrap();
        let mut req = request(PlatformKind::Rtmp);
        req.stream_key = "  ".into();
        req.ingest_url = "https://example.com/live".into();
        req.output.video_codec = Codec::Video(VideoCodec::Vp9);
        let report = connector.validate(&req);
        assert!(!report.ok);
        assert!(report
            .errors
            .iter()
            .any(|error| error.contains("stream key")));
        assert!(report.errors.iter().any(|error| error.contains("RTMP")));
        assert!(report.errors.iter().any(|error| error.contains("H.264")));
        assert!(!format!("{:?}", request(PlatformKind::Twitch)).contains("secret-key"));
    }

    #[test]
    fn raw_external_outputs_are_blocked_by_default() {
        let registry = PlatformRegistry::new();
        let connector = registry.connector(PlatformKind::Rtmp).unwrap();
        let mut req = request(PlatformKind::Rtmp);
        req.output.video_codec = Codec::Video(VideoCodec::RawRgba);
        let report = connector.validate(&req);
        assert!(!report.ok);
        assert!(report
            .errors
            .iter()
            .any(|error| error.contains("RAW/synthetic") && error.contains("--allow-synthetic")));
        req.allow_synthetic = true;
        let report = connector.validate(&req);
        assert!(!report.ok); // RTMP still requires H.264; the test flag never relaxes the wire codec.
        assert!(!report
            .errors
            .iter()
            .any(|error| error.contains("RAW/synthetic")));

        let mut h264 = request(PlatformKind::Rtmp);
        h264.allow_synthetic = true;
        let report = connector.validate(&h264);
        assert!(report.ok, "{:?}", report.errors);
        let plan = connector.build_plan(&h264).unwrap();
        assert!(plan.output.allow_synthetic);
    }

    #[test]
    fn credentials_round_trip_in_the_secret_store() {
        let store = PlatformCredentialStore::new(MemorySecretStore::default());
        store.save(PlatformKind::YouTube, "youtube-key").unwrap();
        assert_eq!(
            store.load(PlatformKind::YouTube).unwrap().as_deref(),
            Some("youtube-key")
        );
        store.delete(PlatformKind::YouTube).unwrap();
        assert!(store.load(PlatformKind::YouTube).unwrap().is_none());
    }
}
