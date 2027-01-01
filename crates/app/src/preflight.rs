//! `liucast preflight`: fail-closed validation before emitting externally.

use std::time::Duration;

use liucast_capture::{
    CaptureAvailability, CaptureBackendInfo, CaptureBackendKind, CaptureRegistry,
};
use liucast_codec::{Codec, VideoCodec};
use liucast_net::SystemTls;
use liucast_platform::{
    ConnectionRequest, PlatformCredentialStore, PlatformKind, PlatformOutput, PlatformRegistry,
};
use liucast_rtmp::RtmpUrl;
use liucast_secrets::{SecretStore, SystemSecretStore};

pub(crate) const DEFAULT_KEYRING_SERVICE: &str = "org.liucast.LiuCast";
const DEFAULT_TIMEOUT_MS: u64 = 5_000;

#[derive(Clone, Debug)]
struct PreflightOptions {
    platform: PlatformKind,
    ingest_url: String,
    width: u32,
    height: u32,
    fps: u32,
    video_bitrate_kbps: u32,
    audio_bitrate_bps: u32,
    keyframe_interval: u32,
    credential_id: String,
    keyring_service: String,
    timeout: Duration,
    allow_synthetic: bool,
}

fn parse_platform(value: &str) -> Result<PlatformKind, String> {
    match value {
        "twitch" => Ok(PlatformKind::Twitch),
        "youtube" => Ok(PlatformKind::YouTube),
        "tiktok" => Ok(PlatformKind::TikTok),
        "rtmp" => Ok(PlatformKind::Rtmp),
        "rtmps" => Ok(PlatformKind::Rtmps),
        _ => Err("--platform must be twitch, youtube, tiktok, rtmp or rtmps".into()),
    }
}

fn parse_number<T: std::str::FromStr>(value: &str, option: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("invalid numeric value for {option}: {value}"))
}

fn parse_preflight_options(arguments: &[String]) -> Result<PreflightOptions, String> {
    let mut platform = None;
    let mut ingest = None;
    let mut vertical = false;
    let mut width = None;
    let mut height = None;
    let mut fps = None;
    let mut bitrate = None;
    let mut audio_bitrate = None;
    let mut keyframe_interval = None;
    let mut credential_id = None;
    let mut keyring_service = DEFAULT_KEYRING_SERVICE.to_string();
    let mut timeout_ms = DEFAULT_TIMEOUT_MS;
    let mut allow_synthetic = false;

    let mut index = 0;
    while index < arguments.len() {
        let option = arguments[index].as_str();
        match option {
            "--vertical" => {
                vertical = true;
                index += 1;
                continue;
            }
            "--allow-synthetic" => {
                allow_synthetic = true;
                index += 1;
                continue;
            }
            _ => {}
        }
        let value = arguments
            .get(index + 1)
            .ok_or_else(|| format!("missing value for {option}"))?;
        match option {
            "--platform" => platform = Some(parse_platform(value)?),
            "--ingest" => ingest = Some(value.clone()),
            "--width" => width = Some(parse_number(value, option)?),
            "--height" => height = Some(parse_number(value, option)?),
            "--fps" => fps = Some(parse_number(value, option)?),
            "--bitrate" => bitrate = Some(parse_number(value, option)?),
            "--audio-bitrate" => audio_bitrate = Some(parse_number(value, option)?),
            "--keyframe-interval" => keyframe_interval = Some(parse_number(value, option)?),
            "--credential-id" => credential_id = Some(value.clone()),
            "--keyring-service" => keyring_service = value.clone(),
            "--timeout-ms" => timeout_ms = parse_number(value, option)?,
            _ => return Err(format!("unknown preflight option `{option}`")),
        }
        index += 2;
    }

    let platform = platform.ok_or_else(|| "--platform is required".to_string())?;
    if timeout_ms == 0 || timeout_ms > 60_000 {
        return Err("--timeout-ms must be within 1..=60000".into());
    }
    if keyring_service.trim().is_empty() {
        return Err("--keyring-service must be non-empty".into());
    }
    let descriptor = platform.descriptor();
    let ingest_url = ingest.unwrap_or_else(|| descriptor.default_ingest_url.to_string());
    if ingest_url.trim().is_empty() {
        return Err("--ingest is required for this platform".into());
    }
    let default_output = if vertical {
        PlatformOutput::tiktok_vertical_1080x1920_30()
    } else {
        PlatformOutput::twitch_youtube_1080p60()
    };
    let default_keyframe_interval = if vertical { 60 } else { 120 };
    Ok(PreflightOptions {
        platform,
        ingest_url,
        width: width.unwrap_or(default_output.width),
        height: height.unwrap_or(default_output.height),
        fps: fps.unwrap_or(default_output.fps),
        video_bitrate_kbps: bitrate.unwrap_or(default_output.video_bitrate_kbps),
        audio_bitrate_bps: audio_bitrate.unwrap_or(default_output.audio_bitrate_bps),
        keyframe_interval: keyframe_interval.unwrap_or(default_keyframe_interval),
        credential_id: credential_id.unwrap_or_else(|| format!("{}-main", platform.name())),
        keyring_service,
        timeout: Duration::from_millis(timeout_ms),
        allow_synthetic,
    })
}

fn validate_output_parameters(options: &PreflightOptions) -> Result<String, String> {
    let mut errors = Vec::new();
    if options.width < 16 || options.width > 8192 || !options.width.is_multiple_of(2) {
        errors.push(format!(
            "width {} must be even and within 16..=8192",
            options.width
        ));
    }
    if options.height < 16 || options.height > 8192 || !options.height.is_multiple_of(2) {
        errors.push(format!(
            "height {} must be even and within 16..=8192",
            options.height
        ));
    }
    if options.fps == 0 || options.fps > 120 {
        errors.push(format!("fps {} must be within 1..=120", options.fps));
    }
    if !(100..=100_000).contains(&options.video_bitrate_kbps) {
        errors.push(format!(
            "video bitrate {} kbps must be within 100..=100000",
            options.video_bitrate_kbps
        ));
    }
    if !(8_000..=1_000_000).contains(&options.audio_bitrate_bps) {
        errors.push(format!(
            "audio bitrate {} bps must be within 8000..=1000000",
            options.audio_bitrate_bps
        ));
    }
    let max_gop = options.fps.saturating_mul(10).max(1);
    if options.keyframe_interval == 0 || options.keyframe_interval > max_gop {
        errors.push(format!(
            "keyframe interval {} must be within 1..={} (max 10 s)",
            options.keyframe_interval, max_gop
        ));
    }
    if errors.is_empty() {
        let idr_seconds = f64::from(options.keyframe_interval) / f64::from(options.fps.max(1));
        Ok(format!(
            "{}x{}@{} even H.264, video={} kbps, audio={} bps, IDR={} frames ({:.2}s)",
            options.width,
            options.height,
            options.fps,
            options.video_bitrate_kbps,
            options.audio_bitrate_bps,
            options.keyframe_interval,
            idr_seconds
        ))
    } else {
        Err(errors.join("; "))
    }
}

fn evaluate_capture(backends: &[CaptureBackendInfo]) -> Result<String, String> {
    let video = backends
        .iter()
        .find(|info| {
            info.kind == CaptureBackendKind::WaylandPortal
                && info.availability == CaptureAvailability::Live
                && info.video
        })
        .or_else(|| {
            backends.iter().find(|info| {
                info.kind == CaptureBackendKind::PipeWire
                    && info.availability == CaptureAvailability::Live
                    && info.video
            })
        });
    let audio = backends.iter().find(|info| {
        info.kind == CaptureBackendKind::Alsa
            && info.availability == CaptureAvailability::Live
            && info.audio
    });
    let mut errors = Vec::new();
    let video_detail = match video {
        Some(info) => format!("{} ({})", info.kind.name(), info.name),
        None => {
            let portal = backends
                .iter()
                .find(|info| info.kind == CaptureBackendKind::WaylandPortal)
                .map(|info| info.reason.as_str())
                .unwrap_or("not registered");
            let pipewire = backends
                .iter()
                .find(|info| info.kind == CaptureBackendKind::PipeWire)
                .map(|info| info.reason.as_str())
                .unwrap_or("not registered");
            errors.push(format!(
                "PipeWire/Wayland portal video capture not ready (portal: {portal}; pipewire: {pipewire})"
            ));
            String::new()
        }
    };
    let audio_detail = match audio {
        Some(info) => format!("{} ({})", info.kind.name(), info.name),
        None => {
            let reason = backends
                .iter()
                .find(|info| info.kind == CaptureBackendKind::Alsa)
                .map(|info| info.reason.as_str())
                .unwrap_or("not registered");
            errors.push(format!("ALSA audio capture not ready ({reason})"));
            String::new()
        }
    };
    if errors.is_empty() {
        Ok(format!(
            "video={video_detail} live; audio={audio_detail} live"
        ))
    } else {
        Err(errors.join("; "))
    }
}

fn credential_detail(platform: PlatformKind, service: &str) -> String {
    format!(
        "platform={} keyring={} key present (value redacted)",
        platform.name(),
        service
    )
}

pub(crate) fn load_platform_credential<S: SecretStore>(
    store: &S,
    platform: PlatformKind,
) -> Result<String, String> {
    let credential_store = PlatformCredentialStore::new(store);
    match credential_store.load(platform) {
        Ok(Some(key)) if !key.trim().is_empty() => Ok(key),
        Ok(Some(_)) => Err(format!(
            "keyring credential for {} is empty",
            platform.name()
        )),
        Ok(None) => Err(format!(
            "no keyring credential for {}; save the stream key before emitting",
            platform.name()
        )),
        Err(error) => Err(format!("keyring unavailable: {error}")),
    }
}

fn validate_platform_request(
    options: &PreflightOptions,
    stream_key: &str,
) -> Result<String, String> {
    let request = ConnectionRequest {
        platform: options.platform,
        ingest_url: options.ingest_url.clone(),
        stream_key: stream_key.to_string(),
        credential_id: options.credential_id.clone(),
        output: PlatformOutput {
            width: options.width,
            height: options.height,
            fps: options.fps,
            video_codec: Codec::Video(VideoCodec::H264),
            audio_codec: Codec::Audio(liucast_codec::AudioCodec::AacLc),
            video_bitrate_kbps: options.video_bitrate_kbps,
            audio_bitrate_bps: options.audio_bitrate_bps,
        },
        allow_synthetic: options.allow_synthetic,
    };
    let registry = PlatformRegistry::new();
    let connector = registry
        .connector(options.platform)
        .ok_or_else(|| "platform connector is not registered".to_string())?;
    let report = connector.validate(&request);
    if report.ok {
        Ok(format!(
            "{} {}x{}@{} CBR {} kbps H.264/AAC, credential_id={}",
            options.platform.descriptor().display_name,
            options.width,
            options.height,
            options.fps,
            options.video_bitrate_kbps,
            options.credential_id
        ))
    } else {
        Err(report.errors.join("; "))
    }
}

trait TlsProbe {
    fn handshake(&self, host: &str, port: u16, timeout: Duration) -> Result<(), String>;
}

struct SystemTlsProbe;

impl TlsProbe for SystemTlsProbe {
    fn handshake(&self, host: &str, port: u16, timeout: Duration) -> Result<(), String> {
        let mut transport = SystemTls::new()
            .connect(host, port, timeout)
            .map_err(|error| format!("TLS 1.3 fail-closed handshake failed: {error}"))?;
        let _ = transport.close_notify();
        Ok(())
    }
}

fn check_tls<P: TlsProbe>(
    probe: &P,
    ingest_url: &str,
    timeout: Duration,
) -> Result<String, String> {
    let url = RtmpUrl::parse(ingest_url, "preflight-key")
        .map_err(|error| format!("invalid ingest URL: {error}"))?;
    if !url.tls {
        return Err(
            "ingest URL must use rtmps://; TLS 1.3 fail-closed validation rejects plain rtmp://"
                .into(),
        );
    }
    probe.handshake(&url.host, url.port, timeout)?;
    Ok(format!(
        "TLS 1.3 fail-closed handshake verified with {}:{} (certificate chain checked)",
        url.host, url.port
    ))
}

#[cfg(target_os = "linux")]
fn check_hardware(options: &PreflightOptions) -> Result<String, String> {
    use liucast_codec::{FrameRate, VideoParameters};
    use liucast_encoder::{
        Availability, EncoderBackend as _, EncoderSettings, RateControl, VaapiBackend,
    };

    let gpus =
        liucast_sys::detect_gpus().map_err(|error| format!("GPU detection failed: {error}"))?;
    if gpus.is_empty() {
        return Err("no GPU detected".into());
    }
    let gpu_text = gpus
        .iter()
        .map(|gpu| {
            format!(
                "{} {:04x}:{:04x} driver={}",
                gpu.vendor,
                gpu.vendor_id,
                gpu.device_id,
                gpu.driver.as_deref().unwrap_or("unknown")
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut video = VideoParameters::new(
        VideoCodec::H264,
        options.width,
        options.height,
        FrameRate::fps(options.fps),
    );
    video.bitrate_kbps = options.video_bitrate_kbps;
    video.max_b_frames = 0;
    let mut settings = EncoderSettings::new(Some(video), None);
    settings.rate_control = RateControl::Cbr {
        bitrate_kbps: options.video_bitrate_kbps,
    };
    settings.keyframe_interval = options.keyframe_interval;
    settings.max_b_frames = 0;
    settings.low_latency = true;
    let backend = VaapiBackend::new();
    let info = backend.info();
    if info.availability != Availability::Live {
        return Err(format!("VA-API encoder is not live: {}", info.reason));
    }
    let report = backend
        .smoke_test(&settings, 3)
        .map_err(|error| format!("VA-API H.264 smoke test failed: {error}"))?;
    let has_type = |nal_type: u8| report.nal_unit_types.contains(&nal_type);
    let needs_p_frame = options.keyframe_interval > 1;
    if report.frames != 3
        || report.packets != 3
        || report.keyframes == 0
        || report.encoded_bytes == 0
        || !(has_type(5) && has_type(7) && has_type(8))
        || (needs_p_frame && !has_type(1))
    {
        return Err(format!(
            "VA-API smoke result is not Verified: frames={} packets={} keyframes={} bytes={} nal_types={:?}",
            report.frames,
            report.packets,
            report.keyframes,
            report.encoded_bytes,
            report.nal_unit_types
        ));
    }
    Ok(format!(
        "gpu=[{gpu_text}]; encoder=vaapi Verified by real 3-frame H.264 smoke ({}x{}@{} CBR {} kbps IDR {} frames, keyframes={}, bytes={}, driver={}, device={})",
        options.width,
        options.height,
        options.fps,
        options.video_bitrate_kbps,
        options.keyframe_interval,
        report.keyframes,
        report.encoded_bytes,
        report.driver,
        report.device.display()
    ))
}

#[cfg(not(target_os = "linux"))]
fn check_hardware(_options: &PreflightOptions) -> Result<String, String> {
    Err("VA-API H.264 Verified encoder is available only on Linux".into())
}

fn check_external_policy(options: &PreflightOptions) -> Result<String, String> {
    if options.allow_synthetic {
        Ok("test-only --allow-synthetic override is enabled; production RAW/synthetic external video remains blocked".into())
    } else {
        Ok("RAW/synthetic video is blocked for external destinations by default; H.264/AAC required".into())
    }
}

pub(crate) fn run(arguments: &[String]) -> Result<(), String> {
    if let [flag, profile, rest @ ..] = arguments {
        if flag == "--profile" {
            match profile.as_str() {
                "widgets" | "assets" => return offline_profile(profile, rest),
                "ingest" => return run_ingest(rest),
                _ => return Err("preflight profile must be ingest, widgets or assets".into()),
            }
        }
    }
    run_ingest(arguments)
}

fn offline_profile(profile: &str, args: &[String]) -> Result<(), String> {
    use std::path::Path;

    match (profile, args) {
        ("assets", [flag, path]) if flag == "--lut" => {
            let lut = liucast_video::lut::read_cube(Path::new(path))
                .map_err(|error| format!("preflight/assets {path}: {error}"))?;
            println!(
                "preflight/assets: ok ({}D LUT, size {})",
                if lut.is_3d() { 3 } else { 1 },
                lut.size()
            );
        }
        ("widgets", [graph_flag, graph, widgets_flag, widgets, rest @ ..])
            if graph_flag == "--graph" && widgets_flag == "--widgets" =>
        {
            let events = match rest {
                [] => None,
                [flag, path] if flag == "--widget-events" => Some(path),
                _ => return Err("expected --widget-events PATH".into()),
            };
            let text = std::fs::read_to_string(graph)
                .map_err(|error| format!("preflight/widgets {graph}: {error}"))?;
            let graph = liucast_graph::Graph::from_lcg(&text).map_err(|error| error.to_string())?;
            let profile = crate::widget_runtime::load_profile(Path::new(widgets), &graph)?;
            let plan = graph
                .compile_with_availability(|_| liucast_graph::NodeAvailability::Live)
                .map_err(|error| error.to_string())?;
            let mut sources = std::collections::BTreeSet::new();
            for output in [4, 6] {
                sources.extend(crate::widget_runtime::widget_sources(
                    &graph, &plan, output,
                )?);
            }
            crate::widget_runtime::validate_shaders(&graph, &plan)?;
            if sources.is_empty() {
                return Err("preflight/widgets: no active widget sources on outputs 4 or 6".into());
            }
            for node in &sources {
                if !profile
                    .definitions()
                    .iter()
                    .any(|definition| definition.node == *node)
                {
                    return Err(format!(
                        "preflight/widgets: missing definition for attached widget {node}"
                    ));
                }
            }
            if let Some(path) = events {
                crate::widget_runtime::load_events(Path::new(path))?;
            }
            println!("preflight/widgets: ok (widget sources {sources:?}; offline)");
        }
        _ => {
            return Err(format!(
                "invalid arguments for preflight profile `{profile}`"
            ))
        }
    }
    Ok(())
}

fn run_ingest(arguments: &[String]) -> Result<(), String> {
    let options = parse_preflight_options(arguments)?;
    let mut checks: Vec<(&'static str, Result<String, String>)> = Vec::new();

    let output_check = validate_output_parameters(&options);
    checks.push(("output", output_check.clone()));

    let store = SystemSecretStore::new(options.keyring_service.clone());
    let credential = load_platform_credential(&store, options.platform);
    liucast_log::info!(
        "app::preflight",
        "platform={} keyring={} ingest={} credential={}",
        options.platform.name(),
        options.keyring_service,
        options.ingest_url,
        liucast_log::secret_presence(credential.as_ref().ok().map(String::as_str))
    );
    let credential_check = credential
        .as_ref()
        .map(|_| credential_detail(options.platform, &options.keyring_service))
        .map_err(Clone::clone);
    checks.push(("credentials", credential_check));

    let platform_check = match &credential {
        Ok(key) => validate_platform_request(&options, key),
        Err(_) => validate_platform_request(&options, "preflight-placeholder"),
    };
    checks.push(("platform", platform_check));

    let capture_registry = CaptureRegistry::platform();
    checks.push(("capture", evaluate_capture(&capture_registry.backends())));

    let hardware_check = if output_check.is_ok() {
        check_hardware(&options)
    } else {
        Err("not verified: invalid resolution/bitrate/IDR".into())
    };
    checks.push(("gpu-encoder", hardware_check));

    let tls_check = check_tls(&SystemTlsProbe, &options.ingest_url, options.timeout);
    checks.push(("tls", tls_check));
    checks.push(("policy", check_external_policy(&options)));

    println!(
        "preflight: platform={} output={}x{}@{} CBR={}kbps IDR={} audio={}bps",
        options.platform.name(),
        options.width,
        options.height,
        options.fps,
        options.video_bitrate_kbps,
        options.keyframe_interval,
        options.audio_bitrate_bps
    );
    let mut failed = 0;
    for (name, result) in &checks {
        match result {
            Ok(detail) => {
                liucast_log::info!("app::preflight", "check {name}: ok ({detail})");
                println!("preflight/{name}: ok — {detail}")
            }
            Err(detail) => {
                liucast_log::warn!("app::preflight", "check {name}: error ({detail})");
                failed += 1;
                println!("preflight/{name}: error — {detail}");
            }
        }
    }
    if failed > 0 {
        liucast_log::error!("app::preflight", "preflight failed ({failed} check(s))");
        return Err(format!("preflight failed ({failed} check(s))"));
    }
    liucast_log::info!("app::preflight", "preflight ok");
    println!("preflight: ok");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_secrets::MemorySecretStore;
    use std::cell::RefCell;

    #[test]
    fn offline_profiles_verify_graph_feed_and_lut_without_devices() {
        let dir = crate::temporary_output().with_extension("preflight");
        std::fs::create_dir(&dir).unwrap();
        let graph = dir.join("graph.lcg");
        let profile = dir.join("profile.json");
        let events = dir.join("events.json");
        let lut = dir.join("test.cube");
        let result = (|| -> Result<(), String> {
            let write = |path: &std::path::Path, text: &str| {
                std::fs::write(path, text).map_err(|e| e.to_string())
            };
            write(
                &graph,
                &liucast_graph::Graph::preset_local_mkv_1min()
                    .to_lcg()
                    .unwrap(),
            )?;
            write(
                &profile,
                r##"{"schema_version":1,"theme":{"foreground":"#ffffff","background":"#101010","accent":"#2200ff"},"nodes":[{"node":5,"kind":"label","x":0,"y":0,"width":90}]}"##,
            )?;
            write(
                &events,
                r#"{"schema_version":1,"events":[{"sequence":1,"kind":"label","node":5,"text":"Live"}]}"#,
            )?;
            write(&lut, "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n")?;
            let path = |path: &std::path::Path| path.to_string_lossy().into_owned();
            let widgets = [
                "--profile".into(),
                "widgets".into(),
                "--graph".into(),
                path(&graph),
                "--widgets".into(),
                path(&profile),
                "--widget-events".into(),
                path(&events),
            ];
            let assets = [
                "--profile".into(),
                "assets".into(),
                "--lut".into(),
                path(&lut),
            ];
            run(&widgets)?;
            run(&assets)?;
            for (file, args) in [
                (&events, widgets.as_slice()),
                (&profile, widgets.as_slice()),
                (&lut, assets.as_slice()),
            ] {
                write(file, "corrupt")?;
                match run(args) {
                    Err(error) if error.contains(&path(file)) => {}
                    other => {
                        return Err(format!(
                            "expected failure for {}: {other:?}",
                            file.display()
                        ))
                    }
                }
            }
            Ok(())
        })();
        for path in [&graph, &profile, &events, &lut] {
            if path.exists() {
                std::fs::remove_file(path).unwrap();
            }
        }
        std::fs::remove_dir(&dir).unwrap();
        result.unwrap();
    }

    fn ready_info(
        kind: CaptureBackendKind,
        availability: CaptureAvailability,
    ) -> CaptureBackendInfo {
        CaptureBackendInfo {
            kind,
            name: format!("test-{}", kind.name()),
            video: matches!(
                kind,
                CaptureBackendKind::WaylandPortal
                    | CaptureBackendKind::PipeWire
                    | CaptureBackendKind::DrmKms
            ),
            audio: kind == CaptureBackendKind::Alsa,
            availability,
            reason: "test backend".into(),
        }
    }

    #[test]
    fn parser_defaults_and_vertical_overrides() {
        let options = parse_preflight_options(&["--platform".into(), "twitch".into()]).unwrap();
        assert_eq!(options.platform, PlatformKind::Twitch);
        assert_eq!(
            (options.width, options.height, options.fps),
            (1920, 1080, 60)
        );
        assert_eq!(options.video_bitrate_kbps, 6_000);
        assert_eq!(options.keyframe_interval, 120);
        assert_eq!(options.keyring_service, DEFAULT_KEYRING_SERVICE);
        assert!(!options.allow_synthetic);

        let options = parse_preflight_options(&[
            "--platform".into(),
            "twitch".into(),
            "--vertical".into(),
            "--ingest".into(),
            "rtmps://ingest.example.com/live".into(),
            "--keyframe-interval".into(),
            "45".into(),
            "--allow-synthetic".into(),
        ])
        .unwrap();
        assert_eq!(
            (options.width, options.height, options.fps),
            (1080, 1920, 30)
        );
        assert_eq!(options.video_bitrate_kbps, 4_500);
        assert_eq!(options.keyframe_interval, 45);
        assert!(options.allow_synthetic);
        assert!(parse_preflight_options(&[]).is_err());
        assert!(parse_preflight_options(&["--platform".into(), "tiktok".into()]).is_err());
        assert!(parse_preflight_options(&[
            "--platform".into(),
            "twitch".into(),
            "--timeout-ms".into(),
            "0".into()
        ])
        .is_err());
    }

    #[test]
    fn output_parameter_validation_rejects_invalid_resolution_bitrate_and_idr() {
        let base = parse_preflight_options(&["--platform".into(), "twitch".into()]).unwrap();
        assert!(validate_output_parameters(&base).is_ok());

        let mut bad = base.clone();
        bad.width = 1921;
        assert!(validate_output_parameters(&bad)
            .unwrap_err()
            .contains("width"));
        let mut bad = base.clone();
        bad.video_bitrate_kbps = 0;
        assert!(validate_output_parameters(&bad)
            .unwrap_err()
            .contains("video bitrate"));
        let mut bad = base.clone();
        bad.keyframe_interval = 1_000;
        assert!(validate_output_parameters(&bad)
            .unwrap_err()
            .contains("keyframe interval"));
        let mut bad = base;
        bad.audio_bitrate_bps = 1_000;
        assert!(validate_output_parameters(&bad)
            .unwrap_err()
            .contains("audio bitrate"));
    }

    #[test]
    fn capture_validation_requires_pipewire_video_and_alsa_audio() {
        let ready = vec![
            ready_info(CaptureBackendKind::WaylandPortal, CaptureAvailability::Live),
            ready_info(CaptureBackendKind::PipeWire, CaptureAvailability::Live),
            ready_info(CaptureBackendKind::Alsa, CaptureAvailability::Live),
        ];
        let detail = evaluate_capture(&ready).unwrap();
        assert!(detail.contains("wayland-portal"));
        assert!(detail.contains("alsa"));

        let pipewire_only = vec![
            ready_info(CaptureBackendKind::PipeWire, CaptureAvailability::Live),
            ready_info(CaptureBackendKind::Alsa, CaptureAvailability::Live),
        ];
        assert!(evaluate_capture(&pipewire_only)
            .unwrap()
            .contains("pipewire"));

        let no_audio = vec![ready_info(
            CaptureBackendKind::WaylandPortal,
            CaptureAvailability::Live,
        )];
        let error = evaluate_capture(&no_audio).unwrap_err();
        assert!(error.contains("ALSA"));

        let no_video = vec![ready_info(
            CaptureBackendKind::Alsa,
            CaptureAvailability::Live,
        )];
        let error = evaluate_capture(&no_video).unwrap_err();
        assert!(error.contains("PipeWire"));
    }

    #[test]
    fn credentials_come_from_secret_store_without_leaking_value() {
        let store = MemorySecretStore::default();
        assert!(load_platform_credential(&store, PlatformKind::Twitch).is_err());
        let credential_store = PlatformCredentialStore::new(&store);
        credential_store
            .save(PlatformKind::Twitch, "super-secret-stream-key")
            .unwrap();
        let key = load_platform_credential(&store, PlatformKind::Twitch).unwrap();
        assert_eq!(key, "super-secret-stream-key");
        let detail = credential_detail(PlatformKind::Twitch, DEFAULT_KEYRING_SERVICE);
        assert!(detail.contains("redacted"));
        assert!(!detail.contains("super-secret-stream-key"));
    }

    struct FakeTls {
        result: Result<(), String>,
        calls: RefCell<Vec<(String, u16, Duration)>>,
    }

    impl TlsProbe for FakeTls {
        fn handshake(&self, host: &str, port: u16, timeout: Duration) -> Result<(), String> {
            self.calls
                .borrow_mut()
                .push((host.to_string(), port, timeout));
            self.result.clone()
        }
    }

    #[test]
    fn tls_check_is_fail_closed_and_uses_rtmps_endpoint() {
        let probe = FakeTls {
            result: Ok(()),
            calls: RefCell::new(Vec::new()),
        };
        let detail = check_tls(
            &probe,
            "rtmps://ingest.example.com:4434/live",
            Duration::from_millis(250),
        )
        .unwrap();
        assert!(detail.contains("TLS 1.3"));
        assert!(detail.contains("ingest.example.com:4434"));
        let calls = probe.calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "ingest.example.com");
        assert_eq!(calls[0].1, 4434);
        assert_eq!(calls[0].2, Duration::from_millis(250));
        drop(calls);

        assert!(check_tls(
            &probe,
            "rtmp://ingest.example.com/live",
            Duration::from_secs(1)
        )
        .unwrap_err()
        .contains("rtmps://"));
        assert_eq!(probe.calls.borrow().len(), 1);

        let failing = FakeTls {
            result: Err("certificate chain rejected".into()),
            calls: RefCell::new(Vec::new()),
        };
        assert!(check_tls(
            &failing,
            "rtmps://ingest.example.com/live",
            Duration::from_secs(1)
        )
        .unwrap_err()
        .contains("certificate chain rejected"));
    }

    #[test]
    fn external_policy_reports_test_override() {
        let options = parse_preflight_options(&["--platform".into(), "twitch".into()]).unwrap();
        assert!(check_external_policy(&options)
            .unwrap()
            .contains("blocked for external"));
        let options = parse_preflight_options(&[
            "--platform".into(),
            "twitch".into(),
            "--allow-synthetic".into(),
        ])
        .unwrap();
        assert!(check_external_policy(&options)
            .unwrap()
            .contains("test-only"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn real_preflight_host_checks() {
        let options = parse_preflight_options(&[
            "--platform".into(),
            "twitch".into(),
            "--ingest".into(),
            "rtmps://id.twitch.tv:443/app".into(),
            "--width".into(),
            "1280".into(),
            "--height".into(),
            "720".into(),
            "--fps".into(),
            "30".into(),
            "--bitrate".into(),
            "2500".into(),
            "--keyframe-interval".into(),
            "30".into(),
        ])
        .unwrap();
        validate_output_parameters(&options).unwrap();
        let store = MemorySecretStore::default();
        PlatformCredentialStore::new(&store)
            .save(PlatformKind::Twitch, "test-key")
            .unwrap();
        let key = load_platform_credential(&store, options.platform).unwrap();
        validate_platform_request(&options, &key).unwrap();
        let capture = evaluate_capture(&CaptureRegistry::platform().backends()).unwrap();
        let hardware = check_hardware(&options).unwrap();
        let tls = check_tls(&SystemTlsProbe, &options.ingest_url, options.timeout).unwrap();
        println!("capture: {capture}");
        println!("hardware: {hardware}");
        println!("tls: {tls}");
    }
}
