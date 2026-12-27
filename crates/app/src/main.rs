use std::env;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use liucast_auth::{OAuthClient, OAuthProvider, OAuthTokenStore, PkcePair, SystemOAuthClient};
use liucast_capture::{
    AudioCaptureSettings, CaptureBackendKind, CaptureRegistry, VideoCaptureSettings,
};
use liucast_codec::{
    AudioCodec, AudioParameters, Codec, CodecConfig, FrameRate, VideoCodec, VideoParameters,
};
use liucast_container::TrackSpec;
use liucast_control::{StudioController, StudioProfile};
use liucast_encoder::{EncoderBackendKind, EncoderRegistry, EncoderSettings};
use liucast_hw_probe::{probe as probe_hardware, GpuId, HardwareProfile, ProbeOptions};
use liucast_media::{
    EncodedRecordingConfig, PacketRecorder, Recorder, RecordingConfig, RecordingContainer,
    RecordingSource,
};
use liucast_mkv::parse_mkv;
use liucast_platform::{
    ApiAccess, ConnectionRequest, PlatformKind, PlatformOutput, PlatformRegistry,
};
use liucast_replay::{PacketRingBuffer, ReplayConfig};
use liucast_secrets::SystemSecretStore;
use liucast_ui::{NativeBackend, NativeBackendKind, UiBackend, UiEvent, UiSnapshot};
use liucast_ui_core::{UiCore, UiCoreCommand, UiCoreEvent};
use liucast_widget::{
    Anchor, CanvasSpec, EventSource, EventTopic, MockConnector, NormalizedRect, Widget,
    WidgetCanvas, WidgetConfig, WidgetKind, WidgetLayout, WidgetPlacement,
};

mod preflight;
#[cfg(target_os = "linux")]
mod record_live;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    match run(env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("liucast: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(arguments: Vec<String>) -> Result<(), String> {
    match arguments.as_slice() {
        [] => {
            print_help();
            Ok(())
        }
        [command] if command == "--help" || command == "-h" || command == "help" => {
            print_help();
            Ok(())
        }
        [command] if command == "--version" || command == "-V" || command == "version" => {
            println!("liucast {VERSION}");
            Ok(())
        }
        [command] if command == "probe" => probe(),
        [command] if command == "codecs" => list_codecs(),
        [command] if command == "encoders" => list_encoders(),
        [command] if command == "capture" => list_capture(),
        [command] if command == "transports" => list_transports(),
        [command, rest @ ..] if command == "hw-probe" => hw_probe(rest),
        [command] if command == "platforms" => list_platforms(),
        [command, rest @ ..] if command == "platform" => platform_command(rest),
        [command, rest @ ..] if command == "preflight" => preflight::run(rest),
        [command, rest @ ..] if command == "widget" => widget_command(rest),
        [command, rest @ ..] if command == "replay" => replay_command(rest),
        [command] if command == "self-test" => self_test(None),
        [command, option, path] if command == "self-test" && option == "--output" => {
            self_test(Some(PathBuf::from(path)))
        }
        [command, rest @ ..] if command == "record" => record(rest),
        #[cfg(target_os = "linux")]
        [command, rest @ ..] if command == "record-live" => record_live::run(rest),
        #[cfg(not(target_os = "linux"))]
        [command, rest @ ..] if command == "record-live" => {
            let _ = rest;
            Err("record-live is available only on Linux".into())
        }
        [command, rest @ ..] if command == "vaapi-smoke" => vaapi_smoke(rest),
        [command, rest @ ..] if command == "auth-url" => auth_url(rest),
        [command, rest @ ..] if command == "auth-token" => auth_token(rest),
        [command, rest @ ..] if command == "ui" => ui_command(rest),
        [unknown, ..] => Err(format!("unknown command `{unknown}`; run `liucast --help`")),
    }
}

fn print_help() {
    println!(
        "LiuCast {VERSION} — portable Blood/Rust media architecture\n\
\n\
Usage:\n\
  liucast probe                 Inspect target, GPU, Blood and capabilities\n\
  liucast codecs                List codecs, profiles and generated headers\n\
  liucast encoders              List encoder backends and live/detected state\n\
  liucast capture               List capture backends and live/detected state\n\
  liucast transports            List RTMP/RTMPS/SRT/WHIP availability\n\
  liucast hw-probe [--refresh] [--json] [--apply]\n\
  liucast hw-probe [--cache PATH] [--select-composition PCI]\n\
                                 [--select-encoder PCI]\n\
                                 Probe GPUs, cache profile and recommend outputs\n\
  liucast platforms             List platform connectors and API requirements\n\
  liucast platform validate --platform P --stream-key KEY [--ingest URL]\n\
                                 [--vertical] [--credential-id ID]\n\
                                 [--allow-synthetic] (test-only RAW override)\n\
  liucast platform plan ...     Build an output config without connecting\n\
  liucast preflight --platform P [--ingest rtmps://...]\n\
                                 Validate VA-API Verified encoder, PipeWire/ALSA,\n\
                                 resolution/bitrate/IDR, TLS 1.3 handshake and\n\
                                 keyring credentials before emitting\n\
  liucast widget layout --output PATH\n\
  liucast widget mock [--layout PATH]\n\
  liucast widget snap --layout PATH --widget ID --canvas ID --x X --y Y\n\
                                 Manage/mock widget layouts and drag snapping\n\
  liucast replay test --output PATH\n\
                                 Export a keyframe-aligned replay clip\n\
  liucast self-test [--output P]\n\
                                 Write and parse a synthetic MKV\n\
  liucast record --synthetic [options]\n\
                                 Run the synthetic capture/encoder/muxer path\n\
  liucast record-live [options] Real 10s Linux recording: portal/PipeWire video,\n\
                                 ALSA audio, VA-API H.264 + PCM, MKV + stream stats\n\
  liucast vaapi-smoke [options]  Encode 60-120 real H.264 frames to MKV on VA-API\n\
  liucast auth-url --provider P --client-id ID [--redirect-uri URI] [--scope S]\n\
                                 Build an OAuth PKCE authorization URL\n\
  liucast auth-token --provider P --client-id ID\n\
                                 (--code CODE --verifier V | --refresh-token R)\n\
                                 Exchange tokens over verified TLS into keyring\n\
  liucast ui [--headless] [--mock]\n\
                                 Open the native X11/Win32 studio UI (drag/resize widgets,
                                 F1 saves layout, F5/GRABAR records a real MKV);\n\
  liucast --version             Print version\n\
  liucast --help                Print this help\n\
\n\
Record options:\n\
  --output PATH                 Output file (default: temporary)\n\
  --container mkv|flv|fmp4      Container (default: mkv)\n\
  --video-codec raw|h264|h265|av1|vp9\n\
  --audio-codec pcm|aac-lc|opus|flac\n\
  --encoder auto|software|vaapi|vulkan|v4l2|nvenc|amf|qsv|media-foundation|dxgi\n\
  --width N --height N --fps N  Video format (default: 64x36 at 10 fps)\n\
  --sample-rate N --channels N  Audio format (default: 48000 Hz, stereo)\n\
  --bitrate N                   Video bitrate in kbps (default 1000)\n\
  --duration-ms N               Synthetic duration (default 1000)\n\
\n\
Record-live options (Linux):\n\
  --output PATH                 Output MKV (default: temporary)\n\
  --duration-ms N               Record duration (default: 10000)\n\
  --fps N                       Video frame rate (default: 30)\n\
  --bitrate N                   Video CBR kbps (default: 6000)\n\
  --keyframe-interval N         IDR interval in frames (default: 30)\n\
  --video-source auto|portal|pipewire|drm\n\
  --pipewire-target NODE        PipeWire node id/name for --video-source pipewire\n\
  --audio-device NAME           ALSA PCM name (default: default)\n\
  --sample-rate N --channels N  Audio format (default: 48000 Hz, 2 channels)\n\
  --width N --height N          Force target dimensions (default: native portal size)\n\
  --device PATH                 VA-API DRM render node (default: auto-detect)\n\
  --queue-capacity N            liucast-stream queue capacity (default: 2048)\n\
\n\
Preflight options:\n\
  --platform P                  twitch|youtube|tiktok|rtmp|rtmps\n\
  --ingest URL                  rtmps:// ingest URL (required for TLS 1.3 check)\n\
  --width N --height N --fps N  Output video parameters\n\
  --bitrate N --audio-bitrate N Video/audio bitrates\n\
  --keyframe-interval N         IDR interval in frames (max 10 s)\n\
  --credential-id ID            Output credential id (metadata only)\n\
  --keyring-service NAME        Keyring service (default: org.liucast.LiuCast)\n\
  --timeout-ms N                TLS/network timeout (default: 5000)\n\
  --allow-synthetic             Test-only override; production blocks RAW/synthetic\n\
\n\
VA-API smoke options:\n\
  --output PATH                 Output MKV (default: temporary)\n\
  --frames N                    Real frames to encode, 60..=120 (default: 60)\n\
  --width N --height N          Video dimensions (default: 1280x720)\n\
  --fps 30|60                   Frame rate (default: 30)\n\
  --bitrate N                   CBR bitrate in kbps (default: 2500)\n\
  --keyframe-interval N         IDR interval in frames (default: 30)\n\
  --device PATH                 DRM render node (default: auto-detect)\n\
\n\
Without a live native encoder, compressed recording fails explicitly; it is\
never replaced by a fake compressed stream. RAW/PCM is the live reference path.\n"
    );
}

fn probe() -> Result<(), String> {
    let target = liucast_sys::target_info();
    println!(
        "target: {} ({}/{})",
        target.triple(),
        target.os.as_str(),
        target.arch.as_str()
    );

    match liucast_sys::detect_gpus() {
        Ok(gpus) if gpus.is_empty() => println!("gpu: none detected"),
        Ok(gpus) => {
            for gpu in gpus {
                println!(
                    "gpu: {} {:04x}:{:04x} driver={}",
                    gpu.vendor,
                    gpu.vendor_id,
                    gpu.device_id,
                    gpu.driver.as_deref().unwrap_or("unknown")
                );
            }
        }
        Err(error) => println!("gpu: unavailable ({error})"),
    }

    match liucast_blood::roundtrip(b"liucast") {
        Ok(response) => println!(
            "blood: round-trip ok ({})",
            String::from_utf8_lossy(&response)
        ),
        Err(error) => println!("blood: unavailable ({error})"),
    }
    println!("capture: synthetic is live; native backends are probed by `liucast capture`");
    println!("encoder: raw/PCM is live; compressed backends are probed by `liucast encoders`");
    println!("transport: RTMP is live; RTMPS/SRT/WHIP states are shown by `liucast transports`");
    Ok(())
}

fn list_codecs() -> Result<(), String> {
    for codec in [
        VideoCodec::H264,
        VideoCodec::H265,
        VideoCodec::Av1,
        VideoCodec::Vp9,
        VideoCodec::RawRgba,
    ] {
        let parameters = VideoParameters::new(codec, 1920, 1080, FrameRate::fps(60));
        match CodecConfig::video(parameters) {
            Ok(config) => println!(
                "video/{}: profile={} private={} header={} codec={}",
                codec_name(Codec::Video(codec)),
                config.video.as_ref().unwrap().profile.name(),
                config.codec_private.len(),
                config.bitstream_header.len(),
                config.codec_string()
            ),
            Err(error) => println!("video/{}: error ({error})", codec_name(Codec::Video(codec))),
        }
    }
    for codec in [
        AudioCodec::AacLc,
        AudioCodec::Opus,
        AudioCodec::Flac,
        AudioCodec::PcmS16Le,
    ] {
        let parameters = AudioParameters::new(codec, 48_000, 2);
        match CodecConfig::audio(parameters) {
            Ok(config) => println!(
                "audio/{}: private={} header={} codec={}",
                codec_name(Codec::Audio(codec)),
                config.codec_private.len(),
                config.bitstream_header.len(),
                config.codec_string()
            ),
            Err(error) => println!("audio/{}: error ({error})", codec_name(Codec::Audio(codec))),
        }
    }
    Ok(())
}

fn list_encoders() -> Result<(), String> {
    for info in EncoderRegistry::platform().backends() {
        println!(
            "encoder/{}: {:?} hardware={} codecs={} — {}",
            info.kind.name(),
            info.availability,
            info.hardware,
            info.supported_codecs
                .iter()
                .map(|codec| codec.name())
                .collect::<Vec<_>>()
                .join("+"),
            info.reason
        );
    }
    Ok(())
}

fn list_capture() -> Result<(), String> {
    for info in CaptureRegistry::platform().backends() {
        println!(
            "capture/{}: {:?} video={} audio={} — {}",
            info.kind.name(),
            info.availability,
            info.video,
            info.audio,
            info.reason
        );
    }
    Ok(())
}

fn list_transports() -> Result<(), String> {
    for status in liucast_transport::protocol_statuses() {
        println!(
            "transport/{:?}: {:?} — {}",
            status.protocol, status.availability, status.reason
        );
    }
    Ok(())
}

fn hw_probe(arguments: &[String]) -> Result<(), String> {
    let mut options = ProbeOptions::default();
    let mut json = false;
    let mut apply = false;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--refresh" => options.refresh = true,
            "--json" => json = true,
            "--apply" => apply = true,
            "--no-cache" => options.cache_path = None,
            "--cache" => {
                index += 1;
                options.cache_path = Some(PathBuf::from(
                    arguments
                        .get(index)
                        .ok_or_else(|| "missing --cache value".to_string())?,
                ));
            }
            "--select-composition" => {
                index += 1;
                options.selection.composition_pci = Some(
                    arguments
                        .get(index)
                        .ok_or_else(|| "missing --select-composition value".to_string())?
                        .clone(),
                );
            }
            "--select-encoder" => {
                index += 1;
                options.selection.encoder_pci = Some(
                    arguments
                        .get(index)
                        .ok_or_else(|| "missing --select-encoder value".to_string())?
                        .clone(),
                );
            }
            other => return Err(format!("unknown hw-probe option `{other}`")),
        }
        index += 1;
    }
    let profile = probe_hardware(&options).map_err(|error| error.to_string())?;
    if json {
        println!(
            "{}",
            profile
                .to_json_string()
                .map_err(|error| error.to_string())?
        );
    } else {
        print_hardware_profile(&profile);
    }
    if apply {
        let mut controller = StudioController::new(StudioProfile::new("hw-probe"));
        let count = controller
            .apply_hardware_recommendation(&profile.recommendation, true)
            .map_err(|error| error.to_string())?;
        println!("applied profiles: {count}");
        for output in &controller.profile().outputs {
            println!(
                "  output {}: {}x{}@{} {} + {} {} kbps",
                output.id,
                output.canvas.width,
                output.canvas.height,
                output.canvas.fps,
                output.video_codec.name(),
                output.audio_codec.name(),
                output.video_bitrate_kbps
            );
        }
    }
    Ok(())
}

fn print_hardware_profile(profile: &HardwareProfile) {
    println!(
        "hw-profile: {} (cache: {} — {})",
        profile.probe_id,
        profile.cache.state.as_str(),
        profile.cache.reason
    );
    for gpu in &profile.gpus {
        println!(
            "gpu {}: {} integrated={:?} vram={:?} backends={}",
            gpu.id,
            gpu.name,
            gpu.integrated,
            gpu.vram_total_bytes,
            gpu.backends
                .iter()
                .map(|backend| format!("{:?}/{:?}", backend.kind, backend.state))
                .collect::<Vec<_>>()
                .join(",")
        );
        if let Some(link) = &gpu.pci_link {
            println!(
                "  pcie: current={:?}x{:?} max={:?}x{:?} estimate={:?} Gbps ({:?})",
                link.current_speed_gt_s,
                link.current_width,
                link.max_speed_gt_s,
                link.max_width,
                link.estimated_bandwidth_gbps,
                link.confidence
            );
        }
    }
    println!(
        "recommendation: composition={:?} encoder={:?} backend={:?}",
        profile
            .recommendation
            .composition_gpu
            .as_ref()
            .map(GpuId::to_string),
        profile
            .recommendation
            .encoder_gpu
            .as_ref()
            .map(GpuId::to_string),
        profile.recommendation.encoder_backend
    );
    for output in &profile.recommendation.profiles {
        println!(
            "  profile {}: {}x{}@{} {} + {} video={} kbps audio={} kbps [{:?}]",
            output.id,
            output.width,
            output.height,
            output.fps,
            output.video_codec.name(),
            output.audio_codec.name(),
            output.video_bitrate_kbps,
            output.audio_bitrate_bps,
            output.validation
        );
    }
    for warning in &profile.recommendation.warnings {
        println!("warning: {warning}");
    }
}

fn list_platforms() -> Result<(), String> {
    for descriptor in PlatformRegistry::new().descriptors() {
        println!(
            "platform/{}: {} api={:?} oauth={:?} rtmps={} — {}",
            descriptor.kind.name(),
            descriptor.display_name,
            descriptor.api_access,
            descriptor.oauth_provider,
            descriptor.supports_rtmps,
            descriptor.notes
        );
    }
    Ok(())
}

fn platform_command(arguments: &[String]) -> Result<(), String> {
    let action = arguments.first().map(String::as_str).unwrap_or("list");
    if action == "list" {
        return list_platforms();
    }
    if action != "validate" && action != "plan" {
        return Err("platform command must be list, validate or plan".into());
    }
    let mut platform = None;
    let mut ingest = None;
    let mut stream_key = None;
    let mut credential_id = None;
    let mut vertical = false;
    let mut allow_synthetic = false;
    let mut index = 1;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--platform" => {
                index += 1;
                platform = Some(
                    arguments
                        .get(index)
                        .ok_or_else(|| "missing --platform value".to_string())?,
                );
            }
            "--ingest" => {
                index += 1;
                ingest = Some(
                    arguments
                        .get(index)
                        .ok_or_else(|| "missing --ingest value".to_string())?
                        .clone(),
                );
            }
            "--stream-key" => {
                index += 1;
                stream_key = Some(
                    arguments
                        .get(index)
                        .ok_or_else(|| "missing --stream-key value".to_string())?
                        .clone(),
                );
            }
            "--credential-id" => {
                index += 1;
                credential_id = Some(
                    arguments
                        .get(index)
                        .ok_or_else(|| "missing --credential-id value".to_string())?
                        .clone(),
                );
            }
            "--vertical" => vertical = true,
            "--allow-synthetic" => allow_synthetic = true,
            other => return Err(format!("unknown platform option `{other}`")),
        }
        index += 1;
    }
    let platform = match platform.map(String::as_str) {
        Some("twitch") => PlatformKind::Twitch,
        Some("youtube") => PlatformKind::YouTube,
        Some("tiktok") => PlatformKind::TikTok,
        Some("rtmp") => PlatformKind::Rtmp,
        Some("rtmps") => PlatformKind::Rtmps,
        _ => return Err("--platform must be twitch, youtube, tiktok, rtmp or rtmps".into()),
    };
    let descriptor = platform.descriptor();
    let ingest_url = ingest.unwrap_or_else(|| descriptor.default_ingest_url.to_string());
    let stream_key = stream_key.ok_or_else(|| "--stream-key is required".to_string())?;
    let request = ConnectionRequest {
        platform,
        ingest_url,
        stream_key,
        credential_id: credential_id.unwrap_or_else(|| format!("{}-main", platform.name())),
        output: if vertical {
            PlatformOutput::tiktok_vertical_1080x1920_30()
        } else {
            PlatformOutput::twitch_youtube_1080p60()
        },
        allow_synthetic,
    };
    let registry = PlatformRegistry::new();
    let connector = registry
        .connector(platform)
        .ok_or_else(|| "platform connector is not registered".to_string())?;
    let report = connector.validate(&request);
    for warning in &report.warnings {
        println!("warning: {warning}");
    }
    for action in &report.required_actions {
        println!("action: {action}");
    }
    for error in &report.errors {
        println!("error: {error}");
    }
    if !report.ok {
        return Err("platform validation failed".into());
    }
    if action == "plan" {
        let plan = connector
            .build_plan(&request)
            .map_err(|error| error.to_string())?;
        println!(
            "plan: {} {:?} {}x{}@{} video={} audio={} destination={} allow_synthetic={}",
            plan.descriptor.display_name,
            plan.transport,
            plan.output.canvas.width,
            plan.output.canvas.height,
            plan.output.canvas.fps,
            plan.output.video_codec.name(),
            plan.output.audio_codec.name(),
            plan.output.destination,
            plan.output.allow_synthetic
        );
    } else {
        println!("validation: ok");
    }
    if descriptor.api_access == ApiAccess::RequiresApproval {
        println!("note: platform access requires approval; no live API is assumed");
    }
    Ok(())
}

fn auth_url(arguments: &[String]) -> Result<(), String> {
    let mut provider = None;
    let mut client_id = None;
    let mut redirect_uri = "http://127.0.0.1:53682/callback".to_string();
    let mut scopes = Vec::new();
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--provider" => {
                index += 1;
                provider = Some(
                    arguments
                        .get(index)
                        .ok_or_else(|| "missing --provider value".to_string())?,
                );
            }
            "--client-id" => {
                index += 1;
                client_id = Some(
                    arguments
                        .get(index)
                        .ok_or_else(|| "missing --client-id value".to_string())?,
                );
            }
            "--redirect-uri" => {
                index += 1;
                redirect_uri = arguments
                    .get(index)
                    .ok_or_else(|| "missing --redirect-uri value".to_string())?
                    .clone();
            }
            "--scope" => {
                index += 1;
                scopes.push(
                    arguments
                        .get(index)
                        .ok_or_else(|| "missing --scope value".to_string())?
                        .clone(),
                );
            }
            other => return Err(format!("unknown auth-url option `{other}`")),
        }
        index += 1;
    }
    let provider = match provider.map(String::as_str) {
        Some("twitch") => OAuthProvider::Twitch,
        Some("youtube") => OAuthProvider::YouTube,
        Some("tiktok") => OAuthProvider::TikTok,
        _ => return Err("--provider must be twitch, youtube or tiktok".into()),
    };
    let client_id = client_id.ok_or_else(|| "--client-id is required".to_string())?;
    let pkce = PkcePair::generate().map_err(|error| error.to_string())?;
    let state = liucast_auth::generate_state().map_err(|error| error.to_string())?;
    let config = provider.config(client_id, redirect_uri, scopes);
    let client = OAuthClient::new(liucast_net::MemoryTransport::default(), config);
    let url = client
        .authorization_url(&state, &pkce.challenge)
        .map_err(|error| error.to_string())?;
    if provider.requires_approved_live_scope() {
        println!(
            "note: TikTok live API/scopes require approved access; availability is not assumed."
        );
    }
    println!("{url}");
    Ok(())
}

fn auth_token(arguments: &[String]) -> Result<(), String> {
    enum Grant {
        Code { code: String, verifier: String },
        Refresh { refresh_token: String },
    }
    let mut provider = None;
    let mut client_id = None;
    let mut redirect_uri = "http://127.0.0.1:53682/callback".to_string();
    let mut scopes = Vec::new();
    let mut code = None;
    let mut verifier = None;
    let mut refresh_token = None;
    let mut timeout_ms = 30_000_u64;
    let mut index = 0;
    while index < arguments.len() {
        let option = arguments[index].as_str();
        let value = arguments
            .get(index + 1)
            .ok_or_else(|| format!("missing {option} value"))?;
        match option {
            "--provider" => provider = Some(value.as_str()),
            "--client-id" => client_id = Some(value.clone()),
            "--redirect-uri" => redirect_uri = value.clone(),
            "--scope" => scopes.push(value.clone()),
            "--code" => code = Some(value.clone()),
            "--verifier" => verifier = Some(value.clone()),
            "--refresh-token" => refresh_token = Some(value.clone()),
            "--timeout-ms" => timeout_ms = parse_number(value, "--timeout-ms")?,
            other => return Err(format!("unknown auth-token option `{other}`")),
        }
        index += 2;
    }
    let provider = match provider {
        Some("twitch") => OAuthProvider::Twitch,
        Some("youtube") => OAuthProvider::YouTube,
        Some("tiktok") => OAuthProvider::TikTok,
        _ => return Err("--provider must be twitch, youtube or tiktok".into()),
    };
    let client_id = client_id.ok_or_else(|| "--client-id is required".to_string())?;
    if timeout_ms == 0 || timeout_ms > 300_000 {
        return Err("--timeout-ms must be within 1..=300000".into());
    }
    let grant = match (code, verifier, refresh_token) {
        (Some(code), Some(verifier), None) => Grant::Code { code, verifier },
        (None, None, Some(refresh_token)) => Grant::Refresh { refresh_token },
        _ => {
            return Err(
                "provide exactly one grant: --code with --verifier, or --refresh-token".into(),
            )
        }
    };
    let config = provider.config(client_id, redirect_uri, scopes);
    let client = SystemOAuthClient::new(config, Duration::from_millis(timeout_ms))
        .map_err(|error| error.to_string())?;
    let tokens = match grant {
        Grant::Code { code, verifier } => client
            .exchange_code(&code, &verifier)
            .map_err(|error| error.to_string())?,
        Grant::Refresh { refresh_token } => client
            .refresh(&refresh_token)
            .map_err(|error| error.to_string())?,
    };
    let store = OAuthTokenStore::new(
        SystemSecretStore::new(format!("org.liucast.oauth.{}", provider.name())),
        provider,
    );
    store.save(&tokens).map_err(|error| error.to_string())?;
    if provider.requires_approved_live_scope() {
        println!("note: TikTok live access requires approved scopes.");
    }
    println!(
        "auth-token: ok provider={} token_type={} expires_in={:?} refresh={} stored=keyring",
        provider.name(),
        tokens.token_type,
        tokens.expires_in,
        tokens.refresh_token.is_some()
    );
    Ok(())
}

fn demo_canvases() -> Vec<CanvasSpec> {
    vec![
        CanvasSpec::landscape_1080p(1),
        CanvasSpec::portrait_1080x1920(2),
    ]
}

fn demo_layout() -> WidgetLayout {
    let mut layout = WidgetLayout::new();
    let mut chat = Widget::new(
        1,
        WidgetKind::Chat,
        EventSource::new(0, EventTopic::Chat),
        vec![
            WidgetPlacement::new(1, NormalizedRect::new(0.03, 0.05, 0.28, 0.55).unwrap()),
            WidgetPlacement::new(2, NormalizedRect::new(0.05, 0.58, 0.9, 0.32).unwrap()),
        ],
    );
    chat.config = WidgetConfig {
        title: "Chat".into(),
        ..WidgetConfig::default()
    };
    layout.add(chat).unwrap();

    let mut alert = Widget::new(
        2,
        WidgetKind::Alert,
        EventSource::new(0, EventTopic::Alerts),
        vec![
            WidgetPlacement::new(1, NormalizedRect::new(0.35, 0.05, 0.3, 0.18).unwrap()),
            WidgetPlacement::new(2, NormalizedRect::new(0.1, 0.08, 0.8, 0.16).unwrap()),
        ],
    );
    alert.placements[0].anchor = Anchor::TopLeft;
    layout.add(alert).unwrap();

    let mut metrics = Widget::new(
        3,
        WidgetKind::Metrics,
        EventSource::new(0, EventTopic::Metrics),
        vec![WidgetPlacement::new(
            1,
            NormalizedRect::new(0.74, 0.05, 0.23, 0.15).unwrap(),
        )],
    );
    metrics.config.title = "Metrics".into();
    layout.add(metrics).unwrap();
    layout
}

fn load_widget_layout(path: Option<&String>) -> Result<WidgetLayout, String> {
    match path {
        Some(path) => {
            let text =
                std::fs::read_to_string(path).map_err(|error| format!("read {path}: {error}"))?;
            WidgetLayout::from_json_str(&text).map_err(|error| error.to_string())
        }
        None => Ok(demo_layout()),
    }
}

fn widget_command(arguments: &[String]) -> Result<(), String> {
    let action = arguments
        .first()
        .map(String::as_str)
        .ok_or_else(|| "widget command must be layout, mock or snap".to_string())?;
    match action {
        "layout" => {
            let mut output = None;
            let mut index = 1;
            while index < arguments.len() {
                match arguments[index].as_str() {
                    "--output" => {
                        index += 1;
                        output = Some(
                            arguments
                                .get(index)
                                .ok_or_else(|| "missing --output value".to_string())?,
                        );
                    }
                    other => return Err(format!("unknown widget layout option `{other}`")),
                }
                index += 1;
            }
            let output = output.ok_or_else(|| "--output is required".to_string())?;
            let canvas = WidgetCanvas::new(demo_layout(), demo_canvases())
                .map_err(|error| error.to_string())?;
            std::fs::write(
                output,
                canvas.save_json().map_err(|error| error.to_string())?,
            )
            .map_err(|error| format!("write {output}: {error}"))?;
            println!("widget layout: {output}");
            Ok(())
        }
        "mock" => {
            let mut layout_path = None;
            let mut index = 1;
            while index < arguments.len() {
                match arguments[index].as_str() {
                    "--layout" => {
                        index += 1;
                        layout_path = Some(
                            arguments
                                .get(index)
                                .ok_or_else(|| "missing --layout value".to_string())?,
                        );
                    }
                    "--duration-ms" => {
                        index += 1;
                        let _ = arguments
                            .get(index)
                            .ok_or_else(|| "missing --duration-ms value".to_string())?
                            .parse::<u64>()
                            .map_err(|_| "invalid --duration-ms".to_string())?;
                    }
                    other => return Err(format!("unknown widget mock option `{other}`")),
                }
                index += 1;
            }
            let layout = load_widget_layout(layout_path)?;
            let canvas =
                WidgetCanvas::new(layout, demo_canvases()).map_err(|error| error.to_string())?;
            let mut bus = liucast_widget::EventBus::new();
            let subscriber = bus.subscribe(Vec::new(), 32);
            let mut connector = MockConnector::demo();
            let published = connector.publish_all(&mut bus);
            let events = bus.drain(subscriber);
            println!(
                "widget mock: {} events, {} widgets, no network",
                published,
                canvas.layout().widgets.len()
            );
            for event in events {
                println!(
                    "  #{} {:?} {:?}: {:?}",
                    event.sequence, event.origin, event.kind, event.payload
                );
            }
            Ok(())
        }
        "snap" => {
            let mut layout_path = None;
            let mut widget_id = None;
            let mut canvas_id = None;
            let mut x: Option<f64> = None;
            let mut y: Option<f64> = None;
            let mut index = 1;
            while index < arguments.len() {
                match arguments[index].as_str() {
                    "--layout" => {
                        index += 1;
                        layout_path = Some(
                            arguments
                                .get(index)
                                .ok_or_else(|| "missing --layout value".to_string())?,
                        );
                    }
                    "--widget" => {
                        index += 1;
                        widget_id = Some(parse_option_number(arguments.get(index), "--widget")?);
                    }
                    "--canvas" => {
                        index += 1;
                        canvas_id = Some(parse_option_number(arguments.get(index), "--canvas")?);
                    }
                    "--x" => {
                        index += 1;
                        x = Some(parse_option_number(arguments.get(index), "--x")?);
                    }
                    "--y" => {
                        index += 1;
                        y = Some(parse_option_number(arguments.get(index), "--y")?);
                    }
                    other => return Err(format!("unknown widget snap option `{other}`")),
                }
                index += 1;
            }
            let layout = load_widget_layout(layout_path)?;
            let mut canvas =
                WidgetCanvas::new(layout, demo_canvases()).map_err(|error| error.to_string())?;
            let widget_id = widget_id.ok_or_else(|| "--widget is required".to_string())?;
            let canvas_id = canvas_id.ok_or_else(|| "--canvas is required".to_string())?;
            let x = x.ok_or_else(|| "--x is required".to_string())?;
            let y = y.ok_or_else(|| "--y is required".to_string())?;
            let spec = demo_canvases()
                .into_iter()
                .find(|spec| spec.id == canvas_id)
                .ok_or_else(|| "canvas not found".to_string())?;
            let rect = {
                let widget = canvas
                    .layout()
                    .widget(widget_id)
                    .ok_or_else(|| "widget not found".to_string())?;
                let placement = widget
                    .placement(canvas_id)
                    .ok_or_else(|| "widget has no placement for canvas".to_string())?;
                canvas.rect_px(&spec, placement)
            };
            canvas
                .begin_drag(widget_id, canvas_id, rect.x + 1.0, rect.y + 1.0)
                .map_err(|error| error.to_string())?;
            let result = canvas
                .drag_to(x + 1.0, y + 1.0)
                .map_err(|error| error.to_string())?;
            canvas.end_drag();
            println!(
                "snap: widget {} canvas {} -> x={:.1} y={:.1} w={:.1} h={:.1}",
                widget_id,
                canvas_id,
                result.rect.x,
                result.rect.y,
                result.rect.width,
                result.rect.height
            );
            Ok(())
        }
        _ => Err("widget command must be layout, mock or snap".into()),
    }
}

fn replay_command(arguments: &[String]) -> Result<(), String> {
    let action = arguments
        .first()
        .map(String::as_str)
        .ok_or_else(|| "replay command must be test".to_string())?;
    if action != "test" {
        return Err("replay command must be test".into());
    }
    let mut output = None;
    let mut index = 1;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--output" => {
                index += 1;
                output = Some(PathBuf::from(
                    arguments
                        .get(index)
                        .ok_or_else(|| "missing --output value".to_string())?,
                ));
            }
            other => return Err(format!("unknown replay option `{other}`")),
        }
        index += 1;
    }
    let output = output.unwrap_or_else(temporary_output);
    let video = CodecConfig::video(VideoParameters::new(
        VideoCodec::H264,
        64,
        36,
        FrameRate::fps(30),
    ))
    .map_err(|error| error.to_string())?;
    let audio = CodecConfig::audio(AudioParameters::new(AudioCodec::AacLc, 48_000, 2))
        .map_err(|error| error.to_string())?;
    let tracks = vec![TrackSpec::new(1, video), TrackSpec::new(2, audio)];
    let mut replay = PacketRingBuffer::new(ReplayConfig::default(), tracks)
        .map_err(|error| error.to_string())?;
    for index in 0..12_i64 {
        let video_packet = liucast_codec::EncodedPacket::new(
            Codec::Video(VideoCodec::H264),
            index * 9_000,
            vec![index as u8; 128],
        )
        .with_track(1)
        .with_timebase(1, 90_000)
        .with_keyframe(index % 4 == 0)
        .with_format(liucast_codec::BitstreamFormat::Avcc);
        replay
            .push(video_packet)
            .map_err(|error| error.to_string())?;
        let audio_packet = liucast_codec::EncodedPacket::new(
            Codec::Audio(AudioCodec::AacLc),
            index * 4_800,
            vec![0x22; 96],
        )
        .with_track(2)
        .with_timebase(1, 48_000)
        .with_format(liucast_codec::BitstreamFormat::AacRaw)
        .with_keyframe(true);
        replay
            .push(audio_packet)
            .map_err(|error| error.to_string())?;
    }
    let summary = replay
        .export_clip(
            &output,
            RecordingContainer::Mkv,
            Some(Duration::from_millis(500)),
        )
        .map_err(|error| error.to_string())?;
    let bytes =
        std::fs::read(&output).map_err(|error| format!("read {}: {error}", output.display()))?;
    let parsed = parse_mkv(&bytes).map_err(|error| error.to_string())?;
    if parsed.blocks.is_empty() {
        return Err("replay clip contains no blocks".into());
    }
    println!(
        "replay: ok ({} packets, {} blocks, {} bytes, {}..{} ms)",
        summary.packets,
        parsed.blocks.len(),
        summary.recording.bytes_written,
        summary.start_ms,
        summary.end_ms
    );
    Ok(())
}

fn parse_option_number<T: std::str::FromStr>(
    value: Option<&String>,
    option: &str,
) -> Result<T, String> {
    value
        .ok_or_else(|| format!("missing {option} value"))?
        .parse()
        .map_err(|_| format!("invalid numeric value for {option}"))
}

struct RecordOptions {
    output: Option<PathBuf>,
    container: RecordingContainer,
    video_codec: VideoCodec,
    audio_codec: AudioCodec,
    encoder: Option<EncoderBackendKind>,
    width: u32,
    height: u32,
    fps: u32,
    sample_rate: u32,
    channels: u16,
    bitrate_kbps: u32,
    duration: Duration,
}

fn parse_record_options(arguments: &[String]) -> Result<RecordOptions, String> {
    if !arguments.iter().any(|argument| argument == "--synthetic") {
        return Err("record currently requires the explicit --synthetic flag".into());
    }
    let mut options = RecordOptions {
        output: None,
        container: RecordingContainer::Mkv,
        video_codec: VideoCodec::RawRgba,
        audio_codec: AudioCodec::PcmS16Le,
        encoder: None,
        width: 64,
        height: 36,
        fps: 10,
        sample_rate: 48_000,
        channels: 2,
        bitrate_kbps: 1_000,
        duration: Duration::from_millis(1_000),
    };
    let mut index = 0;
    while index < arguments.len() {
        let option = arguments[index].as_str();
        if option == "--synthetic" {
            index += 1;
            continue;
        }
        let value = arguments
            .get(index + 1)
            .ok_or_else(|| format!("missing value for {option}"))?;
        match option {
            "--output" => options.output = Some(PathBuf::from(value)),
            "--container" => {
                options.container = match value.as_str() {
                    "mkv" => RecordingContainer::Mkv,
                    "flv" => RecordingContainer::Flv,
                    "fmp4" => RecordingContainer::Fmp4,
                    _ => return Err("--container must be mkv, flv or fmp4".into()),
                }
            }
            "--video-codec" => {
                options.video_codec = match value.as_str() {
                    "raw" | "raw-rgba" => VideoCodec::RawRgba,
                    "h264" => VideoCodec::H264,
                    "h265" | "hevc" => VideoCodec::H265,
                    "av1" => VideoCodec::Av1,
                    "vp9" => VideoCodec::Vp9,
                    _ => return Err("unknown --video-codec".into()),
                }
            }
            "--audio-codec" => {
                options.audio_codec = match value.as_str() {
                    "pcm" | "pcm-s16le" => AudioCodec::PcmS16Le,
                    "aac" | "aac-lc" => AudioCodec::AacLc,
                    "opus" => AudioCodec::Opus,
                    "flac" => AudioCodec::Flac,
                    _ => return Err("unknown --audio-codec".into()),
                }
            }
            "--encoder" => {
                options.encoder = match value.as_str() {
                    "auto" => None,
                    "software" => Some(EncoderBackendKind::Software),
                    "vaapi" => Some(EncoderBackendKind::Vaapi),
                    "vulkan" | "vulkan-video" => Some(EncoderBackendKind::VulkanVideo),
                    "v4l2" | "v4l2-m2m" => Some(EncoderBackendKind::V4l2M2m),
                    "media-foundation" => Some(EncoderBackendKind::MediaFoundation),
                    "dxgi" => Some(EncoderBackendKind::Dxgi),
                    "nvenc" => Some(EncoderBackendKind::Nvenc),
                    "amf" => Some(EncoderBackendKind::Amf),
                    "qsv" => Some(EncoderBackendKind::Qsv),
                    _ => return Err("unknown --encoder".into()),
                }
            }
            "--width" => options.width = parse_number(value, "--width")?,
            "--height" => options.height = parse_number(value, "--height")?,
            "--fps" => options.fps = parse_number(value, "--fps")?,
            "--sample-rate" => options.sample_rate = parse_number(value, "--sample-rate")?,
            "--channels" => options.channels = parse_number(value, "--channels")?,
            "--bitrate" => options.bitrate_kbps = parse_number(value, "--bitrate")?,
            "--duration-ms" => {
                options.duration = Duration::from_millis(parse_number(value, "--duration-ms")?)
            }
            _ => return Err(format!("unknown record option `{option}`")),
        }
        index += 2;
    }
    Ok(options)
}

fn parse_number<T: std::str::FromStr>(value: &str, option: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("invalid numeric value for {option}: {value}"))
}

fn record(arguments: &[String]) -> Result<(), String> {
    let options = parse_record_options(arguments)?;
    if options.width == 0 || options.height == 0 || options.fps == 0 {
        return Err("width, height and fps must be non-zero".into());
    }
    if options.duration.is_zero() {
        return Err("duration must be greater than zero".into());
    }
    let mut video = VideoParameters::new(
        options.video_codec,
        options.width,
        options.height,
        FrameRate::fps(options.fps),
    );
    video.bitrate_kbps = options.bitrate_kbps;
    let mut audio =
        AudioParameters::new(options.audio_codec, options.sample_rate, options.channels);
    audio.bitrate_bps = 128_000;
    let settings = EncoderSettings::new(Some(video.clone()), Some(audio.clone()));
    let registry = EncoderRegistry::platform();
    let mut opened = registry
        .open(&settings, options.encoder)
        .map_err(|error| format!("encoder selection failed: {error}"))?;
    let video_config = CodecConfig::video(video).map_err(|error| error.to_string())?;
    let audio_config = CodecConfig::audio(audio).map_err(|error| error.to_string())?;
    let output = options.output.clone().unwrap_or_else(temporary_output);
    let mut recorder = PacketRecorder::new(EncodedRecordingConfig {
        output_path: output.clone(),
        container: options.container,
        tracks: vec![
            TrackSpec::new(1, video_config).named("video"),
            TrackSpec::new(2, audio_config).named("audio"),
        ],
    });
    recorder.start().map_err(|error| error.to_string())?;

    let capture = CaptureRegistry::platform();
    let mut video_source = capture
        .open_video(
            CaptureBackendKind::Synthetic,
            &VideoCaptureSettings::new(options.width, options.height, options.fps),
        )
        .map_err(|error| error.to_string())?;
    let mut audio_source = capture
        .open_audio(
            CaptureBackendKind::Synthetic,
            &AudioCaptureSettings::new(options.sample_rate, options.channels),
        )
        .map_err(|error| error.to_string())?;

    let started = Instant::now();
    let frame_period = Duration::from_secs_f64(1.0 / f64::from(options.fps));
    let audio_period = Duration::from_millis(20);
    let mut next_video = Duration::ZERO;
    let mut next_audio = Duration::ZERO;
    while started.elapsed() < options.duration {
        let elapsed = started.elapsed();
        if elapsed >= next_video {
            let frame = video_source
                .next_frame()
                .map_err(|error| error.to_string())?;
            for packet in opened
                .session
                .encode_video(&frame)
                .map_err(|error| error.to_string())?
            {
                recorder
                    .write_packet(&packet)
                    .map_err(|error| error.to_string())?;
            }
            next_video += frame_period;
        }
        if elapsed >= next_audio {
            let audio = audio_source
                .next_buffer()
                .map_err(|error| error.to_string())?;
            for packet in opened
                .session
                .encode_audio(&audio)
                .map_err(|error| error.to_string())?
            {
                recorder
                    .write_packet(&packet)
                    .map_err(|error| error.to_string())?;
            }
            next_audio += audio_period;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    for packet in opened.session.flush().map_err(|error| error.to_string())? {
        recorder
            .write_packet(&packet)
            .map_err(|error| error.to_string())?;
    }
    let summary = recorder.finish().map_err(|error| error.to_string())?;
    println!(
        "record: ok (video={} audio={} encoder={} container={:?} bytes={} duration={:?})",
        options.video_codec_name(),
        options.audio_codec_name(),
        opened.info.kind.name(),
        options.container,
        summary.bytes_written,
        summary.duration
    );
    Ok(())
}

impl RecordOptions {
    fn video_codec_name(&self) -> &'static str {
        match self.video_codec {
            VideoCodec::H264 => "h264",
            VideoCodec::H265 => "h265",
            VideoCodec::Av1 => "av1",
            VideoCodec::Vp9 => "vp9",
            VideoCodec::RawRgba => "raw",
        }
    }

    fn audio_codec_name(&self) -> &'static str {
        match self.audio_codec {
            AudioCodec::AacLc => "aac-lc",
            AudioCodec::Opus => "opus",
            AudioCodec::Flac => "flac",
            AudioCodec::PcmS16Le => "pcm",
        }
    }
}

struct VaapiSmokeOptions {
    output: Option<PathBuf>,
    frames: u32,
    width: u32,
    height: u32,
    fps: u32,
    bitrate_kbps: u32,
    keyframe_interval: u32,
    device: Option<PathBuf>,
}

fn parse_vaapi_smoke_options(arguments: &[String]) -> Result<VaapiSmokeOptions, String> {
    let mut options = VaapiSmokeOptions {
        output: None,
        frames: 60,
        width: 1_280,
        height: 720,
        fps: 30,
        bitrate_kbps: 2_500,
        keyframe_interval: 30,
        device: None,
    };
    let mut index = 0;
    while index < arguments.len() {
        let option = arguments[index].as_str();
        let value = arguments
            .get(index + 1)
            .ok_or_else(|| format!("missing value for {option}"))?;
        match option {
            "--output" => options.output = Some(PathBuf::from(value)),
            "--frames" => options.frames = parse_number(value, "--frames")?,
            "--width" => options.width = parse_number(value, "--width")?,
            "--height" => options.height = parse_number(value, "--height")?,
            "--fps" => options.fps = parse_number(value, "--fps")?,
            "--bitrate" => options.bitrate_kbps = parse_number(value, "--bitrate")?,
            "--keyframe-interval" => {
                options.keyframe_interval = parse_number(value, "--keyframe-interval")?
            }
            "--device" => options.device = Some(PathBuf::from(value)),
            _ => return Err(format!("unknown vaapi-smoke option `{option}`")),
        }
        index += 2;
    }
    if !(60..=120).contains(&options.frames) {
        return Err("vaapi-smoke --frames must be between 60 and 120".into());
    }
    if options.width == 0
        || options.height == 0
        || !options.width.is_multiple_of(2)
        || !options.height.is_multiple_of(2)
    {
        return Err("vaapi-smoke dimensions must be non-zero and even for 4:2:0".into());
    }
    if !matches!(options.fps, 30 | 60) {
        return Err("vaapi-smoke --fps must be 30 or 60".into());
    }
    if options.bitrate_kbps == 0 {
        return Err("vaapi-smoke --bitrate must be non-zero".into());
    }
    if options.keyframe_interval == 0 || options.keyframe_interval > options.frames {
        return Err("vaapi-smoke --keyframe-interval must be within 1..=frames".into());
    }
    if let Some(output) = &options.output {
        if output.extension().and_then(|value| value.to_str()) != Some("mkv") {
            return Err("vaapi-smoke --output must use the .mkv extension".into());
        }
    }
    Ok(options)
}

#[cfg(target_os = "linux")]
fn vaapi_smoke(arguments: &[String]) -> Result<(), String> {
    use liucast_codec::EncodedPacket;
    use liucast_encoder::{EncoderBackend as _, RateControl, VaapiBackend};

    let options = parse_vaapi_smoke_options(arguments)?;
    let output = options.output.clone().unwrap_or_else(temporary_output);
    let mut video = VideoParameters::new(
        VideoCodec::H264,
        options.width,
        options.height,
        FrameRate::fps(options.fps),
    );
    video.bitrate_kbps = options.bitrate_kbps;
    video.max_b_frames = 0;
    let mut settings = EncoderSettings::new(Some(video.clone()), None);
    settings.rate_control = RateControl::Cbr {
        bitrate_kbps: options.bitrate_kbps,
    };
    settings.keyframe_interval = options.keyframe_interval;
    settings.max_b_frames = 0;
    settings.low_latency = true;

    let backend = match &options.device {
        Some(path) => VaapiBackend::with_device(path),
        None => VaapiBackend::new(),
    };
    let mut session = backend
        .open(&settings)
        .map_err(|error| format!("VA-API H.264 session failed: {error}"))?;
    let capture = CaptureRegistry::platform();
    let mut source = capture
        .open_video(
            CaptureBackendKind::Synthetic,
            &VideoCaptureSettings::new(options.width, options.height, options.fps),
        )
        .map_err(|error| error.to_string())?;
    let mut packets = 0_usize;
    let mut keyframes = 0_usize;
    let mut encoded_bytes = 0_usize;
    let mut first_keyframe: Option<EncodedPacket> = None;
    let mut encoded_packets: Vec<EncodedPacket> = Vec::new();
    for frame_index in 0..options.frames {
        let frame = source.next_frame().map_err(|error| error.to_string())?;
        let expected_keyframe = frame_index.is_multiple_of(options.keyframe_interval);
        for packet in session
            .encode_video(&frame)
            .map_err(|error| format!("VA-API encode failed at frame {frame_index}: {error}"))?
        {
            if packet.codec != Codec::Video(VideoCodec::H264)
                || packet.format != liucast_codec::BitstreamFormat::AnnexB
                || packet.track_id != 1
                || packet.pts != i64::from(frame_index)
                || packet.dts != i64::from(frame_index)
                || packet.timebase_num != 1
                || packet.timebase_den != options.fps
                || packet.keyframe != expected_keyframe
            {
                return Err(format!(
                    "VA-API packet metadata mismatch at frame {frame_index}"
                ));
            }
            packet.validate().map_err(|error| error.to_string())?;
            validate_annex_b_packet(&packet.data, expected_keyframe, frame_index as usize)?;
            if packet.keyframe && first_keyframe.is_none() {
                first_keyframe = Some(packet.clone());
            }
            encoded_bytes += packet.data.len();
            packets += 1;
            keyframes += usize::from(packet.keyframe);
            encoded_packets.push(packet);
        }
    }
    for packet in session.flush().map_err(|error| error.to_string())? {
        validate_annex_b_packet(&packet.data, packet.keyframe, packets)?;
        encoded_bytes += packet.data.len();
        packets += 1;
        encoded_packets.push(packet);
    }
    // The avcC must describe the parameter sets the driver actually emitted in
    // the IDR access unit, not the synthetic SPS/PPS used for configuration.
    let config = match &first_keyframe {
        Some(keyframe) => {
            liucast_codec::video::h264_config_from_keyframe(video.clone(), &keyframe.data)
                .map_err(|error| error.to_string())?
        }
        None => CodecConfig::video(video.clone()).map_err(|error| error.to_string())?,
    };
    let mut recorder = PacketRecorder::new(EncodedRecordingConfig {
        output_path: output.clone(),
        container: RecordingContainer::Mkv,
        tracks: vec![TrackSpec::new(1, config.clone()).named("video")],
    });
    recorder.start().map_err(|error| error.to_string())?;
    for packet in &encoded_packets {
        recorder
            .write_packet(packet)
            .map_err(|error| error.to_string())?;
    }
    let summary = recorder.finish().map_err(|error| error.to_string())?;
    let bytes =
        std::fs::read(&output).map_err(|error| format!("read {}: {error}", output.display()))?;
    let parsed = parse_mkv(&bytes).map_err(|error| error.to_string())?;
    if parsed.tracks.len() != 1
        || parsed.tracks[0].codec_id != "V_MPEG4/ISO/AVC"
        || parsed.tracks[0].codec_private != config.codec_private
    {
        return Err("VA-API MKV track header does not match H.264 avcC".into());
    }
    if parsed.blocks.len() != packets || packets != options.frames as usize {
        return Err(format!(
            "VA-API MKV packet count mismatch: encoded={packets}, muxed={}, frames={}",
            parsed.blocks.len(),
            options.frames
        ));
    }
    for (frame_index, block) in parsed.blocks.iter().enumerate() {
        let expected_timestamp = (frame_index as u64 * 1_000) / u64::from(options.fps);
        let expected_keyframe = (frame_index as u32).is_multiple_of(options.keyframe_interval);
        if block.track_id != 1
            || block.timestamp_ms != expected_timestamp
            || block.keyframe != expected_keyframe
        {
            return Err(format!(
                "VA-API MKV block metadata mismatch at frame {frame_index}"
            ));
        }
        validate_mkv_h264_block(&block.data, expected_keyframe, frame_index)?;
    }
    println!(
        "vaapi-smoke: ok (encoder={} device={} {}x{}@{} CBR {} kbps, frames={}, keyframes={}, packets={}, encoded={} bytes, mkv={} bytes, duration={:?}, mkv_duration_ms={})",
        backend.info().kind.name(),
        options
            .device
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "auto".into()),
        options.width,
        options.height,
        options.fps,
        options.bitrate_kbps,
        options.frames,
        keyframes,
        packets,
        encoded_bytes,
        summary.bytes_written,
        summary.duration,
        parsed.duration_ms
    );
    println!("mkv: {}", output.display());
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn vaapi_smoke(arguments: &[String]) -> Result<(), String> {
    let _ = parse_vaapi_smoke_options(arguments)?;
    Err("VA-API H.264 encoding is available only on Linux".into())
}

#[cfg(target_os = "linux")]
fn validate_annex_b_packet(
    data: &[u8],
    keyframe: bool,
    frame_index: usize,
) -> Result<Vec<u8>, String> {
    let nals = liucast_codec::bitstream::split_annex_b(data)
        .map_err(|error| format!("invalid Annex-B at frame {frame_index}: {error}"))?;
    let mut types = Vec::new();
    for nal in nals {
        let Some(header) = nal.first() else {
            return Err(format!("empty H.264 NAL at frame {frame_index}"));
        };
        if header & 0x80 != 0 {
            return Err(format!("forbidden_zero_bit set at frame {frame_index}"));
        }
        let kind = header & 0x1f;
        if kind == 0 || kind > 23 {
            return Err(format!(
                "invalid H.264 NAL unit type {kind} at frame {frame_index}"
            ));
        }
        types.push(kind);
    }
    if keyframe {
        if !types.contains(&5) || !types.contains(&7) || !types.contains(&8) {
            return Err(format!(
                "VA-API keyframe {frame_index} is missing SPS/PPS/IDR"
            ));
        }
    } else if !types.contains(&1) {
        return Err(format!(
            "VA-API non-keyframe {frame_index} has no non-IDR slice"
        ));
    }
    Ok(types)
}

#[cfg(target_os = "linux")]
fn validate_mkv_h264_block(data: &[u8], keyframe: bool, frame_index: usize) -> Result<(), String> {
    let mut offset = 0_usize;
    let mut types = Vec::new();
    while offset < data.len() {
        let end = offset
            .checked_add(4)
            .ok_or_else(|| "MKV NAL length overflow".to_string())?;
        let length_bytes: [u8; 4] = data
            .get(offset..end)
            .ok_or_else(|| format!("truncated MKV NAL length at frame {frame_index}"))?
            .try_into()
            .map_err(|_| "invalid MKV NAL length".to_string())?;
        let length = u32::from_be_bytes(length_bytes) as usize;
        if length == 0 {
            return Err(format!("zero-length MKV NAL at frame {frame_index}"));
        }
        let end = end
            .checked_add(length)
            .ok_or_else(|| "MKV NAL length overflow".to_string())?;
        let nal = data
            .get(offset + 4..end)
            .ok_or_else(|| format!("truncated MKV NAL payload at frame {frame_index}"))?;
        if nal[0] & 0x80 != 0 {
            return Err(format!(
                "forbidden_zero_bit set in MKV NAL at frame {frame_index}"
            ));
        }
        let kind = nal[0] & 0x1f;
        if kind == 0 || kind > 23 {
            return Err(format!(
                "invalid MKV H.264 NAL type {kind} at frame {frame_index}"
            ));
        }
        types.push(kind);
        offset = end;
    }
    if types.is_empty() {
        return Err(format!("empty MKV H.264 block at frame {frame_index}"));
    }
    if keyframe {
        if !types.contains(&5) || !types.contains(&7) || !types.contains(&8) {
            return Err(format!("MKV keyframe {frame_index} is missing SPS/PPS/IDR"));
        }
    } else if !types.contains(&1) {
        return Err(format!(
            "MKV non-keyframe {frame_index} has no non-IDR slice"
        ));
    }
    Ok(())
}

fn codec_name(codec: Codec) -> &'static str {
    codec.name()
}

fn self_test(output: Option<PathBuf>) -> Result<(), String> {
    let keep = output.is_some();
    let path = output.unwrap_or_else(temporary_output);
    let mut config = RecordingConfig::new(&path);
    config.width = 64;
    config.height = 36;
    config.fps = 10;
    config.sample_rate = 8_000;
    config.channels = 1;

    let mut recorder = Recorder::new(config);
    recorder
        .start(RecordingSource::Synthetic)
        .map_err(|error| error.to_string())?;
    std::thread::sleep(Duration::from_millis(120));
    let summary = recorder.stop().map_err(|error| error.to_string())?;

    let bytes =
        std::fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
    let parsed = parse_mkv(&bytes).map_err(|error| error.to_string())?;
    if parsed.tracks.len() != 2 || parsed.blocks.is_empty() {
        return Err("synthetic MKV verification failed".into());
    }

    println!(
        "self-test: ok ({} tracks, {} blocks, {} bytes, {:?})",
        parsed.tracks.len(),
        parsed.blocks.len(),
        summary.bytes_written,
        summary.duration
    );
    if keep {
        println!("mkv: {}", path.display());
    } else {
        std::fs::remove_file(&path)
            .map_err(|error| format!("remove {}: {error}", path.display()))?;
    }
    Ok(())
}

fn temporary_output() -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "liucast-self-test-{}-{nonce}.mkv",
        std::process::id()
    ))
}

fn ui_layout_path() -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(env::temp_dir);
    base.join("liucast").join("layout.json")
}

#[cfg(target_os = "linux")]
fn ui_recordings_dir() -> PathBuf {
    if let Some(home) = env::var_os("HOME") {
        let videos = PathBuf::from(home).join("Videos");
        if videos.is_dir() {
            return videos;
        }
        return env::temp_dir();
    }
    env::temp_dir()
}

/// Local recording controlled from the native UI. The pipeline runs on its
/// own thread (`record_live`) and the UI polls it without blocking.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct UiRecording {
    handle: Option<record_live::RecordLiveHandle>,
    started: Option<Instant>,
    last_tick: Option<Instant>,
    cancel_requested: bool,
}

#[cfg(target_os = "linux")]
impl UiRecording {
    fn start(&mut self, core: &mut UiCore) -> bool {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        let output = ui_recordings_dir().join(format!("liucast-{secs}.mkv"));
        let arguments = vec![
            "--output".to_string(),
            output.display().to_string(),
            "--duration-ms".to_string(),
            "86400000".to_string(),
            "--fps".to_string(),
            "30".to_string(),
            "--bitrate".to_string(),
            "6000".to_string(),
            "--video-source".to_string(),
            "auto".to_string(),
        ];
        match record_live::RecordLiveHandle::start(&arguments) {
            Ok(handle) => {
                core.set_status(format!(
                    "grabando -> {} | acepta el dialogo de captura si aparece",
                    handle.output().display()
                ));
                self.handle = Some(handle);
                self.started = Some(Instant::now());
                self.last_tick = Some(Instant::now());
                self.cancel_requested = false;
                true
            }
            Err(error) => {
                core.report_recording_end(format!("no se pudo iniciar la grabacion: {error}"));
                false
            }
        }
    }

    fn request_stop(&mut self, core: &mut UiCore) {
        if let Some(handle) = &self.handle {
            handle.cancel();
            self.cancel_requested = true;
            core.set_status(format!(
                "finalizando grabacion -> {}",
                handle.output().display()
            ));
        }
    }

    /// Progresses the recorder; returns true when the UI should repaint.
    fn poll(&mut self, core: &mut UiCore) -> bool {
        let finished = self.handle.as_mut().and_then(|handle| handle.try_finish());
        if let Some(result) = finished {
            self.handle = None;
            self.cancel_requested = false;
            let status = match result {
                Ok(message) => message,
                Err(error) => format!("grabacion terminada con error: {error}"),
            };
            core.report_recording_end(status);
            return true;
        }
        let Some(handle) = &self.handle else {
            return false;
        };
        if self.cancel_requested {
            return false;
        }
        if self
            .last_tick
            .is_some_and(|tick| tick.elapsed() >= Duration::from_secs(1))
        {
            self.last_tick = Some(Instant::now());
            let elapsed = self
                .started
                .map(|since| since.elapsed().as_secs())
                .unwrap_or(0);
            core.set_status(format!(
                "grabando {}s -> {} | F5 o DETENER para parar",
                elapsed,
                handle.output().display()
            ));
            return true;
        }
        false
    }

    fn shutdown(&mut self) {
        if let Some(handle) = &self.handle {
            handle.cancel();
        }
        // Wait briefly for the pipeline to finalize the MKV; if the portal
        // permission dialog is still pending, detach so quitting never hangs.
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if self
                .handle
                .as_mut()
                .and_then(|handle| handle.try_finish())
                .is_some()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        self.handle = None;
    }
}

#[cfg(not(target_os = "linux"))]
struct UiRecording;

#[cfg(not(target_os = "linux"))]
impl UiRecording {
    fn new() -> Self {
        Self
    }

    fn start(&mut self, core: &mut UiCore) -> bool {
        core.report_recording_end("grabacion local solo disponible en Linux en esta version");
        false
    }

    fn request_stop(&mut self, _core: &mut UiCore) {}

    fn poll(&mut self, _core: &mut UiCore) -> bool {
        false
    }

    fn shutdown(&mut self) {}
}

fn new_ui_recording() -> UiRecording {
    #[cfg(target_os = "linux")]
    {
        UiRecording::default()
    }
    #[cfg(not(target_os = "linux"))]
    {
        UiRecording::new()
    }
}

fn apply_core_event(core: &mut UiCore, event: UiCoreEvent) {
    if let Err(error) = core.apply(event) {
        core.set_status(error.to_string());
    }
}

fn save_ui_layout(core: &mut UiCore, path: &PathBuf) {
    match core.save_layout() {
        Ok(text) => {
            if let Some(parent) = path.parent() {
                if let Err(error) = std::fs::create_dir_all(parent) {
                    core.set_status(format!("no se pudo crear {}: {error}", parent.display()));
                    return;
                }
            }
            match std::fs::write(path, text) {
                Ok(()) => core.set_status(format!("diseno guardado: {}", path.display())),
                Err(error) => {
                    core.set_status(format!("no se pudo guardar {}: {error}", path.display()))
                }
            }
        }
        Err(error) => core.set_status(format!("no se pudo serializar el diseno: {error}")),
    }
}

fn load_ui_layout(core: &mut UiCore, path: &PathBuf) {
    match std::fs::read_to_string(path) {
        Ok(text) => match core.load_layout(&text) {
            Ok(()) => {
                core.set_status(format!(
                    "diseno cargado: {} ({} widgets)",
                    path.display(),
                    core.snapshot().layout.widgets.len()
                ));
            }
            Err(error) => {
                core.set_status(format!(
                    "layout guardado invalido, uso diseno demo: {error}"
                ));
                load_demo_layout(core);
            }
        },
        Err(_) => load_demo_layout(core),
    }
}

fn load_demo_layout(core: &mut UiCore) {
    if let Ok(canvas) = WidgetCanvas::new(demo_layout(), demo_canvases()) {
        if let Ok(text) = canvas.save_json() {
            if let Ok(()) = core.load_layout(&text) {
                core.set_status("listo: pulsa GRABAR o F5 (demo de 3 widgets)");
            }
        }
    }
}

fn apply_ui_event(
    core: &mut UiCore,
    recording: &mut UiRecording,
    layout_path: &PathBuf,
    event: UiEvent,
    quit: &mut bool,
) {
    match event {
        UiEvent::Quit => *quit = true,
        UiEvent::SelectScene(id) => apply_core_event(core, UiCoreEvent::SelectScene(id)),
        UiEvent::SelectCanvas(id) => apply_core_event(core, UiCoreEvent::SelectCanvas(id)),
        UiEvent::SelectWidget(id) => {
            if let Err(error) = core.select_widget(id) {
                core.set_status(error.to_string());
            }
        }
        UiEvent::ToggleDither => {
            let enabled = !core.snapshot().chrome.dither_enabled;
            apply_core_event(core, UiCoreEvent::SetDither(enabled));
            core.set_status(format!("trama {}", if enabled { "ON" } else { "OFF" }));
        }
        UiEvent::ToggleNoise => {
            let enabled = !core.snapshot().chrome.noise_enabled;
            apply_core_event(core, UiCoreEvent::SetNoise(enabled));
            core.set_status(format!("ruido {}", if enabled { "ON" } else { "OFF" }));
        }
        UiEvent::ToggleMock => {
            let enabled = !core.snapshot().mock_enabled;
            apply_core_event(core, UiCoreEvent::SetMock(enabled));
        }
        UiEvent::AddWidget(kind) => apply_core_event(core, UiCoreEvent::AddWidget(kind)),
        UiEvent::SelectModule(kind) => apply_core_event(core, UiCoreEvent::SelectModule(kind)),
        UiEvent::BeginDrag { widget, x, y } => {
            apply_core_event(core, UiCoreEvent::BeginDrag { widget, x, y });
        }
        UiEvent::DragTo { x, y } => apply_core_event(core, UiCoreEvent::DragTo { x, y }),
        UiEvent::EndDrag => apply_core_event(core, UiCoreEvent::EndDrag),
        UiEvent::ResizeWidget {
            widget,
            width,
            height,
        } => apply_core_event(
            core,
            UiCoreEvent::ResizeWidget {
                widget,
                width,
                height,
            },
        ),
        UiEvent::SaveLayout => save_ui_layout(core, layout_path),
        UiEvent::StartRecording => match core.apply(UiCoreEvent::StartRecording) {
            Ok(Some(UiCoreCommand::BeginRecording)) => {
                recording.start(core);
            }
            Ok(_) => {}
            Err(error) => core.set_status(error.to_string()),
        },
        UiEvent::StopRecording => match core.apply(UiCoreEvent::StopRecording) {
            Ok(Some(UiCoreCommand::FinishRecording)) => recording.request_stop(core),
            Ok(_) => {}
            Err(error) => core.set_status(error.to_string()),
        },
        UiEvent::MoveSource { .. }
        | UiEvent::ResizeSource { .. }
        | UiEvent::SetSourceVisible { .. } => {}
    }
}

fn ui_command(arguments: &[String]) -> Result<(), String> {
    let mut headless = false;
    let mut mock = false;
    for argument in arguments {
        match argument.as_str() {
            "--headless" => headless = true,
            "--mock" => mock = true,
            _ => return Err(format!("unknown UI option `{argument}`")),
        }
    }
    let mut core = UiCore::default();
    if mock {
        core.apply(UiCoreEvent::SetMock(true))
            .map_err(|error| error.to_string())?;
    }
    let mut backend = if headless {
        NativeBackend::headless()
    } else {
        let backend = NativeBackend::with_fallback();
        if let Some(reason) = backend.fallback_reason() {
            eprintln!(
                "ui: native window unavailable ({reason}); falling back to headless snapshot"
            );
        }
        backend
    };
    println!(
        "ui: backend={:?}; modules={:?}",
        backend.kind(),
        core.snapshot()
            .modules
            .iter()
            .map(|module| (module.kind.name(), module.state))
            .collect::<Vec<_>>()
    );
    if backend.kind() == NativeBackendKind::Headless {
        backend
            .present(&UiSnapshot::from_core(&core))
            .map_err(|error| error.to_string())?;
        println!("ui: headless snapshot presented; no window or network session opened");
        return Ok(());
    }

    let layout_path = ui_layout_path();
    load_ui_layout(&mut core, &layout_path);
    println!(
        "ui: layout={} (F1 guarda, F2 trama, F3 ruido, F4 mock, F5 grabar, 1/2 lienzo, Esc salir)",
        layout_path.display()
    );
    let mut recording = new_ui_recording();
    let mut quit = false;
    let mut redraw = true;
    while !quit {
        if redraw || backend.wants_redraw() {
            backend
                .present(&UiSnapshot::from_core(&core))
                .map_err(|error| error.to_string())?;
            redraw = false;
        }
        let mut event = backend.poll_event().map_err(|error| error.to_string())?;
        let had_event = event.is_some();
        while let Some(next_event) = event {
            apply_ui_event(
                &mut core,
                &mut recording,
                &layout_path,
                next_event,
                &mut quit,
            );
            if quit {
                break;
            }
            event = backend.poll_event().map_err(|error| error.to_string())?;
        }
        if had_event {
            redraw = true;
        }
        if recording.poll(&mut core) {
            redraw = true;
        }
        if !had_event && !redraw {
            // Idle: low-frequency polling keeps CPU near zero while the
            // recorder thread and the window server stay responsive.
            std::thread::sleep(Duration::from_millis(12));
        }
    }
    if core.snapshot().recording {
        let _ = core.apply(UiCoreEvent::StopRecording);
    }
    recording.shutdown();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_version_and_bad_commands_are_deterministic() {
        assert!(run(vec!["--help".into()]).is_ok());
        assert!(run(vec!["--version".into()]).is_ok());
        assert!(run(vec!["not-a-command".into()]).is_err());
    }

    #[test]
    fn ui_layout_round_trips_through_the_config_file() {
        let path = temporary_output().with_extension("json");
        let mut core = UiCore::default();
        let id = core.add_widget(WidgetKind::Camera).unwrap();
        assert!(id > 0);
        save_ui_layout(&mut core, &path);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("camera"));

        let mut restored = UiCore::default();
        load_ui_layout(&mut restored, &path);
        let widgets = restored.snapshot().layout.widgets;
        assert_eq!(widgets.len(), 1);
        assert_eq!(widgets[0].kind, WidgetKind::Camera);
        // Adding another widget after a reload must not reuse the loaded ID.
        let next = restored.add_widget(WidgetKind::Text).unwrap();
        assert!(next > id);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ui_events_toggle_chrome_canvas_and_widgets() {
        let mut core = UiCore::default();
        let mut recording = new_ui_recording();
        let path = temporary_output().with_extension("json");
        let mut quit = false;
        let initial_dither = core.snapshot().chrome.dither_enabled;
        apply_ui_event(
            &mut core,
            &mut recording,
            &path,
            UiEvent::ToggleDither,
            &mut quit,
        );
        assert_eq!(core.snapshot().chrome.dither_enabled, !initial_dither);
        apply_ui_event(
            &mut core,
            &mut recording,
            &path,
            UiEvent::SelectCanvas(2),
            &mut quit,
        );
        assert_eq!(core.snapshot().active_canvas, 2);
        apply_ui_event(
            &mut core,
            &mut recording,
            &path,
            UiEvent::AddWidget(WidgetKind::Alert),
            &mut quit,
        );
        assert_eq!(core.snapshot().layout.widgets.len(), 1);
        apply_ui_event(&mut core, &mut recording, &path, UiEvent::Quit, &mut quit);
        assert!(quit);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ui_headless_is_safe_and_mock_is_explicit() {
        assert!(run(vec!["ui".into(), "--headless".into()]).is_ok());
        assert!(run(vec!["ui".into(), "--headless".into(), "--mock".into()]).is_ok());
        assert!(run(vec!["ui".into(), "--unknown".into()]).is_err());
        // Without DISPLAY the native backend must fall back, never fail.
        let previous = env::var_os("DISPLAY");
        env::remove_var("DISPLAY");
        let result = run(vec!["ui".into()]);
        match previous {
            Some(value) => env::set_var("DISPLAY", value),
            None => env::remove_var("DISPLAY"),
        }
        assert!(result.is_ok());
    }

    #[test]
    fn capability_commands_are_available() {
        assert!(run(vec!["codecs".into()]).is_ok());
        assert!(run(vec!["encoders".into()]).is_ok());
        assert!(run(vec!["capture".into()]).is_ok());
        assert!(run(vec!["transports".into()]).is_ok());
        assert!(run(vec![
            "hw-probe".into(),
            "--no-cache".into(),
            "--apply".into()
        ])
        .is_ok());
        assert!(run(vec!["platforms".into()]).is_ok());
        assert!(run(vec![
            "platform".into(),
            "validate".into(),
            "--platform".into(),
            "twitch".into(),
            "--stream-key".into(),
            "secret".into()
        ])
        .is_ok());
        assert!(run(vec![
            "auth-url".into(),
            "--provider".into(),
            "twitch".into(),
            "--client-id".into(),
            "client".into()
        ])
        .is_ok());
    }

    #[test]
    fn widget_commands_save_snap_and_mock_layouts() {
        let path = temporary_output();
        let path_string = path.to_string_lossy().into_owned();
        assert!(run(vec![
            "widget".into(),
            "layout".into(),
            "--output".into(),
            path_string.clone()
        ])
        .is_ok());
        assert!(run(vec![
            "widget".into(),
            "snap".into(),
            "--layout".into(),
            path_string,
            "--widget".into(),
            "1".into(),
            "--canvas".into(),
            "1".into(),
            "--x".into(),
            "3".into(),
            "--y".into(),
            "4".into()
        ])
        .is_ok());
        assert!(run(vec!["widget".into(), "mock".into()]).is_ok());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn replay_command_exports_a_keyframe_aligned_clip() {
        let path = temporary_output();
        assert!(run(vec![
            "replay".into(),
            "test".into(),
            "--output".into(),
            path.to_string_lossy().into_owned()
        ])
        .is_ok());
        assert!(path.exists());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn self_test_uses_a_caller_selected_path() {
        let path = temporary_output();
        self_test(Some(path.clone())).unwrap();
        assert!(path.exists());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn vaapi_smoke_parser_enforces_real_encode_range_and_defaults() {
        let defaults = parse_vaapi_smoke_options(&[]).unwrap();
        assert_eq!(defaults.frames, 60);
        assert_eq!(defaults.fps, 30);
        assert!(parse_vaapi_smoke_options(&["--frames".into(), "59".into()]).is_err());
        assert!(parse_vaapi_smoke_options(&["--frames".into(), "121".into()]).is_err());
        assert!(parse_vaapi_smoke_options(&["--fps".into(), "24".into()]).is_err());
        assert!(parse_vaapi_smoke_options(&["--output".into(), "/tmp/smoke.webm".into()]).is_err());
        let valid = parse_vaapi_smoke_options(&[
            "--frames".into(),
            "120".into(),
            "--fps".into(),
            "60".into(),
            "--output".into(),
            "/tmp/smoke.mkv".into(),
        ])
        .unwrap();
        assert_eq!(valid.frames, 120);
        assert_eq!(valid.fps, 60);
    }

    #[test]
    fn record_requires_synthetic_and_runs_raw_reference_path() {
        assert!(run(vec!["record".into()]).is_err());
        let path = temporary_output();
        let result = run(vec![
            "record".into(),
            "--synthetic".into(),
            "--output".into(),
            path.to_string_lossy().into_owned(),
            "--duration-ms".into(),
            "30".into(),
        ]);
        assert!(result.is_ok(), "{result:?}");
        assert!(path.exists());
        let _ = std::fs::remove_file(path);

        let compressed = run(vec![
            "record".into(),
            "--synthetic".into(),
            "--video-codec".into(),
            "h264".into(),
            "--audio-codec".into(),
            "aac".into(),
            "--duration-ms".into(),
            "30".into(),
        ]);
        assert!(compressed.is_err());
        let flv = run(vec![
            "record".into(),
            "--synthetic".into(),
            "--container".into(),
            "flv".into(),
            "--duration-ms".into(),
            "30".into(),
        ]);
        assert!(flv.is_err());
    }
}
