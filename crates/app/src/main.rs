use std::env;
mod blood_studio;
mod diagnose;
mod lut_editor;
mod oauth_renewal;
mod oauth_session;
mod oauth_vigilance;
mod stream_keys;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
#[cfg(target_os = "linux")]
use std::sync::Arc;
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
use liucast_graph::Graph;
use liucast_hw_probe::{
    probe as probe_hardware, GpuId, HardwareProfile, ProbeOptions, ValidationState,
};
use liucast_media::{
    EncodedRecordingConfig, PacketRecorder, Recorder, RecordingConfig, RecordingContainer,
    RecordingSource,
};
use liucast_mkv::parse_mkv;
use liucast_platform::{
    ApiAccess, ConnectionRequest, PlatformCredentialStore, PlatformKind, PlatformOutput,
    PlatformRegistry,
};
use liucast_replay::{PacketRingBuffer, ReplayConfig};
#[cfg(any(target_os = "linux", test))]
use liucast_secrets::SecretStore;
use liucast_secrets::SystemSecretStore;
#[cfg(any(target_os = "linux", test))]
use liucast_stream::OutputConfig;
use liucast_ui::{NativeBackend, NativeBackendKind, UiBackend, UiEvent, UiSnapshot};
#[cfg(target_os = "linux")]
use liucast_ui_core::AudioChannel;
#[cfg(any(target_os = "linux", test))]
use liucast_ui_core::OutputDraft;
#[cfg(any(target_os = "linux", test))]
use liucast_ui_core::UiModuleKind;
use liucast_ui_core::{UiCore, UiCoreCommand, UiCoreEvent};
use liucast_widget::{
    Anchor, CanvasSpec, EventSource, EventTopic, MockConnector, NormalizedRect, Widget,
    WidgetCanvas, WidgetConfig, WidgetKind, WidgetLayout, WidgetPlacement,
};

mod preflight;
#[cfg(target_os = "linux")]
mod record_live;
mod widget_runtime;
mod widget_shader;

/// Writes one line to stdout without panicking when stdout is closed, a pipe
/// is broken or the redirected file ran out of space. Status output is best
/// effort; diagnostics go through `liucast_log` (stderr + log file).
pub(crate) fn write_stdout_line(line: &str) {
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(line.as_bytes());
    let _ = stdout.write_all(b"\n");
    let _ = stdout.flush();
}

/// Equivalent to `write_stdout_line` for stderr (used by the fatal-exit path).
pub(crate) fn write_stderr_line(line: &str) {
    use std::io::Write;
    let mut stderr = std::io::stderr().lock();
    let _ = stderr.write_all(line.as_bytes());
    let _ = stderr.write_all(b"\n");
    let _ = stderr.flush();
}

/// Panic-free replacement for `println!` (see `write_stdout_line`).
macro_rules! outln {
    () => {
        $crate::write_stdout_line("")
    };
    ($($arg:tt)*) => {
        $crate::write_stdout_line(&format!($($arg)*))
    };
}

/// Panic-free replacement for `eprintln!` (see `write_stderr_line`).
macro_rules! errln {
    () => {
        $crate::write_stderr_line("")
    };
    ($($arg:tt)*) => {
        $crate::write_stderr_line(&format!($($arg)*))
    };
}

#[allow(unused_imports)]
pub(crate) use {errln, outln};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    liucast_log::init_from_env();
    liucast_log::install_panic_hook();
    liucast_log::info!(
        "app",
        "liucast {VERSION} start args={}",
        env::args().len().saturating_sub(1)
    );
    let code = match run(env::args().skip(1).collect()) {
        Ok(()) => {
            liucast_log::info!("app", "exit ok");
            ExitCode::SUCCESS
        }
        Err(error) => {
            liucast_log::error!("app", "exit error: {error}");
            errln!("liucast: {error}");
            ExitCode::FAILURE
        }
    };
    code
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
            outln!("liucast {VERSION}");
            Ok(())
        }
        [command] if command == "probe" => probe(),
        [command] if command == "codecs" => list_codecs(),
        [command] if command == "encoders" => list_encoders(),
        [command] if command == "capture" => list_capture(),
        [command, rest @ ..] if command == "diagnose" => diagnose::run(rest),
        [command] if command == "transports" => list_transports(),
        [command, rest @ ..] if command == "hw-probe" => hw_probe(rest),
        [command] if command == "platforms" => list_platforms(),
        [command, rest @ ..] if command == "platform" => platform_command(rest),
        [command, rest @ ..] if command == "preflight" => preflight::run(rest),
        [command, rest @ ..] if command == "widget" => widget_command(rest),
        [command, rest @ ..] if command == "replay" => replay_command(rest),
        [command, rest @ ..] if command == "graph" => graph_command(rest),
        [command] if command == "self-test" => self_test(None),
        #[cfg(target_os = "linux")]
        [command, primary, spare, output] if command == "gpu-recovery-test" => {
            record_live::gpu_recovery_test(primary, spare, output, None)
        }
        #[cfg(target_os = "linux")]
        [command, primary, spare, output, option, duration]
            if command == "gpu-recovery-test" && option == "--observe-device-error-ms" =>
        {
            record_live::gpu_recovery_test(
                primary,
                spare,
                output,
                Some(parse_number(duration, option)?),
            )
        }
        [command] if command == "runtime-test" => {
            let studio = liucast_blood::studio_lite_geometry(1440, 675, 150, [180, 220, 160])
                .map_err(|error| format!("runtime-test: Studio Lite geometry: {error}"))?;
            if studio.scale != 100
                || studio.logical != [1440, 675]
                || studio.canvas != [184, 239, 1032, 412]
            {
                return Err("runtime-test: unexpected Studio Lite geometry".into());
            }
            let luma = liucast_blood::studio_luma_scope(&[0, 15, 16, 255])
                .map_err(|error| format!("runtime-test: Studio Lite luma: {error}"))?;
            if luma != [2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1] {
                return Err("runtime-test: unexpected Studio Lite luma bins".into());
            }
            let fit = liucast_blood::studio_monitor_fit([200, 100], [1080, 1920])
                .map_err(|error| format!("runtime-test: Studio Lite monitor fit: {error}"))?;
            if fit.image != [72, 0, 56, 100] || fit.insets != [[2, 5], [5, 10]] {
                return Err("runtime-test: unexpected Studio Lite monitor fit".into());
            }
            let order = liucast_blood::dag_order(3, &[(2, 0), (0, 1)])
                .map_err(|error| format!("Blood DAG: {error:?}"))?;
            let pacing =
                liucast_blood::pace_video(30, 100, None).map_err(|error| error.to_string())?;
            if order != [2, 0, 1] || !pacing.accept || pacing.next_due_ns != 33_333_433 {
                return Err("runtime-test: unexpected Blood engine results".into());
            }
            let (order, reached) = liucast_blood::dag_reachability(
                &[false, false, true, false, false],
                &[(0, 1), (2, 1), (1, 4)],
            )
            .map_err(|error| format!("Blood graph reachability: {error:?}"))?;
            if order != [0, 2, 1, 3, 4] || reached != [false, true, true, false, true] {
                return Err("runtime-test: unexpected Blood graph reachability".into());
            }
            let plan = liucast_blood::dag_plan(&[10, 0, 17], &[(1, 0, 1), (2, 0, 0), (1, 2, 0)])
                .map_err(|error| format!("Blood DAG plan: {error:?}"))?;
            if !matches!(plan.as_slice(), [first, second, last]
                if first.node == 1 && first.inputs.is_empty()
                    && second.node == 2 && second.inputs.as_ref() == [0]
                    && last.node == 0 && last.inputs.as_ref() == [1, 0])
            {
                return Err("runtime-test: unexpected Blood DAG port slots".into());
            }
            let mut pixels = [[255, 0, 0, 255]];
            let program = widget_shader::compile("liucast", "invert; opacity 128")?;
            liucast_blood::shade_rgba(&program, &mut pixels).map_err(|error| error.to_string())?;
            if pixels != [[0, 255, 255, 128]] {
                return Err("runtime-test: unexpected Blood shader result".into());
            }
            let program =
                widget_shader::compile("wgsl", "fn shade(p: vec4f) -> vec4f { return p.bgra; }")?;
            liucast_blood::shade_rgba(&program, &mut pixels).map_err(|error| error.to_string())?;
            if pixels != [[255, 255, 0, 128]] {
                return Err("runtime-test: unexpected WGSL swizzle result".into());
            }
            liucast_blood::mask_rgba(2, &mut pixels, |_, _| 128)
                .map_err(|error| error.to_string())?;
            if pixels != [[255, 255, 0, 96]] {
                return Err("runtime-test: unexpected Blood mask result".into());
            }
            use liucast_blood::WidgetMetric::{Alert, Goal};
            let metrics = liucast_blood::widget_metrics(&[
                Goal {
                    value: u32::MAX,
                    target: u32::MAX,
                },
                Alert {
                    elapsed_ms: 800,
                    ttl_ms: 1000,
                },
                Alert {
                    elapsed_ms: 1000,
                    ttl_ms: 1000,
                },
            ])
            .map_err(|error| error.to_string())?;
            if metrics != [100, 127, 0] {
                return Err("runtime-test: unexpected Blood widget metrics".into());
            }
            let base = 1u64 << 32;
            let packets = [
                (base, true, true),
                (base + 900, false, false),
                (base + 700, true, true),
            ];
            let start = liucast_blood::replay_start(packets.into_iter(), 100, true)
                .map_err(|error| error.to_string())?;
            if start != Some(0) {
                return Err("runtime-test: unexpected Blood replay start".into());
            }
            use liucast_blood::WidgetEventTarget::{Chat, Goal as GoalEvent, Label};
            let targets = [
                (base, Chat),
                (base + 1, GoalEvent(base)),
                (base + 2, Label(base)),
                (base + 3, GoalEvent(base)),
                (base + 4, GoalEvent(0)),
            ];
            let keep = liucast_blood::widget_events(
                base,
                [GoalEvent(base)].into_iter(),
                targets.into_iter(),
            )
            .map_err(|error| error.to_string())?;
            if keep != [false, false, false, true, false] {
                return Err("runtime-test: unexpected Blood widget event selection".into());
            }
            let (height, raster) = liucast_blood::widget_raster(
                32,
                [1, 2, 3],
                Some(50),
                &[vec![[16, 0, 0, 0, 0, 0, 1]]],
            )
            .map_err(|error| error.to_string())?;
            let expected: Vec<_> = (0..38)
                .flat_map(|y| {
                    (0..32).map(move |x| {
                        if (7..9).contains(&y) && (6..8).contains(&x)
                            || (19..21).contains(&y) && (14..16).contains(&x)
                        {
                            3
                        } else if y < 3 || (26..32).contains(&y) && (6..16).contains(&x) {
                            2
                        } else {
                            1
                        }
                    })
                })
                .collect();
            if height != 38 || raster != expected {
                return Err("runtime-test: unexpected Blood widget raster".into());
            }
            let zoom = liucast_blood::studio_graph_zoom(100, -1, [90, 45], [3, -7])
                .map_err(|error| format!("runtime-test: graph zoom: {error}"))?;
            if zoom != (90, [-7, -12]) {
                return Err("runtime-test: unexpected graph zoom anchor".into());
            }
            let pan = liucast_blood::studio_graph_pointer(
                liucast_blood::GraphPointerTransform::Pan([-1, 1]),
                200,
                [11, 20],
                [10, 21],
            )
            .map_err(|error| format!("runtime-test: graph pointer: {error}"))?;
            if pan != [-2, 2] {
                return Err("runtime-test: unexpected graph pointer pan".into());
            }
            let panel = liucast_blood::studio_panel_resize(1, 960, 730)
                .map_err(|error| format!("runtime-test: panel resize: {error}"))?;
            if panel != 230 {
                return Err("runtime-test: unexpected panel width".into());
            }
            let mp4 = liucast_container::fmp4::parse_fmp4(
                b"\x00\x00\x00\x01ftyp\x00\x00\x00\x00\x00\x00\x00\x10\
                  \x00\x00\x00\x08moov\x00\x00\x00\x30moof\
                  \x00\x00\x00\x10mfhd\x00\x00\x00\x00\x00\x00\x00\x2a\
                  \x00\x00\x00\x18traf\x00\x00\x00\x10trun\x00\x00\x00\x00\x00\x00\x00\x01\
                  \x00\x00\x00\x00mdat",
            )
            .map_err(|error| format!("runtime-test: fMP4: {error}"))?;
            if mp4.truncated
                || !mp4.has_ftyp
                || !mp4.has_moov
                || !matches!(mp4.fragments.as_slice(), [fragment] if fragment.sequence_number == 42 && fragment.samples.len() == 1)
            {
                return Err("runtime-test: unexpected fMP4 box summary".into());
            }
            let movie = liucast_blood::mp4_movie_init(2)
                .map_err(|error| format!("runtime-test: fMP4 movie init: {error}"))?;
            let track = liucast_blood::mp4_track_init(9, [64, 36], 90_000, 3_000, true, [4, 100])
                .map_err(|error| format!("runtime-test: fMP4 track init: {error}"))?;
            if movie.1[26] != 2
                || track.tkhd[21] != 64 << 16
                || track.trex[5] != 3_000
                || track.media_prefix[18] != 116
            {
                return Err("runtime-test: unexpected fMP4 init metadata".into());
            }
            let sample =
                liucast_blood::mp4_sample_entry(true, *b"avc1", [64, 36], b"\0\0\0\x08avcC")
                    .map_err(|error| format!("runtime-test: fMP4 sample entry: {error}"))?;
            if sample[82..] != *b"\0\x18\xff\xff\0\0\0\x08avcC" {
                return Err("runtime-test: unexpected fMP4 sample entry".into());
            }
            let theme = liucast_blood::widget_theme(["#123abc", "#000000", "#ABCDeF"])
                .map_err(|error| error.to_string())?;
            if theme != [[0x12, 0x3a, 0xbc], [0; 3], [0xab, 0xcd, 0xef]] {
                return Err("runtime-test: unexpected Blood widget theme".into());
            }
            let profile = liucast_widget::reactive::Profile::parse(
                r##"{"schema_version":1,"theme":{"foreground":"#ffffff","background":"#101010","accent":"#2200ff"},"nodes":[{"node":4294967297,"kind":"alert","x":0,"y":0,"width":90,"ttl_ms":500},{"node":1,"kind":"goal","x":0,"y":0,"width":90,"target":10}]}"##,
            )
            .map_err(|error| format!("runtime-test: widget profile: {error}"))?;
            if !matches!(profile.definitions(), [goal, alert] if goal.node == 1 && alert.node == 4294967297)
            {
                return Err("runtime-test: unexpected widget profile order".into());
            }
            let sources = [
                [None; 2],
                [None; 2],
                [None; 2],
                [Some(0), Some(2)],
                [Some(3), Some(2)],
                [Some(1), None],
            ];
            let branch =
                liucast_blood::widget_branch(4, &sources).map_err(|error| error.to_string())?;
            if branch != [true, false, true, true, true, false] {
                return Err("runtime-test: unexpected Blood widget branch".into());
            }
            self_test(None)?;
            outln!(
                "runtime-test: ok {} {} (Blood Studio Lite/DAG/pacing/shader/mask/replay/widgets, synthetic MKV)",
                std::env::consts::OS,
                std::env::consts::ARCH
            );
            Ok(())
        }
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
        [command, rest @ ..] if command == "video-smoke" => video_smoke(rest),
        [command, rest @ ..] if command == "auth-url" => auth_url(rest),
        [command, rest @ ..] if command == "auth-token" => auth_token(rest),
        [command, rest @ ..] if command == "chat" => chat_command(rest),
        [command, rest @ ..] if command == "ui" => ui_command(rest),
        [unknown, ..] => Err(format!("unknown command `{unknown}`; run `liucast --help`")),
    }
}

fn print_help() {
    outln!(
        "LiuCast {VERSION} — portable Blood/Rust media architecture\n\
\n\
Usage:\n\
  liucast probe                 Inspect target, GPU, Blood and capabilities\n\
  liucast codecs                List codecs, profiles and generated headers\n\
  liucast encoders              List encoder backends and live/detected state\n\
  liucast capture               List capture backends and live/detected state
  liucast diagnose [--cycles N] [--watch] [--mock NAME]
                                 [--snapshot PATH] [--portal-session]
                                 Repeatable peripheral/display/audio/GPU probe\n\
  liucast transports            List RTMP/RTMPS/SRT/WHIP availability\n\
  liucast hw-probe [--refresh] [--json] [--apply]\n\
  liucast hw-probe [--cache PATH] [--select-composition PCI]\n\
                                 [--select-encoder PCI]\n\
                                 Probe GPUs, cache profile and recommend outputs\n\
  liucast platforms             List platform connectors and API requirements\n\
  liucast platform validate --platform P --stream-key KEY [--ingest URL]\n\
                                 [--vertical] [--credential-id ID]\n\
                                 [--allow-synthetic] (test-only RAW override)\n\
  liucast platform save-key --platform P (--stream-key KEY | --stream-key-stdin)\n\
                                 [--keyring-service NAME]\n\
                                 Store the stream key in the system keyring\n\
                                 (--stream-key-stdin reads one line from stdin;\n\
                                 the value is never echoed)\n\
  liucast platform plan ...     Build an output config without connecting
  liucast preflight --platform P [--ingest rtmps://...]\n\
                                 Validate VA-API Verified encoder, PipeWire/ALSA,\n\
                                 resolution/bitrate/IDR, TLS 1.3 handshake and\n\
                                 keyring credentials before emitting\n\
  liucast preflight --profile widgets --graph PATH --widgets PATH [--widget-events PATH]\n\
  liucast preflight --profile assets --lut PATH\n\
  liucast widget layout --output PATH\n\
  liucast widget mock [--layout PATH]\n\
  liucast widget snap --layout PATH --widget ID --canvas ID --x X --y Y\n\
                                 Manage/mock widget layouts and drag snapping\n\
  liucast replay test --output PATH\n\
                                 Export a keyframe-aligned replay clip\n\
  liucast graph list-presets    List built-in graph presets\n\
  liucast graph preset NAME --output PATH.lcg\n\
                                 Write a graph preset as .lcg (LIUCAST-GRAPH 2)\n\
  liucast graph validate PATH   Validate a .lcg, legacy JSON v1 or typed DAG archive\n\
  liucast graph migrate IN [--output OUT]\n\
                                 Migrate legacy JSON v1 to .lcg v2\n\
  liucast self-test [--output P]\n\
  liucast runtime-test           Check native Blood kernels and a synthetic MKV\n\
  liucast gpu-recovery-test PRIMARY_DRM SPARE_DRM NEW_MKV (Linux; inject encoder error)\n\
                             [--observe-device-error-ms N] Wait for a real encoder error instead\n\
                                 Write and parse a synthetic MKV\n\
  liucast record --synthetic [options]\n\
                                 Run the synthetic capture/encoder/muxer path\n\
  liucast record-live [options] Real 10s Linux recording: portal/PipeWire video,
                                 ALSA audio, VA-API H.264 + AAC-LC (or PCM) audio, MKV + stats
  liucast vaapi-smoke [options]  Encode 60-120 real H.264/H.265/AV1 frames to MKV on VA-API\n\
  liucast video-smoke      Compose 16:9 + 9:16 canvases from one synthetic source,
                                 convert both to NV12 and verify determinism\n\
  liucast auth-url --provider P --client-id ID [--redirect-uri URI] [--scope S]\n\
                                 Build an OAuth PKCE authorization URL\n\
  liucast auth-token --provider P --client-id ID\n\
                                 (--code CODE --verifier V | --refresh-token R)
                                 Exchange tokens over verified TLS into keyring
  liucast chat --platform twitch|youtube [--user LOGIN --channel CANAL]
                                 [--live-chat-id ID] [--token TOKEN] [--raw-irc]
                                 [--duration-ms N] [--dry-run] [--widget-events PATH]
                                 Read live chat/alerts; optionally publish a rolling widget feed
                                 (--token falls back to the OAuth keyring)
  liucast ui [--workspace NAME] [--headless] [--mock] [--duration-ms N]
                                 Open the native X11/Win32 node workspace.
                                 Tab searches, wheel zooms, middle drag pans,
                                 Ctrl+G groups, Ctrl+S saves layout, F6 cuts,
                                 F5 records MKV on supported hosts. Named
                                 workspaces save independent geometry and PREVIEW drafts.
                                 --headless --duration-ms runs a render and RSS
                                 stability loop without a window or capture
  liucast ui --blood-design [--headless] [--duration-ms N]
                                 [--twitch-client-id PUBLIC_ID]
                                 [--youtube-client-id PUBLIC_ID]
                                 Independent Blood design with engine-backed
                                 PREVIEW/PROGRAM, CUT, nodes and local recording.
                                 Headless does not open capture or network.
                                 F1 setup, F2 OAuth (registered public client),
                                 F3 key details, F4 LUT; emit uses the local
                                 RTMPS pipeline when a Live output is ready.
                                 Tab catalog, +/- zoom, h/l pan, b bypass,
                                 Ctrl+Z/Y history, Ctrl+S save, Esc close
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
  --video-source auto|portal|pipewire|drm|synthetic
  --pipewire-target NODE        PipeWire node id/name for --video-source pipewire
  --audio-device NAME           ALSA PCM name (default: default)
  --audio-capture alsa|synthetic
                                 Audio capture backend (default: alsa)
  --sample-rate N --channels N  Audio format (default: 48000 Hz, 2 channels)
  --audio-codec aac|pcm          Audio codec (default: aac; opus/flac are contract only)
  --audio-bitrate N             AAC-LC CBR bitrate in bps (default: 160000, 16000..=320000)
  --width N --height N          Force target dimensions (default: native portal size)
  --dual-output PATH            Second MKV (9:16) recorded in parallel
  --dual-width N --dual-height N
                                 Portrait canvas size (default: 1080x1920)
  --dual-bitrate N              Portrait video CBR kbps (default: 6000)
  --device PATH                 VA-API DRM render node (default: auto-detect)
  --fallback-device PATH        Pre-open a second VA-API device for compatible H.264 recovery
  --simulcast                   Publish the same H.264/AAC-LC to Twitch and YouTube over RTMPS
  --require-simulcast-delivery   Finalize MKV, then require audio and video on one connection per destination
  --queue-capacity N            liucast-stream queue capacity (default: 2048)\n\
  --graph PATH                  Load a .lcg graph preset (must keep output nodes 4 and 6)\n\
  --widgets PATH                Reload a widget profile for the overlay wired to output 4\n\
  --widget-events PATH          Read a rolling, atomically replaced events document\n\
  --lut PATH                    Apply a .cube LUT (1D or 3D, validated at parse)\n\
  --lut-intensity N             LUT strength 0..=100 (%)\n\
  --lut-space-in log|rec709     LUT input space (default rec709)\n\
  --lut-space-out log|rec709    LUT output space (default rec709)\n\
  --lut-order antes|despues     LUT before (default) or after TRAMA/RUIDO\n\
  --lut-tetra si|no             Tetrahedral (default) or trilinear LUT interp.\n\
  --chroma-key green|blue|#RRGGBB\n                                 Enable chroma key with the given key color\n\
  --key-similarity N            Key tolerance 0..=100 (default 40)\n\
  --key-smoothness N            Edge feather 0..=100 (default 20)\n\
  --key-spill N                 Spill suppression 0..=100 (default 80)\n\
  --key-luma-preserve N         Spill luma preservation 0..=100 (default 50)\n\
  --key-clip-black N            Matte clip low 0..=255 (default 0)\n\
  --key-clip-white N            Matte clip high 0..=255 (default 255)\n\
  --key-mask-view si|no         Show the matte instead of the keyed frame\n\
  --luma-key si|no              Add the luma key stage to the chroma key\n\
  --luma-threshold N            Luma key threshold 0..=100 (default 30)\n\
  --transfer sdr|pq|hlg         Output transfer metadata (default sdr)\n\
  --colorspace bt709|bt2020     Output color matrix (default bt709)\n\
  --range limitado|completo     Output color range (default limitado)\n\
  --dither si|no                Bayer dither in the RGB->NV12 conversion\n\
  --noise si|no                 Subtle noise in the RGB->NV12 conversion\n\
  --bayer 4x4|8x8               Bayer pattern size (default 4x4)\n\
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
  --codec h264|hevc|av1         Codec to encode (default: h264)\n\
\n\
Without a live native encoder, compressed codecs fail explicitly; they are
never replaced by a fake stream. RAW/PCM plus the internal AAC-LC audio encoder
are the live reference paths.\n"
    );
}

fn probe() -> Result<(), String> {
    let target = liucast_sys::target_info();
    outln!(
        "target: {} ({}/{})",
        target.triple(),
        target.os.as_str(),
        target.arch.as_str()
    );

    match liucast_sys::detect_gpus() {
        Ok(gpus) if gpus.is_empty() => outln!("gpu: none detected"),
        Ok(gpus) => {
            for gpu in gpus {
                outln!(
                    "gpu: {} {:04x}:{:04x} driver={}",
                    gpu.vendor,
                    gpu.vendor_id,
                    gpu.device_id,
                    gpu.driver.as_deref().unwrap_or("unknown")
                );
            }
        }
        Err(error) => outln!("gpu: unavailable ({error})"),
    }

    match liucast_blood::roundtrip(b"liucast") {
        Ok(response) => outln!(
            "blood: round-trip ok ({})",
            String::from_utf8_lossy(&response)
        ),
        Err(error) => outln!("blood: unavailable ({error})"),
    }
    outln!("capture: synthetic is live; native backends are probed by `liucast capture`");
    outln!("encoder: raw/PCM is live; compressed backends are probed by `liucast encoders`");
    outln!("transport: RTMP is live; RTMPS/SRT/WHIP states are shown by `liucast transports`");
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
            Ok(config) => outln!(
                "video/{}: profile={} private={} header={} codec={}",
                codec_name(Codec::Video(codec)),
                config.video.as_ref().unwrap().profile.name(),
                config.codec_private.len(),
                config.bitstream_header.len(),
                config.codec_string()
            ),
            Err(error) => outln!("video/{}: error ({error})", codec_name(Codec::Video(codec))),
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
            Ok(config) => outln!(
                "audio/{}: private={} header={} codec={}",
                codec_name(Codec::Audio(codec)),
                config.codec_private.len(),
                config.bitstream_header.len(),
                config.codec_string()
            ),
            Err(error) => outln!("audio/{}: error ({error})", codec_name(Codec::Audio(codec))),
        }
    }
    Ok(())
}

fn list_encoders() -> Result<(), String> {
    for info in EncoderRegistry::platform().backends() {
        outln!(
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
        outln!(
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
        outln!(
            "transport/{:?}: {:?} — {}",
            status.protocol,
            status.availability,
            status.reason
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
        outln!(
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
        outln!("applied profiles: {count}");
        for output in &controller.profile().outputs {
            outln!(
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
    outln!(
        "hw-profile: {} (cache: {} — {})",
        profile.probe_id,
        profile.cache.state.as_str(),
        profile.cache.reason
    );
    for gpu in &profile.gpus {
        outln!(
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
            outln!(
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
    outln!(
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
        outln!(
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
    for verification in &profile.recommendation.smoke_verifications {
        outln!(
            "  verified {} {} device={} frames={}",
            verification.codec.name(),
            verification.profile.name(),
            verification.device,
            verification.frames
        );
    }
    for warning in &profile.recommendation.warnings {
        outln!("warning: {warning}");
    }
}

fn list_platforms() -> Result<(), String> {
    for descriptor in PlatformRegistry::new().descriptors() {
        outln!(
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

/// Resolves the stream key from either `--stream-key VALUE` (kept for
/// compatibility) or `--stream-key-stdin` (recommended: the key never appears
/// in the process argument list, shell history or `ps` output).
fn resolve_stream_key<R>(
    flag_value: Option<String>,
    read_stdin: bool,
    reader: R,
) -> Result<String, String>
where
    R: FnOnce() -> Result<String, String>,
{
    match (flag_value, read_stdin) {
        (Some(value), false) => Ok(value),
        (None, true) => reader(),
        (Some(_), true) => Err("use --stream-key or --stream-key-stdin, not both".into()),
        (None, false) => Err("--stream-key or --stream-key-stdin is required".into()),
    }
}

fn read_stream_key_from_stdin() -> Result<String, String> {
    use std::io::BufRead as _;
    let mut line = String::new();
    let stdin = std::io::stdin();
    let read = stdin
        .lock()
        .read_line(&mut line)
        .map_err(|error| format!("no se pudo leer la clave de stdin: {error}"))?;
    if read == 0 {
        return Err("stdin estaba vacio; no se guardo ninguna clave".into());
    }
    let key = line.trim_end_matches(['\r', '\n']).to_string();
    if key.trim().is_empty() {
        return Err("la clave de stdin esta vacia; no se guardo ninguna clave".into());
    }
    Ok(key)
}

fn platform_command(arguments: &[String]) -> Result<(), String> {
    let action = arguments.first().map(String::as_str).unwrap_or("list");
    if action == "list" {
        return list_platforms();
    }
    if action != "validate" && action != "plan" && action != "save-key" {
        return Err("platform command must be list, validate, plan or save-key".into());
    }
    let mut platform = None;
    let mut ingest = None;
    let mut stream_key = None;
    let mut key_stdin = false;
    let mut credential_id = None;
    let mut keyring_service = preflight::DEFAULT_KEYRING_SERVICE.to_string();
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
            "--stream-key-stdin" => key_stdin = true,
            "--credential-id" => {
                index += 1;
                credential_id = Some(
                    arguments
                        .get(index)
                        .ok_or_else(|| "missing --credential-id value".to_string())?
                        .clone(),
                );
            }
            "--keyring-service" => {
                index += 1;
                keyring_service = arguments
                    .get(index)
                    .ok_or_else(|| "missing --keyring-service value".to_string())?
                    .clone();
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
    if action == "save-key" {
        let stream_key = resolve_stream_key(stream_key, key_stdin, read_stream_key_from_stdin)?;
        let store = SystemSecretStore::new(keyring_service.clone());
        PlatformCredentialStore::new(store)
            .save(platform, &stream_key)
            .map_err(|error| format!("no se pudo guardar la clave en el llavero: {error}"))?;
        outln!(
            "clave guardada en el llavero (servicio {}, plataforma {}, valor oculto)",
            keyring_service,
            platform.name()
        );
        return Ok(());
    }
    let descriptor = platform.descriptor();
    let ingest_url = ingest.unwrap_or_else(|| descriptor.default_ingest_url.to_string());
    let stream_key = resolve_stream_key(stream_key, key_stdin, read_stream_key_from_stdin)?;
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
        outln!("warning: {warning}");
    }
    for action in &report.required_actions {
        outln!("action: {action}");
    }
    for error in &report.errors {
        outln!("error: {error}");
    }
    if !report.ok {
        return Err("platform validation failed".into());
    }
    if action == "plan" {
        let plan = connector
            .build_plan(&request)
            .map_err(|error| error.to_string())?;
        outln!(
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
        outln!("validation: ok");
    }
    if descriptor.api_access == ApiAccess::RequiresApproval {
        outln!("note: platform access requires approval; no live API is assumed");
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
        outln!(
            "note: TikTok live API/scopes require approved access; availability is not assumed."
        );
    }
    outln!("{url}");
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
        outln!("note: TikTok live access requires approved scopes.");
    }
    outln!(
        "auth-token: ok provider={} token_type={} expires_in={:?} refresh={} stored=keyring",
        provider.name(),
        tokens.token_type,
        tokens.expires_in,
        tokens.refresh_token.is_some()
    );
    Ok(())
}

fn chat_command(arguments: &[String]) -> Result<(), String> {
    let mut platform: Option<String> = None;
    let mut user: Option<String> = None;
    let mut channel: Option<String> = None;
    let mut live_chat_id: Option<String> = None;
    let mut token: Option<String> = None;
    let mut raw_irc = false;
    let mut dry_run = false;
    let mut connector_id: u64 = 1;
    let mut duration_ms: u64 = 60_000;
    let mut widget_events = None;
    let mut index = 0;
    while index < arguments.len() {
        let option = arguments[index].as_str();
        match option {
            "--raw-irc" => {
                raw_irc = true;
                index += 1;
                continue;
            }
            "--dry-run" => {
                dry_run = true;
                index += 1;
                continue;
            }
            _ => {}
        }
        let value = arguments
            .get(index + 1)
            .ok_or_else(|| format!("missing {option} value"))?;
        match option {
            "--platform" => platform = Some(value.to_ascii_lowercase()),
            "--user" => user = Some(value.clone()),
            "--channel" => channel = Some(value.clone()),
            "--live-chat-id" => live_chat_id = Some(value.clone()),
            "--token" => token = Some(value.clone()),
            "--connector-id" => connector_id = parse_number(value, "--connector-id")?,
            "--duration-ms" => duration_ms = parse_number(value, "--duration-ms")?,
            "--widget-events" => widget_events = Some(PathBuf::from(value)),
            other => return Err(format!("unknown chat option `{other}`")),
        }
        index += 2;
    }
    let platform = platform.ok_or_else(|| "--platform twitch|youtube is required".to_string())?;
    if duration_ms == 0 {
        return Err("--duration-ms must be greater than zero".into());
    }
    let mut widget_feed = None;
    let mut publish = |events: &[liucast_widget::WidgetEvent]| -> Result<(), String> {
        if let Some(path) = widget_events.as_deref() {
            if events.is_empty() {
                return Ok(());
            }
            if widget_feed.is_none() {
                widget_feed = Some(if path.try_exists().map_err(|error| error.to_string())? {
                    widget_runtime::load_events(path)?
                } else {
                    liucast_widget::reactive::EventBatch::default()
                });
            }
            if let Some(feed) = &mut widget_feed {
                if feed
                    .append_live(events)
                    .map_err(|error| error.to_string())?
                {
                    let text = feed.to_json().map_err(|error| error.to_string())?;
                    replace_ui_layout(path, &text)
                        .map_err(|error| format!("widget feed {}: {error}", path.display()))?;
                }
            }
        }
        Ok(())
    };
    match platform.as_str() {
        "twitch" => {
            let user =
                user.ok_or_else(|| "--user LOGIN is required for Twitch chat".to_string())?;
            let channel =
                channel.ok_or_else(|| "--channel CANAL is required for Twitch chat".to_string())?;
            if dry_run {
                outln!(
                    "chat: dry-run twitch user={} channel={} transport={} duration_ms={} connector_id={} token={} (sin sesion de red)",
                    user,
                    channel,
                    if raw_irc {
                        "irc.chat.twitch.tv:6697 (TLS 1.3)"
                    } else {
                        "wss://irc-ws.chat.twitch.tv:443 (TLS 1.3)"
                    },
                    duration_ms,
                    connector_id,
                    liucast_log::secret_presence(token.as_deref())
                );
                outln!(
                    "chat: note: Twitch chat has not been validated against a live server in tests"
                );
                return Ok(());
            }
            let token = resolve_chat_token(token, OAuthProvider::Twitch)?;
            let config = liucast_platform::twitch_chat::TwitchChatConfig::new(token, user, channel)
                .with_connector_id(connector_id);
            let timeout = Duration::from_secs(10);
            let mut client = if raw_irc {
                liucast_platform::twitch_chat::TwitchChatClient::connect_raw_tls(config, timeout)
            } else {
                liucast_platform::twitch_chat::TwitchChatClient::connect_system(config, timeout)
            }
            .map_err(|error| error.to_string())?;
            let deadline = Instant::now() + Duration::from_millis(duration_ms);
            while Instant::now() < deadline {
                let poll = client.poll().map_err(|error| error.to_string())?;
                for event in &poll.events {
                    print_chat_event(event);
                }
                publish(&poll.events)?;
                if poll.reconnect_requested {
                    outln!("chat: servidor Twitch pidio reconectar; reconectando");
                    client.reconnect().map_err(|error| error.to_string())?;
                    continue;
                }
                if poll.closed {
                    return Err("Twitch chat connection closed".into());
                }
                if poll.events.is_empty() {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            let _ = client.part();
            Ok(())
        }
        "youtube" => {
            if user.is_some() || channel.is_some() {
                return Err(
                    "--user/--channel are Twitch options; use --live-chat-id for YouTube".into(),
                );
            }
            let live_chat_id = live_chat_id
                .ok_or_else(|| "--live-chat-id ID is required for YouTube chat".to_string())?;
            if dry_run {
                outln!(
                    "chat: dry-run youtube live_chat_id={} polling=liveChatMessages.list duration_ms={} connector_id={} token={} (sin sesion de red)",
                    live_chat_id,
                    duration_ms,
                    connector_id,
                    liucast_log::secret_presence(token.as_deref())
                );
                outln!(
                    "chat: note: YouTube liveChatMessages has not been validated against the live API in tests"
                );
                return Ok(());
            }
            let token = resolve_chat_token(token, OAuthProvider::YouTube)?;
            let config =
                liucast_platform::youtube_chat::YouTubeChatConfig::new(token, live_chat_id)
                    .with_connector_id(connector_id);
            let mut client =
                liucast_platform::youtube_chat::YouTubeChatClient::connect_system(config)
                    .map_err(|error| error.to_string())?;
            let deadline = Instant::now() + Duration::from_millis(duration_ms);
            while Instant::now() < deadline {
                let poll = client.poll_once().map_err(|error| error.to_string())?;
                for event in &poll.events {
                    print_chat_event(event);
                }
                publish(&poll.events)?;
                if poll.offline {
                    outln!("chat: YouTube chat offline");
                    break;
                }
                if poll.quota_limited {
                    errln!(
                        "chat: YouTube quota/rate limit; esperando {} ms",
                        poll.polling_interval_ms
                    );
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                let wait = Duration::from_millis(poll.polling_interval_ms).min(remaining);
                if wait.is_zero() {
                    break;
                }
                std::thread::sleep(wait);
            }
            Ok(())
        }
        "tiktok" => Err(
            "TikTok live chat access requires approval and no official API session is opened; \
             use the local unofficial bridge (liucast_platform::tiktok_bridge) instead"
                .into(),
        ),
        other => Err(format!(
            "--platform must be twitch, youtube or tiktok (got `{other}`)"
        )),
    }
}

fn resolve_chat_token(token: Option<String>, provider: OAuthProvider) -> Result<String, String> {
    if let Some(token) = token {
        if token.trim().is_empty() {
            return Err("--token must not be empty".into());
        }
        return Ok(token);
    }
    let store = OAuthTokenStore::new(
        SystemSecretStore::new(format!("org.liucast.oauth.{}", provider.name())),
        provider,
    );
    let tokens = store
        .load()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| {
            format!(
                "no OAuth token in keyring for {}; run `liucast auth-token ...` or pass --token",
                provider.name()
            )
        })?;
    Ok(tokens.access_token)
}

fn print_chat_event(event: &liucast_widget::WidgetEvent) {
    use liucast_widget::WidgetPayload;
    match &event.payload {
        WidgetPayload::Chat(chat) => {
            outln!("[CHAT] {}: {}", chat.author, chat.text);
        }
        WidgetPayload::Alert(alert) => {
            outln!(
                "[ALERTA] {} {}: {}",
                alert.kind,
                alert.username,
                alert.message
            );
        }
        WidgetPayload::Donation(donation) => {
            outln!(
                "[DONACION] {} {} {}: {}",
                donation.username,
                donation.amount_cents,
                donation.currency,
                donation.message
            );
        }
        _ => {}
    }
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
            outln!("widget layout: {output}");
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
            outln!(
                "widget mock: {} events, {} widgets, no network",
                published,
                canvas.layout().widgets.len()
            );
            for event in events {
                outln!(
                    "  #{} {:?} {:?}: {:?}",
                    event.sequence,
                    event.origin,
                    event.kind,
                    event.payload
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
            outln!(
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

fn graph_command(arguments: &[String]) -> Result<(), String> {
    let usage = "usage: liucast graph list-presets | preset NAME --output PATH | validate PATH | migrate INPUT [--output PATH]";
    match arguments {
        [action] if action == "list-presets" => {
            for name in liucast_graph::preset_catalog() {
                let graph = Graph::preset(name).map_err(|error| error.to_string())?;
                let outputs = graph
                    .nodes
                    .iter()
                    .filter(|node| node.kind.is_output())
                    .count();
                outln!(
                    "{name}: {} nodos, {} cables, {outputs} salidas",
                    graph.nodes.len(),
                    graph.edges.len()
                );
            }
            Ok(())
        }
        [action, name, option, path] if action == "preset" && option == "--output" => {
            let graph = Graph::preset(name).map_err(|error| error.to_string())?;
            let text = graph.to_lcg().map_err(|error| error.to_string())?;
            write_graph_file(Path::new(path), &text)?;
            outln!("preset {name} -> {path}");
            Ok(())
        }
        [action, path] if action == "validate" => {
            let text =
                std::fs::read_to_string(path).map_err(|error| format!("read {path}: {error}"))?;
            use liucast_graph::realtime::macros::Archive;
            if Archive::has_header(&text) {
                let (archive, plan) = Archive::decode(&text).map_err(|error| error.to_string())?;
                outln!(
                    "DAG tipado OK: {} macros, {} pasos expandidos",
                    archive.definitions.len(),
                    plan.steps().len()
                );
                return Ok(());
            }
            let graph = Graph::from_lcg(&text).map_err(|error| error.to_string())?;
            let plan = graph.validate().map_err(|error| error.to_string())?;
            outln!(
                "grafo OK: {} nodos, {} cables, {} pasos",
                graph.nodes.len(),
                graph.edges.len(),
                plan.order.len()
            );
            Ok(())
        }
        [action, input] if action == "migrate" => {
            let text =
                std::fs::read_to_string(input).map_err(|error| format!("read {input}: {error}"))?;
            let graph = Graph::from_lcg(&text).map_err(|error| error.to_string())?;
            let migrated = graph.to_lcg().map_err(|error| error.to_string())?;
            print!("{migrated}");
            Ok(())
        }
        [action, input, option, path] if action == "migrate" && option == "--output" => {
            let text =
                std::fs::read_to_string(input).map_err(|error| format!("read {input}: {error}"))?;
            let graph = Graph::from_lcg(&text).map_err(|error| error.to_string())?;
            let migrated = graph.to_lcg().map_err(|error| error.to_string())?;
            write_graph_file(Path::new(path), &migrated)?;
            outln!("migrado -> {path}");
            Ok(())
        }
        _ => Err(usage.into()),
    }
}

fn write_graph_file(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
    }
    std::fs::write(path, text).map_err(|error| format!("write {}: {error}", path.display()))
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
    outln!(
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
                    "videotoolbox" => Some(EncoderBackendKind::VideoToolbox),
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
    outln!(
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
    codec: VideoCodec,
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
        codec: VideoCodec::H264,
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
            "--codec" => options.codec = parse_smoke_codec(value)?,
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

fn parse_smoke_codec(value: &str) -> Result<VideoCodec, String> {
    match value {
        "h264" | "avc" => Ok(VideoCodec::H264),
        "hevc" | "h265" => Ok(VideoCodec::H265),
        "av1" => Ok(VideoCodec::Av1),
        _ => Err("vaapi-smoke --codec must be h264, hevc or av1".into()),
    }
}

fn video_smoke(arguments: &[String]) -> Result<(), String> {
    if let Some(option) = arguments.first() {
        return Err(format!("unknown video-smoke option `{option}`"));
    }
    let source = synthetic_smoke_frame(1280, 720);
    let landscape = liucast_video::CompositeConfig::landscape_1080p();
    let portrait = liucast_video::CompositeConfig::portrait_1080x1920();
    let overlay = liucast_video::Overlay::new(synthetic_smoke_frame(160, 160), 24, 24, 200);
    let first = liucast_video::compose_dual(
        &source,
        landscape,
        portrait,
        std::slice::from_ref(&overlay),
        &[],
    )
    .map_err(|error| format!("video-smoke compose failed: {error}"))?;
    let second = liucast_video::compose_dual(
        &source,
        landscape,
        portrait,
        std::slice::from_ref(&overlay),
        &[],
    )
    .map_err(|error| format!("video-smoke compose failed: {error}"))?;
    if first.landscape_nv12 != second.landscape_nv12 || first.portrait_nv12 != second.portrait_nv12
    {
        return Err("video-smoke detected non-deterministic composition".into());
    }
    let backend = liucast_video::pixel_backend();
    outln!(
        "video-smoke: backend={} landscape={}x{} nv12={} checksum={:016x} portrait={}x{} nv12={} checksum={:016x}",
        backend.name(),
        first.landscape.width,
        first.landscape.height,
        first.landscape_layout.total,
        fnv1a64(&first.landscape_nv12),
        first.portrait.width,
        first.portrait.height,
        first.portrait_layout.total,
        fnv1a64(&first.portrait_nv12),
    );
    outln!("video-smoke: deterministic=yes color=bt709-limited dither=off noise=off");
    Ok(())
}

fn synthetic_smoke_frame(width: u32, height: u32) -> liucast_codec::RawVideoFrame {
    let stride = width as usize * 4;
    let mut data = vec![0_u8; stride * height as usize];
    for y in 0..height {
        for x in 0..width {
            let offset = y as usize * stride + x as usize * 4;
            data[offset] = (x * 255 / width.max(1)) as u8;
            data[offset + 1] = (y * 255 / height.max(1)) as u8;
            data[offset + 2] = ((x + y) * 255 / (width + height).max(1)) as u8;
            data[offset + 3] = 255;
        }
    }
    liucast_codec::RawVideoFrame {
        width,
        height,
        format: liucast_codec::PixelFormat::Rgba8,
        stride,
        pts: 0,
        dts: 0,
        timebase_num: 1,
        timebase_den: 60,
        data,
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(target_os = "linux")]
fn vaapi_smoke(arguments: &[String]) -> Result<(), String> {
    use liucast_codec::EncodedPacket;
    use liucast_encoder::{EncoderBackend as _, RateControl, VaapiBackend};

    let options = parse_vaapi_smoke_options(arguments)?;
    let codec = options.codec;
    let codec_label = Codec::Video(codec).name();
    let output = options.output.clone().unwrap_or_else(temporary_output);
    let mut video = VideoParameters::new(
        codec,
        options.width,
        options.height,
        FrameRate::fps(options.fps),
    );
    video.profile = liucast_codec::VideoProfile::for_codec(codec);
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
    if !backend.info().supports(Codec::Video(codec)) {
        let reason = backend.info().reason;
        return Err(format!(
            "VA-API {codec_label} encoding is not available on this device — no fallback is substituted{}",
            if reason.trim().is_empty() {
                String::new()
            } else {
                format!(": {reason}")
            }
        ));
    }
    let mut session = backend
        .open(&settings)
        .map_err(|error| format!("VA-API {codec_label} session failed: {error}"))?;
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
            if packet.codec != Codec::Video(codec)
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
            validate_annex_b_packet(codec, &packet.data, expected_keyframe, frame_index as usize)?;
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
        validate_annex_b_packet(codec, &packet.data, packet.keyframe, packets)?;
        encoded_bytes += packet.data.len();
        packets += 1;
        encoded_packets.push(packet);
    }
    // The codec configuration must describe the parameter sets the driver
    // actually emitted in the IDR access unit, not the synthetic ones used
    // for configuration.
    let config = match &first_keyframe {
        Some(keyframe) => match codec {
            VideoCodec::H264 => {
                liucast_codec::video::h264_config_from_keyframe(video.clone(), &keyframe.data)
                    .map_err(|error| error.to_string())?
            }
            VideoCodec::H265 => {
                liucast_codec::video::h265_config_from_keyframe(video.clone(), &keyframe.data)
                    .map_err(|error| error.to_string())?
            }
            _ => CodecConfig::video(video.clone()).map_err(|error| error.to_string())?,
        },
        None => CodecConfig::video(video.clone()).map_err(|error| error.to_string())?,
    };
    let expected_codec_id = match codec {
        VideoCodec::H264 => "V_MPEG4/ISO/AVC",
        VideoCodec::H265 => "V_MPEGH/ISO/HEVC",
        VideoCodec::Av1 => "V_AV1",
        VideoCodec::Vp9 => "V_VP9",
        VideoCodec::RawRgba => "V_UNCOMPRESSED",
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
        || parsed.tracks[0].codec_id != expected_codec_id
        || parsed.tracks[0].codec_private != config.codec_private
    {
        return Err(format!(
            "VA-API MKV track header does not match {codec_label} configuration"
        ));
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
        validate_mkv_block(codec, &block.data, expected_keyframe, frame_index)?;
    }
    let video_profile = liucast_codec::VideoProfile::for_codec(codec);
    let selected_device = backend
        .selected_device()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "auto".into());
    liucast_hw_probe::record_smoke_verification(
        Codec::Video(codec),
        video_profile,
        &selected_device,
        options.frames,
    )
    .map_err(|error| format!("cannot record hw-probe verification: {error}"))?;
    outln!(
        "hw-probe: marked {} {} Verified (device={}, frames={})",
        codec_label,
        video_profile.name(),
        selected_device,
        options.frames
    );
    outln!(
        "vaapi-smoke: ok (codec={} profile={} encoder={} device={} {}x{}@{} CBR {} kbps, frames={}, keyframes={}, packets={}, encoded={} bytes, mkv={} bytes, duration={:?}, mkv_duration_ms={})",
        codec_label,
        video_profile.name(),
        backend.info().kind.name(),
        selected_device,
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
    outln!("mkv: {}", output.display());
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn vaapi_smoke(arguments: &[String]) -> Result<(), String> {
    let _ = parse_vaapi_smoke_options(arguments)?;
    Err("VA-API encoding is available only on Linux".into())
}

#[cfg(target_os = "linux")]
fn validate_annex_b_packet(
    codec: VideoCodec,
    data: &[u8],
    keyframe: bool,
    frame_index: usize,
) -> Result<Vec<u8>, String> {
    match codec {
        VideoCodec::H264 => validate_annex_b_h264(data, keyframe, frame_index),
        VideoCodec::H265 => validate_annex_b_hevc(data, keyframe, frame_index),
        other => Err(format!(
            "VA-API {} Annex-B validation is not available",
            Codec::Video(other).name()
        )),
    }
}

#[cfg(target_os = "linux")]
fn validate_annex_b_h264(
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
fn validate_annex_b_hevc(
    data: &[u8],
    keyframe: bool,
    frame_index: usize,
) -> Result<Vec<u8>, String> {
    let nals = liucast_codec::bitstream::split_annex_b(data)
        .map_err(|error| format!("invalid HEVC Annex-B at frame {frame_index}: {error}"))?;
    let mut types = Vec::new();
    for nal in nals {
        if nal.len() < 2 {
            return Err(format!("truncated HEVC NAL header at frame {frame_index}"));
        }
        if nal[0] & 0x80 != 0 {
            return Err(format!(
                "forbidden_zero_bit set in HEVC NAL at frame {frame_index}"
            ));
        }
        let kind = (nal[0] >> 1) & 0x3f;
        if !matches!(
            kind,
            0 | 1
                | 19..=21
                | 32..=34
                | 35..=40
        ) {
            return Err(format!(
                "invalid HEVC NAL unit type {kind} at frame {frame_index}"
            ));
        }
        types.push(kind);
    }
    if keyframe {
        if !types.contains(&32)
            || !types.contains(&33)
            || !types.contains(&34)
            || !types.iter().any(|kind| matches!(kind, 19..=21))
        {
            return Err(format!(
                "VA-API HEVC keyframe {frame_index} is missing VPS/SPS/PPS/IDR"
            ));
        }
    } else if !types.contains(&0) && !types.contains(&1) {
        return Err(format!(
            "VA-API HEVC non-keyframe {frame_index} has no TRAIL slice"
        ));
    }
    Ok(types)
}

#[cfg(target_os = "linux")]
fn validate_mkv_block(
    codec: VideoCodec,
    data: &[u8],
    keyframe: bool,
    frame_index: usize,
) -> Result<(), String> {
    match codec {
        VideoCodec::H264 => validate_mkv_h264_block(data, keyframe, frame_index),
        VideoCodec::H265 => validate_mkv_hevc_block(data, keyframe, frame_index),
        other => Err(format!(
            "MKV {} block validation is not available",
            Codec::Video(other).name()
        )),
    }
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

#[cfg(target_os = "linux")]
fn validate_mkv_hevc_block(data: &[u8], keyframe: bool, frame_index: usize) -> Result<(), String> {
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
        if length < 2 {
            return Err(format!(
                "truncated MKV HEVC NAL length {length} at frame {frame_index}"
            ));
        }
        let end = end
            .checked_add(length)
            .ok_or_else(|| "MKV NAL length overflow".to_string())?;
        let nal = data
            .get(offset + 4..end)
            .ok_or_else(|| format!("truncated MKV HEVC NAL payload at frame {frame_index}"))?;
        if nal[0] & 0x80 != 0 {
            return Err(format!(
                "forbidden_zero_bit set in MKV HEVC NAL at frame {frame_index}"
            ));
        }
        let kind = (nal[0] >> 1) & 0x3f;
        if !matches!(kind, 0 | 1 | 19..=21 | 32..=34 | 35..=40) {
            return Err(format!(
                "invalid MKV HEVC NAL type {kind} at frame {frame_index}"
            ));
        }
        types.push(kind);
        offset = end;
    }
    if types.is_empty() {
        return Err(format!("empty MKV HEVC block at frame {frame_index}"));
    }
    if keyframe {
        if !types.contains(&32)
            || !types.contains(&33)
            || !types.contains(&34)
            || !types.iter().any(|kind| matches!(kind, 19..=21))
        {
            return Err(format!(
                "MKV HEVC keyframe {frame_index} is missing VPS/SPS/PPS/IDR"
            ));
        }
    } else if !types.contains(&0) && !types.contains(&1) {
        return Err(format!(
            "MKV HEVC non-keyframe {frame_index} has no TRAIL slice"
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

    outln!(
        "self-test: ok ({} tracks, {} blocks, {} bytes, {:?})",
        parsed.tracks.len(),
        parsed.blocks.len(),
        summary.bytes_written,
        summary.duration
    );
    if keep {
        outln!("mkv: {}", path.display());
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

fn ui_layout_path(workspace: Option<&str>) -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(env::temp_dir);
    let directory = base.join("liucast");
    match workspace {
        Some(name) => directory.join("workspaces").join(format!("{name}.json")),
        None => directory.join("layout.json"),
    }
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
    preview: Option<Arc<record_live::PreviewSink>>,
    last_preview_poll: Option<Instant>,
    live_preview: Option<record_live::LivePreviewHandle>,
    preview_source: Option<(u64, CaptureBackendKind, Option<String>)>,
    preview_attempted: bool,
    preview_mock: bool,
    preview_graph: Option<Graph>,
    retiring_previews: Vec<record_live::LivePreviewHandle>,
    program_cut: Option<record_live::ProgramCut>,
    preparing_cut: Option<PreparingCut>,
    emit_owns_pipeline: bool,
}

#[cfg(target_os = "linux")]
struct PreparingCut {
    graph: Graph,
    worker: std::thread::JoinHandle<(
        record_live::ProgramCut,
        Result<record_live::PreparedCut, String>,
    )>,
}

#[cfg(target_os = "linux")]
fn ui_preview_source(graph: &Graph) -> Option<(u64, CaptureBackendKind, Option<String>)> {
    use liucast_graph::{CaptureNodeKind, NodeKind};
    let active = graph
        .compile_with_availability(|_| liucast_graph::NodeAvailability::Live)
        .ok()?
        .active_order;
    graph.nodes.iter().find_map(|node| {
        if node.bypass || node.muted {
            return None;
        }
        let kind = match node.kind {
            NodeKind::Capture(CaptureNodeKind::WaylandPortal) => CaptureBackendKind::WaylandPortal,
            NodeKind::Capture(CaptureNodeKind::PipeWire) => CaptureBackendKind::PipeWire,
            NodeKind::Capture(CaptureNodeKind::DrmKms) => CaptureBackendKind::DrmKms,
            _ => return None,
        };
        if !active.contains(&node.id) {
            return None;
        }
        let target = node
            .param("source")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Some((node.id, kind, target))
    })
}

#[cfg(target_os = "linux")]
fn same_preview_media(left: &Graph, right: &Graph) -> bool {
    left.edges == right.edges
        && left.nodes.len() == right.nodes.len()
        && left
            .nodes
            .iter()
            .zip(&right.nodes)
            .all(|(a, b)| same_preview_node(a, b))
}

#[cfg(target_os = "linux")]
fn same_preview_node(a: &liucast_graph::GraphNode, b: &liucast_graph::GraphNode) -> bool {
    a.id == b.id
        && a.kind == b.kind
        && a.bypass == b.bypass
        && a.muted == b.muted
        && a.solo == b.solo
        && a.params == b.params
}

#[cfg(target_os = "linux")]
fn preview_filter_edit(left: &Graph, right: &Graph) -> bool {
    use liucast_graph::{FilterKind, NodeKind};
    let is_filter = |kind| {
        matches!(
            kind,
            NodeKind::Filter(
                FilterKind::Lut | FilterKind::ChromaKey | FilterKind::ColorDitherNoise
            )
        )
    };
    let only_filter_nodes = |a: &Graph, b: &Graph| {
        a.nodes.iter().all(|node| {
            let replacement = b.node(node.id);
            if !is_filter(node.kind) {
                return replacement.is_some_and(|other| same_preview_node(node, other));
            }
            replacement.is_none_or(|other| is_filter(other.kind) && node.solo == other.solo)
                && (!node.solo || replacement.is_some())
        })
    };
    if !only_filter_nodes(left, right) || !only_filter_nodes(right, left) {
        return false;
    }
    let touches_filter = |graph: &Graph, edge: &liucast_graph::GraphEdge| {
        [edge.from_node, edge.to_node]
            .iter()
            .any(|id| graph.node(*id).is_some_and(|node| is_filter(node.kind)))
    };
    let only_filter_edges = |a: &Graph, b: &Graph| {
        a.edges.iter().all(|edge| {
            b.edges.contains(edge)
                || touches_filter(a, edge)
                || (!edge.is_feedback()
                    && b.edges.iter().any(|old| {
                        !old.is_feedback()
                            && old.to_node == edge.to_node
                            && old.to_port == edge.to_port
                            && touches_filter(b, old)
                    }))
        })
    };
    only_filter_edges(left, right) && only_filter_edges(right, left)
}

#[cfg(target_os = "linux")]
impl UiRecording {
    fn audio_mix(core: &UiCore) -> (f32, f32) {
        let state = core.snapshot();
        let any_solo = state.mic_solo || state.system_solo;
        let audible = !state.master_muted
            && !state.mic_muted
            && (state.master_solo || !any_solo || state.mic_solo);
        let mic = if audible {
            10.0_f32.powf(f32::from(state.mic_gain_db) / 20.0)
        } else {
            0.0
        };
        let master = if state.master_muted {
            0.0
        } else {
            10.0_f32.powf(f32::from(state.master_gain_db) / 20.0)
        };
        (mic, master)
    }

    fn update_audio_mix(&mut self, core: &mut UiCore) {
        if let Some(preview) = &self.preview {
            let (mic, master) = Self::audio_mix(core);
            if let Err(error) = preview.set_audio_mix(mic, master) {
                liucast_log::error!("app::ui", "mixer update failed: {error}");
                core.set_status(format!("mezclador: {error}"));
            }
        }
    }

    fn cut(&mut self, core: &mut UiCore) {
        if self.handle.is_none() {
            apply_core_event(core, UiCoreEvent::StudioCut);
            return;
        }
        if self.cancel_requested || self.preparing_cut.is_some() {
            core.set_status(
                "CUT no disponible mientras hay otro cambio pendiente o se detiene la grabacion",
            );
            return;
        }
        let snapshot = core.snapshot();
        let next = core.preview_graph();
        if !preview_filter_edit(&snapshot.workspace.program_graph, next) {
            core.set_status("CUT en grabacion solo admite ediciones de filtros RGB");
            return;
        }
        let Some(control) = self.program_cut.take() else {
            core.set_status("CUT en espera del primer frame de grabacion");
            return;
        };
        if !control.can_publish() {
            self.program_cut = Some(control);
            core.set_status("CUT anterior pendiente del siguiente frame");
            return;
        }
        let graph = next.clone();
        let candidate = graph.clone();
        match std::thread::Builder::new()
            .name("liucast-program-dag".into())
            .spawn(move || {
                let result = control.prepare(&[], candidate);
                (control, result)
            }) {
            Ok(worker) => {
                self.preparing_cut = Some(PreparingCut { graph, worker });
                core.set_status("CUT: preparando filtros RGB");
            }
            Err(error) => {
                core.set_status(format!("CUT: no se pudo iniciar el compilador: {error}"))
            }
        }
    }

    fn poll_program_cut(&mut self, core: &mut UiCore) -> bool {
        if let Some(control) = &mut self.program_cut {
            control.reclaim();
        } else if self.preparing_cut.is_none() {
            self.program_cut = self
                .handle
                .as_ref()
                .and_then(|handle| handle.take_program_cut());
        }
        if !self
            .preparing_cut
            .as_ref()
            .is_some_and(|cut| cut.worker.is_finished())
        {
            return false;
        }
        let Some(cut) = self.preparing_cut.take() else {
            return false;
        };
        match cut.worker.join() {
            Ok((mut control, result)) => {
                if !self.cancel_requested && self.handle.is_some() {
                    let result = result.and_then(|candidate| {
                        if &cut.graph != core.preview_graph() {
                            return Err("PREVIEW cambio durante la preparacion".into());
                        }
                        core.studio_cut_live().map_err(|error| error.to_string())?;
                        control.publish(candidate)
                    });
                    if let Err(error) = result {
                        core.set_status(format!("CUT rechazado: {error}"));
                    }
                    self.program_cut = Some(control);
                }
            }
            Err(_) => core.set_status("CUT: el compilador de PROGRAM fallo"),
        }
        true
    }

    fn start(&mut self, core: &mut UiCore) -> bool {
        if self.handle.is_some() {
            return false;
        }
        if ui_preview_source(&core.snapshot().workspace.program_graph).is_none() {
            core.report_recording_end(
                "PROGRAM sin fuente de captura real activa; conecta y pulsa CUT",
            );
            return false;
        }
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        let output = ui_recordings_dir().join(format!("liucast-{secs}.mkv"));
        let snapshot = core.snapshot();
        let mut arguments = vec![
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
        if let Some(output) = snapshot.workspace.program_graph.node(4) {
            if let Some(bitrate) = output.param("bitrate_kbps") {
                arguments[9] = bitrate.into();
            }
        }
        liucast_log::info!("app::ui", "recording arguments: {}", arguments.join(" "));
        match record_live::RecordLiveHandle::start_program(
            &arguments,
            snapshot.workspace.program_graph,
            Self::audio_mix(core),
        ) {
            Ok(handle) => {
                liucast_log::info!(
                    "app::ui",
                    "recording start requested: output={} fps=30 bitrate=6000 source=auto",
                    handle.output().display()
                );
                core.set_status(format!(
                    "grabando -> {} | acepta el dialogo de captura si aparece",
                    handle.output().display()
                ));
                self.preview = Some(handle.preview());
                core.set_preview_health(true, Default::default());
                core.clear_program_preview(liucast_ui_core::CANVAS_LANDSCAPE);
                core.clear_program_preview(liucast_ui_core::CANVAS_PORTRAIT);
                self.last_preview_poll = None;
                self.handle = Some(handle);
                self.started = Some(Instant::now());
                self.last_tick = Some(Instant::now());
                self.cancel_requested = false;
                true
            }
            Err(error) => {
                liucast_log::error!("app::ui", "recording failed to start: {error}");
                core.report_recording_end(format!("no se pudo iniciar la grabacion: {error}"));
                false
            }
        }
    }

    fn request_stop(&mut self, core: &mut UiCore) {
        if let Some(handle) = &self.handle {
            liucast_log::info!(
                "app::ui",
                "recording stop requested after {:?}: output={}",
                self.started.map(|started| started.elapsed()),
                handle.output().display()
            );
            handle.cancel();
            self.cancel_requested = true;
            core.set_status(format!(
                "finalizando grabacion -> {}",
                handle.output().display()
            ));
        }
    }

    /// Capture-only PREVIEW runs independently of the recorder. Restart on an
    /// edited source/filter configuration; never auto-retry denied permission.
    fn poll_live_preview(&mut self, core: &mut UiCore) -> bool {
        let mut changed_config = self
            .preview_graph
            .as_ref()
            .is_none_or(|previous| !same_preview_media(previous, core.preview_graph()))
            || self.preview_mock != core.mock_enabled();
        let mut changed = false;
        self.retiring_previews
            .retain_mut(|handle| handle.try_finish().is_none());
        if changed_config && self.preview_mock == core.mock_enabled() {
            if let (Some(handle), Some(previous)) = (&self.live_preview, &self.preview_graph) {
                let next = core.preview_graph();
                // Invalid edits are compiled and rejected by the worker without
                // stopping preview. Unchanged capture nodes are checked above.
                if preview_filter_edit(previous, next) {
                    match handle.try_edit(next.clone()) {
                        Ok(true) => self.preview_graph = Some(next.clone()),
                        Ok(false) => {} // Retry with the latest edit on the next UI poll.
                        Err(error) => {
                            liucast_log::warn!("app::ui", "{error}");
                            core.set_status(error);
                        }
                    }
                    changed_config = false;
                }
            }
        }
        if changed_config {
            if let Some(handle) = self.live_preview.take() {
                handle.cancel();
                self.retiring_previews.push(handle);
            }
            self.preview_source = (!core.mock_enabled())
                .then(|| ui_preview_source(core.preview_graph()))
                .flatten();
            self.preview_mock = core.mock_enabled();
            self.preview_graph = Some(core.preview_graph().clone());
            self.preview_attempted = false;
            core.clear_preview(liucast_ui_core::CANVAS_LANDSCAPE);
            core.clear_preview(liucast_ui_core::CANVAS_PORTRAIT);
            core.clear_node_thumbnails();
            core.set_preview_health(false, Default::default());
            changed = true;
        }
        // At most one capture worker (including a cancelled portal request)
        // is outstanding; frequent graph edits cannot accumulate threads.
        if !self.preview_attempted && self.retiring_previews.is_empty() {
            self.preview_attempted = true;
            if let Some((node, kind, target)) = self.preview_source.clone() {
                match record_live::LivePreviewHandle::start(
                    node,
                    kind,
                    target,
                    core.preview_graph().clone(),
                ) {
                    Ok(handle) => self.live_preview = Some(handle),
                    Err(error) => core.set_status(format!("PREVIEW NO DISPONIBLE: {error}")),
                }
                changed = true;
            }
        }
        let finished = self
            .live_preview
            .as_mut()
            .and_then(|handle| handle.try_finish());
        if let Some(result) = finished {
            self.live_preview = None;
            core.set_preview_health(false, Default::default());
            if let Err(error) = result {
                core.clear_preview(liucast_ui_core::CANVAS_LANDSCAPE);
                core.clear_node_thumbnails();
                core.set_status(format!("PREVIEW NO DISPONIBLE: {error}"));
            }
            return true;
        }
        if let Some(handle) = &self.live_preview {
            if let Some(error) = handle.take_edit_error() {
                core.set_status(format!("PREVIEW: {error}"));
                changed = true;
            }
            let update = handle.sink().take_latest();
            changed |= core.set_preview_health(false, update.health);
            changed |= core.retain_widget_thumbnails(&update.widget_thumbnails);
            for (&node, thumbnail) in update.widget_thumbnails.iter() {
                if core
                    .node_thumbnail(node)
                    .is_none_or(|current| current.seq != thumbnail.seq)
                {
                    changed |= core.set_node_thumbnail(node, thumbnail.clone());
                }
            }
            for (canvas, seq, width, height, pixels) in update.frames {
                if core
                    .set_preview_frame(canvas, seq, width, height, pixels)
                    .is_ok()
                {
                    changed = true;
                }
            }
            for (node, thumbnail) in update.thumbnails {
                changed |= core.set_node_thumbnail(node, thumbnail);
            }
        }
        changed
    }

    /// Progresses both buses; returns true when the UI should repaint.
    fn poll(&mut self, core: &mut UiCore) -> bool {
        core.set_available_webcams(liucast_capture::list_video_devices());
        let mut changed = self.poll_live_preview(core);
        let finished = self.handle.as_mut().and_then(|handle| handle.try_finish());
        if let Some(result) = finished {
            let output_path = self
                .handle
                .as_ref()
                .map(|handle| handle.output().to_path_buf());
            self.handle = None;
            self.program_cut = None;
            self.preparing_cut = None;
            self.cancel_requested = false;
            self.preview = None;
            core.set_preview_health(true, Default::default());
            // Preserve the last PROGRAM frame; standalone PREVIEW keeps running.
            core.clear_recording_metrics();
            if let Some(path) = output_path {
                if let Ok(metadata) = std::fs::metadata(&path) {
                    core.report_bytes_written(metadata.len());
                }
            }
            match &result {
                Ok(message) => liucast_log::info!("app::ui", "recording finished: {message}"),
                Err(error) => {
                    liucast_log::error!("app::ui", "recording finished with error: {error}")
                }
            }
            let status = match result {
                Ok(message) => message,
                Err(error) => format!("grabacion terminada con error: {error}"),
            };
            core.report_recording_end(status);
            return true;
        }
        changed |= self.poll_program_cut(core);
        let Some(handle) = &self.handle else {
            return changed;
        };
        if self.cancel_requested {
            return changed;
        }
        // Live preview: drain throttled pipeline frames into the studio
        // monitors. Polled at ~10 Hz so snapshots stay cheap while recording.
        if self
            .last_preview_poll
            .is_some_and(|poll| poll.elapsed() >= Duration::from_millis(100))
            || self.last_preview_poll.is_none()
        {
            self.last_preview_poll = Some(Instant::now());
            if let Some(sink) = &self.preview {
                let update = sink.take_latest();
                changed |= core.set_preview_health(true, update.health);
                for (canvas, seq, width, height, pixels) in update.frames {
                    if let Err(error) =
                        core.set_program_preview_frame(canvas, seq, width, height, pixels)
                    {
                        liucast_log::debug!(
                            "app::ui",
                            "preview frame rejected canvas={canvas}: {error}"
                        );
                    } else {
                        changed = true;
                    }
                }
                // Recorder thumbnails belong to PROGRAM, not the editable nodes.
                // Live audio meters: the microphone peak comes from the audio
                // worker; the system bus stays 0.0 until a dedicated capture
                // source exists (never faked).
                if core.set_audio_level(AudioChannel::Mic, update.mic_level) {
                    changed = true;
                }
                if core.set_audio_level(AudioChannel::System, update.system_level) {
                    changed = true;
                }
                // Live recording telemetry sampled at 1 Hz by the pipeline:
                // real FPS, bytes, bitrate, drops and encoder label.
                if core.set_recording_metrics(update.metrics) {
                    changed = true;
                }
            }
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
        changed
    }

    /// Samples process RSS and GPU VRAM at 1 Hz for the telemetry bar. Kept
    /// outside `poll` so the bar updates even when idle and not recording.
    fn sample_system_telemetry(core: &mut UiCore) -> bool {
        let (used, total) = liucast_sys::vram_used_total_bytes()
            .map(|(used, total)| (Some(used), Some(total)))
            .unwrap_or((None, None));
        core.set_system_telemetry(liucast_sys::rss_kb(), used, total)
    }

    fn shutdown(&mut self) {
        if let Some(handle) = self.live_preview.take() {
            handle.cancel();
        }
        if let Some(handle) = &self.handle {
            liucast_log::info!("app::ui", "ui shutdown: cancelling active recording");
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
                liucast_log::info!("app::ui", "ui shutdown: recording finished within wait");
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if self.handle.is_some() {
            liucast_log::warn!(
                "app::ui",
                "ui shutdown: recording still running after 3 s (e.g. portal dialog pending); detaching thread"
            );
        }
        self.handle = None;
        self.preview = None;
    }
}

#[cfg(not(target_os = "linux"))]
struct UiRecording;

#[cfg(not(target_os = "linux"))]
impl UiRecording {
    fn new() -> Self {
        Self
    }

    fn cut(&mut self, core: &mut UiCore) {
        apply_core_event(core, UiCoreEvent::StudioCut);
    }

    fn start(&mut self, core: &mut UiCore) -> bool {
        core.report_recording_end("grabacion local solo disponible en Linux en esta version");
        false
    }

    fn request_stop(&mut self, _core: &mut UiCore) {}

    fn update_audio_mix(&mut self, _core: &mut UiCore) {}

    fn poll(&mut self, _core: &mut UiCore) -> bool {
        false
    }

    fn sample_system_telemetry(_core: &mut UiCore) -> bool {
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

fn save_ui_layout(core: &mut UiCore, path: &Path) {
    match core.save_layout() {
        Ok(text) => {
            if let Some(parent) = path.parent() {
                if let Err(error) = std::fs::create_dir_all(parent) {
                    core.set_status(format!("no se pudo crear {}: {error}", parent.display()));
                    return;
                }
            }
            match replace_ui_layout(path, &text) {
                Ok(()) => {
                    apply_core_event(core, UiCoreEvent::ShowStudioSetup(false));
                    core.set_status(format!("diseno guardado: {}", path.display()));
                }

                Err(error) => {
                    core.set_status(format!("no se pudo guardar {}: {error}", path.display()))
                }
            }
        }
        Err(error) => core.set_status(format!("no se pudo serializar el diseno: {error}")),
    }
}

fn replace_ui_layout(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let staging = path.with_file_name(format!(".liucast-{}-{nonce}.json.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| std::fs::rename(&staging, path));
    if result.is_err() {
        if let Err(error) = std::fs::remove_file(&staging) {
            liucast_log::warn!(
                "app::ui",
                "layout staging cleanup {}: {error}",
                staging.display()
            );
        }
    }
    result
}

fn load_ui_layout(core: &mut UiCore, path: &Path) {
    match std::fs::read_to_string(path) {
        Ok(text) => match core.load_layout(&text) {
            Ok(()) => {
                let count = core.snapshot().layout.widgets.len();
                liucast_log::info!(
                    "app::ui",
                    "layout loaded: {} ({} widgets)",
                    path.display(),
                    count
                );
                core.set_status(format!(
                    "diseno cargado: {} ({} widgets)",
                    path.display(),
                    count
                ));
            }
            Err(error) => {
                liucast_log::warn!(
                    "app::ui",
                    "saved layout {} invalid, using demo layout: {error}",
                    path.display()
                );
                if let Err(fallback) = load_demo_layout(core) {
                    liucast_log::error!("app::ui", "initial layout failed: {fallback}");
                }
                core.set_status(format!(
                    "layout guardado invalido: {error}; revisa el inicio"
                ));
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if let Err(error) = load_demo_layout(core) {
                liucast_log::error!("app::ui", "initial layout failed: {error}");
                core.set_status(format!("no se pudo crear el diseno inicial: {error}"));
            }
        }
        Err(error) => {
            liucast_log::warn!("app::ui", "layout {} not readable: {error}", path.display());
            apply_core_event(core, UiCoreEvent::ShowStudioSetup(true));
            core.set_status(format!("no se pudo leer el diseno: {error}"));
        }
    }
}

fn load_demo_layout(core: &mut UiCore) -> Result<(), String> {
    let canvas =
        WidgetCanvas::new(demo_layout(), demo_canvases()).map_err(|error| error.to_string())?;
    let text = canvas.save_json().map_err(|error| error.to_string())?;
    core.load_layout(&text).map_err(|error| error.to_string())?;
    apply_core_event(core, UiCoreEvent::ShowStudioSetup(true));
    core.set_status("INICIO: configura una fuente real y pulsa CORTAR antes de GRABAR");
    Ok(())
}

#[cfg(any(target_os = "linux", test))]
fn platform_kind_for_module(kind: UiModuleKind) -> Option<PlatformKind> {
    match kind {
        UiModuleKind::Twitch => Some(PlatformKind::Twitch),
        UiModuleKind::YouTube => Some(PlatformKind::YouTube),
        UiModuleKind::TikTok => Some(PlatformKind::TikTok),
        UiModuleKind::Rtmp => Some(PlatformKind::Rtmp),
        UiModuleKind::Srt => None,
    }
}

/// Builds the `OutputConfig` for every enabled external output in the UI,
/// reading stream keys from the secret store. Pure config work: no network,
/// so it is safe to call from tests.
#[cfg(any(target_os = "linux", test))]
fn prepare_ui_outputs(
    core: &UiCore,
    store: &impl SecretStore,
) -> Result<Vec<(OutputConfig, String)>, String> {
    let snapshot = core.snapshot();
    if snapshot.enabled_modules.is_empty() {
        return Err("sin salidas listas activadas".into());
    }
    let credentials = PlatformCredentialStore::new(store);
    let registry = PlatformRegistry::new();
    let mut prepared = Vec::new();
    for kind in &snapshot.enabled_modules {
        let Some(platform) = platform_kind_for_module(*kind) else {
            return Err(format!(
                "la salida {} aun no tiene transporte en vivo",
                kind.name()
            ));
        };
        let stream_key = match credentials.load(platform) {
            Ok(Some(key)) if !key.trim().is_empty() => key,
            Ok(Some(_)) | Ok(None) => {
                return Err(format!(
                    "falta clave de stream de {} en el llavero; guardala con `liucast platform save-key --platform {} --stream-key-stdin <<< CLAVE`",
                    platform.name(),
                    platform.name()
                ))
            }
            Err(error) => return Err(format!("llavero no disponible: {error}")),
        };
        let draft = snapshot
            .output_drafts
            .iter()
            .find(|(module, _)| *module == *kind)
            .map(|(_, draft)| draft.clone())
            .unwrap_or_else(|| OutputDraft::default_for(*kind));
        if draft.ingest.trim().is_empty() {
            return Err(format!(
                "la salida {} no tiene ingest configurado; abrela con CFG",
                kind.name()
            ));
        }
        let request = ConnectionRequest {
            platform,
            ingest_url: draft.ingest.clone(),
            stream_key,
            credential_id: format!("{}-main", platform.name()),
            output: PlatformOutput {
                width: draft.format.width(),
                height: draft.format.height(),
                fps: draft.format.fps(),
                video_codec: Codec::Video(VideoCodec::H264),
                audio_codec: Codec::Audio(AudioCodec::AacLc),
                video_bitrate_kbps: draft.bitrate_kbps,
                audio_bitrate_bps: 160_000,
            },
            allow_synthetic: false,
        };
        let connector = registry
            .connector(platform)
            .ok_or_else(|| format!("conector de {} no registrado", platform.name()))?;
        let plan = connector
            .build_plan(&request)
            .map_err(|error| format!("{}: {error}", platform.name()))?;
        prepared.push((plan.output, request.stream_key));
    }
    Ok(prepared)
}

#[cfg(target_os = "linux")]
fn emit_destinations_from_ui(
    core: &UiCore,
    store: &impl SecretStore,
) -> Result<Vec<record_live::EmitDestination>, String> {
    let outputs = prepare_ui_outputs(core, store)?;
    Ok(outputs
        .into_iter()
        .enumerate()
        .map(|(index, (output, key))| record_live::EmitDestination {
            id: 20 + index as u64,
            name: output.name,
            url: output.destination,
            key,
        })
        .collect())
}

fn start_ui_stream(core: &mut UiCore, recording: &mut UiRecording) {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = recording;
        core.report_stream_result(Err(
            "emision audiovisual RTMPS solo esta disponible en Linux en esta version".into(),
        ));
    }
    #[cfg(target_os = "linux")]
    {
        let store = SystemSecretStore::new(preflight::DEFAULT_KEYRING_SERVICE);
        let destinations = match emit_destinations_from_ui(core, &store) {
            Ok(destinations) => destinations,
            Err(message) => {
                liucast_log::warn!("app::ui", "emit request rejected: {message}");
                core.report_stream_result(Err(message));
                return;
            }
        };
        if ui_preview_source(&core.snapshot().workspace.program_graph).is_none()
            && recording.handle.is_none()
        {
            core.report_stream_result(Err(
                "PROGRAM sin fuente de captura real activa; conecta y pulsa CUT".into(),
            ));
            return;
        }
        if let Some(handle) = recording.handle.as_mut() {
            match handle.attach_emit(&destinations) {
                Ok(()) => {
                    recording.emit_owns_pipeline = false;
                    liucast_log::info!(
                        "app::ui",
                        "emit: attached {} RTMPS output(s) to the active recording",
                        destinations.len()
                    );
                    core.report_stream_result(Ok(()));
                    core.set_status("emitiendo: paquetes H.264/AAC reenviados por RTMPS");
                }
                Err(error) => {
                    liucast_log::error!("app::ui", "attach emit failed: {error}");
                    core.report_stream_result(Err(error));
                }
            }
            return;
        }
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        let output = ui_recordings_dir().join(format!("liucast-emit-{secs}.mkv"));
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
        match record_live::RecordLiveHandle::start_program_with_emit(
            &arguments,
            core.snapshot().workspace.program_graph,
            UiRecording::audio_mix(core),
            destinations,
        ) {
            Ok(handle) => {
                recording.preview = Some(handle.preview());
                recording.handle = Some(handle);
                recording.started = Some(Instant::now());
                recording.last_tick = Some(Instant::now());
                recording.cancel_requested = false;
                recording.emit_owns_pipeline = true;
                core.report_stream_result(Ok(()));
                core.set_status(
                    "emitiendo: captura, filtros y paquetes H.264/AAC hacia RTMPS; MKV local en paralelo",
                );
            }
            Err(error) => {
                liucast_log::error!("app::ui", "emit pipeline failed: {error}");
                core.report_stream_result(Err(error));
            }
        }
    }
}

fn stop_ui_stream(core: &mut UiCore, recording: &mut UiRecording) {
    #[cfg(target_os = "linux")]
    {
        if recording.emit_owns_pipeline {
            recording.request_stop(core);
            recording.emit_owns_pipeline = false;
        } else if let Some(handle) = recording.handle.as_mut() {
            handle.detach_emit();
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = recording;
    }
    liucast_log::info!("app::ui", "emit: outputs stopped");
    core.report_stream_stopped();
}

fn apply_ui_event(
    core: &mut UiCore,
    recording: &mut UiRecording,
    layout_path: &Path,
    event: UiEvent,
    quit: &mut bool,
) {
    match event {
        UiEvent::Quit => *quit = true,
        UiEvent::StudioControl(control) => {
            apply_core_event(core, UiCoreEvent::StudioControl(control))
        }
        UiEvent::StudioCut => recording.cut(core),
        UiEvent::StudioFade => apply_core_event(core, UiCoreEvent::StudioFade),
        UiEvent::UndoGraph => apply_core_event(core, UiCoreEvent::UndoGraph),
        UiEvent::RedoGraph => apply_core_event(core, UiCoreEvent::RedoGraph),
        UiEvent::SetGraphViewport {
            zoom_percent,
            pan_x,
            pan_y,
        } => apply_core_event(
            core,
            UiCoreEvent::SetGraphViewport {
                zoom_percent,
                pan_x,
                pan_y,
            },
        ),
        UiEvent::SetStudioPanels {
            left,
            right,
            monitors,
        } => apply_core_event(
            core,
            UiCoreEvent::SetStudioPanels {
                left,
                right,
                monitors,
            },
        ),
        UiEvent::SetStudioSidebar { scenes, sources } => {
            apply_core_event(core, UiCoreEvent::SetStudioSidebar { scenes, sources })
        }
        UiEvent::DesignAction { .. } => {
            core.set_status("La maqueta independiente requiere ui --blood-design")
        }
        UiEvent::ShowStudioSetup(open) => {
            apply_core_event(core, UiCoreEvent::ShowStudioSetup(open))
        }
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
        UiEvent::SelectLeftTab(tab) => apply_core_event(core, UiCoreEvent::SelectLeftTab(tab)),
        UiEvent::OpenConfigWidget(id) => apply_core_event(core, UiCoreEvent::OpenConfigWidget(id)),
        UiEvent::OpenConfigModule(kind) => {
            apply_core_event(core, UiCoreEvent::OpenConfigModule(kind))
        }
        UiEvent::Config(action) => apply_core_event(core, UiCoreEvent::Config(action)),
        UiEvent::CloseConfig => apply_core_event(core, UiCoreEvent::CloseConfig),
        UiEvent::ToggleModule(kind) => apply_core_event(core, UiCoreEvent::ToggleModule(kind)),
        UiEvent::LayerUp(id) => apply_core_event(core, UiCoreEvent::LayerUp(id)),
        UiEvent::LayerDown(id) => apply_core_event(core, UiCoreEvent::LayerDown(id)),
        UiEvent::LayerToggleVisible(id) => {
            apply_core_event(core, UiCoreEvent::LayerToggleVisible(id))
        }
        UiEvent::LayerToggleLock(id) => apply_core_event(core, UiCoreEvent::LayerToggleLock(id)),
        UiEvent::ToggleMute(channel) => {
            apply_core_event(core, UiCoreEvent::ToggleMute(channel));
            recording.update_audio_mix(core);
        }
        UiEvent::ToggleSolo(channel) => {
            apply_core_event(core, UiCoreEvent::ToggleSolo(channel));
            recording.update_audio_mix(core);
        }
        UiEvent::ChannelGainDelta { channel, delta } => {
            apply_core_event(core, UiCoreEvent::ChannelGainDelta { channel, delta });
            recording.update_audio_mix(core);
        }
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
        UiEvent::Emit => match core.apply(UiCoreEvent::Emit) {
            Ok(Some(UiCoreCommand::BeginStreaming)) => start_ui_stream(core, recording),
            Ok(_) => {}
            Err(error) => core.set_status(error.to_string()),
        },
        UiEvent::StopEmit => match core.apply(UiCoreEvent::StopEmit) {
            Ok(Some(UiCoreCommand::StopStreaming)) => stop_ui_stream(core, recording),
            Ok(_) => {}
            Err(error) => core.set_status(error.to_string()),
        },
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
        UiEvent::SetViewMode(mode) => apply_core_event(core, UiCoreEvent::SetViewMode(mode)),
        UiEvent::ApplyGraphPreset => {
            apply_core_event(core, UiCoreEvent::ApplyGraphPreset);
            liucast_log::debug!("app::ui", "graph preset local-mkv-1min applied");
        }
        UiEvent::SelectNode(id) => apply_core_event(core, UiCoreEvent::SelectNode(id)),
        UiEvent::MoveNode { node, x, y } => {
            apply_core_event(core, UiCoreEvent::MoveNode { node, x, y });
        }
        UiEvent::ToggleSubgraph(id) => apply_core_event(core, UiCoreEvent::ToggleSubgraph(id)),
        UiEvent::GroupSelectedNodes => apply_core_event(core, UiCoreEvent::GroupSelectedNodes),
        UiEvent::BeginLink { node, port, out } => {
            apply_core_event(core, UiCoreEvent::BeginLink { node, port, out });
        }
        UiEvent::CompleteLink { node, port, out } => {
            apply_core_event(core, UiCoreEvent::CompleteLink { node, port, out });
        }
        UiEvent::CancelLink => apply_core_event(core, UiCoreEvent::CancelLink),
        UiEvent::ToggleNodeBypass(node) => {
            apply_core_event(core, UiCoreEvent::ToggleNodeBypass(node));
            liucast_log::debug!("app::ui", "graph node {node} bypass toggled");
        }
        UiEvent::ToggleNodeMute(node) => {
            apply_core_event(core, UiCoreEvent::ToggleNodeMute(node));
            liucast_log::debug!("app::ui", "graph node {node} mute toggled");
        }
        UiEvent::ToggleNodeSolo(node) => {
            apply_core_event(core, UiCoreEvent::ToggleNodeSolo(node));
            liucast_log::debug!("app::ui", "graph node {node} solo toggled");
        }
        UiEvent::ToggleNodeSelection(id) => {
            apply_core_event(core, UiCoreEvent::ToggleNodeSelection(id));
        }
        UiEvent::ClearNodeSelection => apply_core_event(core, UiCoreEvent::ClearNodeSelection),
        UiEvent::BeginMarquee { x, y } => {
            apply_core_event(core, UiCoreEvent::BeginMarquee { x, y });
        }
        UiEvent::UpdateMarquee { x, y } => {
            apply_core_event(core, UiCoreEvent::UpdateMarquee { x, y });
        }
        UiEvent::EndMarquee => apply_core_event(core, UiCoreEvent::EndMarquee),
        UiEvent::MoveNodes(positions) => {
            apply_core_event(core, UiCoreEvent::MoveNodes(positions));
        }
        UiEvent::BeginNodeDrag(node) => apply_core_event(core, UiCoreEvent::BeginNodeDrag(node)),
        UiEvent::UpdateNodeDrag { dx, dy } => {
            apply_core_event(core, UiCoreEvent::UpdateNodeDrag { dx, dy });
        }
        UiEvent::EndNodeDrag { commit } => {
            apply_core_event(core, UiCoreEvent::EndNodeDrag { commit })
        }
        UiEvent::DeleteSelectedNodes => {
            apply_core_event(core, UiCoreEvent::DeleteSelectedNodes);
            liucast_log::debug!("app::ui", "graph selected nodes deleted");
        }
        UiEvent::DisconnectNode(id) => {
            apply_core_event(core, UiCoreEvent::DisconnectNode(id));
            liucast_log::debug!("app::ui", "graph node {id} disconnected");
        }
        UiEvent::DisconnectPort { node, port, out } => {
            apply_core_event(core, UiCoreEvent::DisconnectPort { node, port, out });
        }
        UiEvent::ToggleSnapGrid => apply_core_event(core, UiCoreEvent::ToggleSnapGrid),
        UiEvent::TogglePalette => apply_core_event(core, UiCoreEvent::TogglePalette),
        UiEvent::SetPaletteCategory(category) => {
            apply_core_event(core, UiCoreEvent::SetPaletteCategory(category));
        }
        UiEvent::PaletteChar(ch) => apply_core_event(core, UiCoreEvent::PaletteChar(ch)),
        UiEvent::PaletteBackspace => apply_core_event(core, UiCoreEvent::PaletteBackspace),
        UiEvent::PalettePrev => apply_core_event(core, UiCoreEvent::PalettePrev),
        UiEvent::PaletteNext => apply_core_event(core, UiCoreEvent::PaletteNext),
        UiEvent::PaletteAddSelected => {
            apply_core_event(core, UiCoreEvent::PaletteAddSelected);
        }
        UiEvent::PaletteAdd(kind) => {
            apply_core_event(core, UiCoreEvent::PaletteAdd(kind));
            liucast_log::debug!("app::ui", "graph node added from palette: {kind:?}");
        }
        UiEvent::NodeCropDelta { node, delta } => {
            apply_core_event(core, UiCoreEvent::NodeCropDelta { node, delta });
        }
        UiEvent::NodeScaleDelta { node, delta } => {
            apply_core_event(core, UiCoreEvent::NodeScaleDelta { node, delta });
        }
        UiEvent::NodeGainDelta { node, delta } => {
            apply_core_event(core, UiCoreEvent::NodeGainDelta { node, delta });
        }
        UiEvent::ToggleNodeParamMute(node) => {
            apply_core_event(core, UiCoreEvent::ToggleNodeParamMute(node));
        }
        UiEvent::ToggleNodeMock(node) => {
            apply_core_event(core, UiCoreEvent::ToggleNodeMock(node));
        }
        UiEvent::ToggleNodeTextFocus(node) => {
            apply_core_event(core, UiCoreEvent::ToggleNodeTextFocus(node));
        }
        UiEvent::ToggleNodeIngestFocus(node) => {
            apply_core_event(core, UiCoreEvent::ToggleNodeIngestFocus(node));
        }
        UiEvent::NodeTextChar { node, ch } => {
            apply_core_event(core, UiCoreEvent::NodeTextChar { node, ch });
        }
        UiEvent::NodeTextBackspace(node) => {
            apply_core_event(core, UiCoreEvent::NodeTextBackspace(node));
        }
        UiEvent::NodeIngestChar { node, ch } => {
            apply_core_event(core, UiCoreEvent::NodeIngestChar { node, ch });
        }
        UiEvent::NodeIngestBackspace(node) => {
            apply_core_event(core, UiCoreEvent::NodeIngestBackspace(node));
        }
        UiEvent::InspectorChar(ch) => apply_core_event(core, UiCoreEvent::InspectorChar(ch)),
        UiEvent::InspectorBackspace => apply_core_event(core, UiCoreEvent::InspectorBackspace),
        UiEvent::BlurInspector => apply_core_event(core, UiCoreEvent::BlurInspector),
        UiEvent::CreateScene => {
            apply_core_event(core, UiCoreEvent::CreateScene);
            liucast_log::debug!("app::ui", "scene created");
        }
        UiEvent::DuplicateScene(id) => {
            apply_core_event(core, UiCoreEvent::DuplicateScene(id));
        }
        UiEvent::BeginRenameScene(id) => {
            apply_core_event(core, UiCoreEvent::BeginRenameScene(id));
        }
        UiEvent::SceneRenameChar(ch) => {
            apply_core_event(core, UiCoreEvent::SceneRenameChar(ch));
        }
        UiEvent::SceneRenameBackspace => {
            apply_core_event(core, UiCoreEvent::SceneRenameBackspace);
        }
        UiEvent::SceneRenameCommit => {
            apply_core_event(core, UiCoreEvent::SceneRenameCommit);
        }
        UiEvent::NodeParamStep {
            node,
            control,
            delta,
        } => {
            apply_core_event(
                core,
                UiCoreEvent::NodeParamStep {
                    node,
                    control,
                    delta,
                },
            );
        }
        UiEvent::NodeParamToggle { node, control } => {
            apply_core_event(core, UiCoreEvent::NodeParamToggle { node, control });
        }
        UiEvent::NodeParamCycle { node, control } => {
            apply_core_event(core, UiCoreEvent::NodeParamCycle { node, control });
        }
        UiEvent::NodeParamTextFocus { node, control } => {
            apply_core_event(core, UiCoreEvent::NodeParamTextFocus { node, control });
        }
        UiEvent::NodeParamTrigger { node, control } => {
            apply_core_event(core, UiCoreEvent::NodeParamTrigger { node, control });
        }
        UiEvent::LinkLayerNode { widget, node } => {
            apply_core_event(core, UiCoreEvent::LinkLayerNode { widget, node });
        }
        UiEvent::UnlinkLayerNode(widget) => {
            apply_core_event(core, UiCoreEvent::UnlinkLayerNode(widget));
        }
        UiEvent::MoveSource { .. }
        | UiEvent::ResizeSource { .. }
        | UiEvent::SetSourceVisible { .. } => {}
    }
}

fn ui_read_rss_kb() -> Option<u64> {
    liucast_sys::rss_kb()
}

/// Headless stability loop: ticks at 50 ms, builds a snapshot every tick,
/// publishes mock events one at a time and samples RSS at 1 Hz. Snapshots are
/// intentionally not sent to `HeadlessBackend` (which retains them) so the
/// measurement reflects steady-state UI core memory.
fn run_headless_stability(core: &mut UiCore, duration_ms: u64, mock: bool) -> Result<(), String> {
    let started = Instant::now();
    let deadline = started + Duration::from_millis(duration_ms);
    let mut events_published = 0_u64;
    let mut snapshots = 0_u64;
    let mut rss_samples: Vec<u64> = Vec::new();
    let mut next_rss = Instant::now();
    loop {
        if mock && core.publish_next_mock_event() {
            events_published += 1;
        }
        let snapshot = UiSnapshot::from_core(core);
        snapshots += 1;
        NativeBackend::headless()
            .present(&snapshot)
            .map_err(|error| error.to_string())?;
        let now = Instant::now();
        if now >= next_rss {
            if let Some(rss) = ui_read_rss_kb() {
                rss_samples.push(rss);
            }
            next_rss = now + Duration::from_millis(1_000);
        }
        if now >= deadline {
            break;
        }
        let remaining = deadline.saturating_duration_since(now);
        std::thread::sleep(remaining.min(Duration::from_millis(50)));
    }
    if let Some(rss) = ui_read_rss_kb() {
        rss_samples.push(rss);
    }
    let (rss_start_kb, rss_peak_kb, rss_end_kb) = match (rss_samples.first(), rss_samples.last()) {
        (Some(first), Some(last)) => (
            *first,
            rss_samples.iter().copied().max().unwrap_or(*first),
            *last,
        ),
        _ => (0, 0, 0),
    };
    let recent_events = core.recent_events().len();
    outln!(
        "ui-stability: elapsed_ms={} events={} snapshots={} rss_start_kb={} rss_peak_kb={} rss_end_kb={} recent_events={}",
        started.elapsed().as_millis(),
        events_published,
        snapshots,
        rss_start_kb,
        rss_peak_kb,
        rss_end_kb,
        recent_events
    );
    if rss_start_kb > 0 && rss_end_kb > rss_start_kb.saturating_add(8_192) {
        return Err(format!(
            "ui-stability RSS grew {} kB over {} ms (limit 8192 kB)",
            rss_end_kb - rss_start_kb,
            started.elapsed().as_millis()
        ));
    }
    if recent_events > liucast_ui_core::MAX_RECENT_EVENTS {
        return Err(format!(
            "ui-stability recent_events={recent_events} exceeds bounded capacity {}",
            liucast_ui_core::MAX_RECENT_EVENTS
        ));
    }
    Ok(())
}

fn run_blood_design_headless(
    backend: &mut NativeBackend,
    core: &UiCore,
    duration_ms: u64,
) -> Result<(), String> {
    let mut state = liucast_ui::blood_design_initial_state();
    let start = Instant::now();
    loop {
        let mut snapshot = UiSnapshot::from_core(core);
        snapshot.design_state = Some(state);
        backend
            .present(&snapshot)
            .map_err(|error| error.to_string())?;
        while let Some(event) = backend.poll_event().map_err(|error| error.to_string())? {
            match event {
                UiEvent::Quit => return Ok(()),
                UiEvent::DesignAction { action, x, y, size } => {
                    state = liucast_ui::blood_design_transition(state, action, x, y, size)
                        .map_err(|error| error.to_string())?;
                }
                _ => return Err("unexpected engine event in independent Blood design".into()),
            }
        }
        if duration_ms == 0 || start.elapsed() >= Duration::from_millis(duration_ms) {
            outln!("Blood studio: engine snapshot rendered headlessly; no capture, OAuth, secrets or output sessions opened");
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(33));
    }
}

fn ui_command(arguments: &[String]) -> Result<(), String> {
    let mut twitch_client = None;
    let mut youtube_client = None;
    let mut blood_design = false;
    let mut workspace = None;
    let mut headless = false;
    let mut mock = false;
    let mut duration_ms: u64 = 0;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--blood-design" => blood_design = true,
            "--workspace" => {
                index += 1;
                let name = arguments.get(index).ok_or("--workspace requires a name")?;
                if name.is_empty()
                    || name.len() > 40
                    || !name.bytes().all(|ch| {
                        ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-' || ch == b'_'
                    })
                {
                    return Err("--workspace: use 1-40 characters from a-z, 0-9, '-' or '_'".into());
                }
                workspace = Some(name.as_str());
            }
            "--headless" => headless = true,
            "--mock" => mock = true,
            "--twitch-client-id" | "--youtube-client-id" => {
                let option = &arguments[index];
                let value = arguments
                    .get(index + 1)
                    .ok_or("OAuth: falta Client ID publico")?
                    .clone();
                if option == "--twitch-client-id" {
                    twitch_client = Some(value);
                } else {
                    youtube_client = Some(value);
                }
                index += 1;
            }
            "--duration-ms" => {
                let value = arguments
                    .get(index + 1)
                    .ok_or_else(|| "missing value for --duration-ms".to_string())?;
                duration_ms = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid numeric value for --duration-ms: {value}"))?;
                if duration_ms == 0 {
                    return Err("--duration-ms must be greater than zero".into());
                }
                index += 1;
            }
            other => return Err(format!("unknown UI option `{other}`")),
        }
        index += 1;
    }
    if duration_ms > 0 && !headless {
        return Err("--duration-ms requires --headless".into());
    }
    if blood_design && mock {
        return Err("--mock cannot be used with the --blood-design UI".into());
    }
    if !blood_design && (twitch_client.is_some() || youtube_client.is_some()) {
        return Err("OAuth: Client IDs nativos requieren --blood-design".into());
    }
    let mut oauth = oauth_session::NativeOAuth::new(twitch_client, youtube_client)?;
    let mut backend = if headless {
        NativeBackend::headless()
    } else {
        let backend = NativeBackend::with_fallback();
        if let Some(reason) = backend.fallback_reason() {
            liucast_log::warn!(
                "app::ui",
                "native window unavailable: {reason}; using headless"
            );
            errln!("ui: native window unavailable ({reason}); falling back to headless snapshot");
        }
        backend
    };
    let offline = backend.kind() == NativeBackendKind::Headless;
    let mut core = if offline {
        UiCore::offline()
    } else {
        UiCore::default()
    };
    if mock {
        core.apply(UiCoreEvent::SetMock(true))
            .map_err(|error| error.to_string())?;
    }
    liucast_log::info!(
        "app::ui",
        "ui backend={:?} fallback_reason={:?} mock={mock} headless={headless}",
        backend.kind(),
        backend.fallback_reason()
    );
    outln!(
        "ui: backend={:?}; modules={:?}",
        backend.kind(),
        core.snapshot()
            .modules
            .iter()
            .map(|module| (module.kind.name(), module.state))
            .collect::<Vec<_>>()
    );
    if offline {
        if blood_design {
            return run_blood_design_headless(&mut backend, &core, duration_ms);
        }
        if let Some(name) = workspace {
            let path = ui_layout_path(Some(name));
            match std::fs::read_to_string(&path) {
                Ok(text) => core
                    .load_layout(&text)
                    .map_err(|error| format!("{}: {error}", path.display()))?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                Err(error) => return Err(format!("{}: {error}", path.display())),
            }
        }
        if duration_ms > 0 {
            outln!("ui: headless stability loop duration_ms={duration_ms} mock={mock} tick_ms=50");
            return run_headless_stability(&mut core, duration_ms, mock);
        }
        let snapshot = UiSnapshot::from_core(&core);
        backend
            .present(&snapshot)
            .map_err(|error| error.to_string())?;
        outln!("ui: headless snapshot presented; no window or network session opened");
        return Ok(());
    }

    let layout_path = ui_layout_path(workspace);
    load_ui_layout(&mut core, &layout_path);
    let mut design_state = blood_design.then(|| blood_studio::initial_state(&core));
    let mut lut_editor = lut_editor::LutEditor::default();
    let mut stream_keys = stream_keys::NativeStreamKeys::default();
    match probe_hardware(&ProbeOptions::default()) {
        Ok(profile) => {
            let verified = profile
                .recommendation
                .profiles
                .iter()
                .filter(|profile| profile.validation == ValidationState::Verified)
                .count();
            let total = profile.recommendation.profiles.len();
            let backend = profile
                .recommendation
                .encoder_backend
                .map(|backend| backend.name().to_uppercase())
                .unwrap_or_else(|| "CPU".into());
            let gpu = profile
                .recommendation
                .encoder_gpu
                .as_ref()
                .and_then(|id| profile.gpus.iter().find(|gpu| &gpu.id == id))
                .or_else(|| profile.gpus.first())
                .map(|gpu| format!("{:04x}:{:04x}", gpu.vendor_id, gpu.device_id))
                .unwrap_or_else(|| "--".into());
            core.set_hardware_status(format!(
                "HW: GPU {gpu} | {backend} | {verified}/{total} perfiles verificados"
            ));
        }
        Err(error) => core.set_hardware_status(format!("HW: deteccion fallida ({error})")),
    }
    outln!(
        "ui: layout={} (Tab buscar nodos, rueda zoom, boton central paneo, Ctrl+G agrupar, Ctrl+Z/Y historial, Ctrl+S guardar, F5 grabar, F6 CUT, 1/2 lienzo, Esc salir)",
        layout_path.display()
    );
    let mut recording = new_ui_recording();
    #[cfg(target_os = "linux")]
    record_live::install_signal_handlers_for_ui();
    let mut quit = false;
    let mut redraw = true;
    let mut last_telemetry = Instant::now() - Duration::from_secs(2);
    liucast_log::debug!("app::ui", "entering UI event loop");
    while !quit {
        #[cfg(target_os = "linux")]
        if record_live::take_signal_stop() {
            liucast_log::info!(
                "app::ui",
                "signal received: closing UI and finalizing recording"
            );
            quit = true;
            continue;
        }
        let native_redraw = backend.wants_redraw();
        if redraw || native_redraw {
            let mut snapshot = UiSnapshot::from_core(&core);
            snapshot.design_state = design_state;
            snapshot.design_lut_editor = lut_editor.view.clone();
            snapshot.design_oauth = oauth.view();
            snapshot.design_stream_keys = stream_keys.view();
            backend.present(&snapshot).map_err(|error| {
                liucast_log::error!("app::ui", "present failed: {error}");
                error.to_string()
            })?;
            redraw = false;
        }
        let mut event = backend.poll_event().map_err(|error| error.to_string())?;
        let had_event = event.is_some();
        while let Some(next_event) = event {
            if !oauth.modal_open()
                && !stream_keys.owns_input()
                && !matches!(
                    &next_event,
                    UiEvent::InspectorChar(_) | UiEvent::InspectorBackspace
                )
            {
                liucast_log::debug!("app::ui", "event: {next_event:?}");
            }
            if let Some(state) = &mut design_state {
                let result = match next_event {
                    UiEvent::DesignAction { action, x, y, size } => {
                        if action == 21 {
                            stream_keys.mark_requested();
                        }
                        if action == 24 {
                            oauth.cancel();
                        }
                        if stream_keys.modal_open() {
                            stream_keys
                                .action(&mut core, state, action, true)
                                .map(|_| ())
                        } else if oauth.modal_open() {
                            oauth.action(&mut core, state, action).map(|_| ())
                        } else if action == 21 {
                            stream_keys
                                .action(
                                    &mut core,
                                    state,
                                    action,
                                    !oauth.view().busy && lut_editor.view.is_none(),
                                )
                                .map(|_| ())
                        } else {
                            match lut_editor.action(&mut core, state, action) {
                                Ok(true) => Ok(()),
                                Ok(false) => match oauth.action(&mut core, state, action) {
                                    Ok(true) => Ok(()),
                                    Err(error) => Err(error),
                                    Ok(false) => blood_studio::apply(
                                        &mut core,
                                        &mut recording,
                                        &layout_path,
                                        state,
                                        action,
                                        [x, y],
                                        size,
                                    ),
                                },
                                Err(error) => Err(error),
                            }
                        }
                    }
                    UiEvent::InspectorChar(ch) if stream_keys.owns_input() => {
                        stream_keys.character(ch)
                    }
                    UiEvent::InspectorBackspace if stream_keys.owns_input() => {
                        stream_keys.backspace()
                    }
                    event if stream_keys.blocks_event(&event) => {
                        Err("CLAVES: guarda o cancela antes de otro control".into())
                    }
                    event if oauth.blocks_event(&event) => Err(
                        "OAuth: aplica, confirma o cancela el modal antes de otro control".into(),
                    ),
                    UiEvent::InspectorChar(ch) if lut_editor.view.is_some() => {
                        lut_editor.character(ch)
                    }
                    UiEvent::InspectorBackspace if lut_editor.view.is_some() => {
                        lut_editor.backspace()
                    }
                    UiEvent::InspectorChar(ch) if oauth.editing() => oauth.character(ch),
                    UiEvent::InspectorBackspace if oauth.editing() => oauth.backspace(),
                    event => {
                        apply_ui_event(&mut core, &mut recording, &layout_path, event, &mut quit);
                        Ok(())
                    }
                };
                if let Err(error) = result {
                    lut_editor.report(&mut core, format!("BLOOD: {error}"));
                }
            } else {
                apply_ui_event(
                    &mut core,
                    &mut recording,
                    &layout_path,
                    next_event,
                    &mut quit,
                );
            }
            if quit {
                break;
            }
            event = backend.poll_event().map_err(|error| error.to_string())?;
        }
        stream_keys.end_input_batch();
        if had_event {
            redraw = true;
        }
        if recording.poll(&mut core) {
            redraw = true;
        }
        if lut_editor.poll(&mut core) {
            redraw = true;
        }
        if stream_keys.poll(&mut core) {
            redraw = true;
        }
        if !stream_keys.modal_open() && oauth.poll(&mut core) {
            redraw = true;
        }
        if last_telemetry.elapsed() >= Duration::from_secs(1) {
            last_telemetry = Instant::now();
            if UiRecording::sample_system_telemetry(&mut core) {
                redraw = true;
            }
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
    liucast_log::info!("app::ui", "UI event loop exited");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_ui_core::{AudioChannel, LeftTab};

    #[test]
    fn help_version_and_bad_commands_are_deterministic() {
        assert!(run(vec!["--help".into()]).is_ok());
        assert!(run(vec!["--version".into()]).is_ok());
        assert!(run(vec!["not-a-command".into()]).is_err());
    }

    #[test]
    fn diagnose_mock_permission_denied_is_deterministic() {
        let snapshot = std::env::temp_dir().join("liucast-diagnose-denied.snap");
        assert!(run(vec![
            "diagnose".into(),
            "--mock".into(),
            "permission-denied".into(),
            "--cycles".into(),
            "1".into(),
            "--snapshot".into(),
            snapshot.to_string_lossy().into_owned(),
        ])
        .is_ok());
        let text = std::fs::read_to_string(&snapshot).unwrap();
        assert!(text.contains("mock=permission-denied"), "{text}");
        assert!(text.contains("overall=Denied"), "{text}");
        assert!(text.contains("target_os="), "{text}");
        assert!(text.contains("target_arch="), "{text}");
        assert!(text.contains("backend_state="), "{text}");
        assert!(!text.to_ascii_lowercase().contains("token"), "{text}");
        let _ = std::fs::remove_file(snapshot);
    }

    #[test]
    fn graph_commands_list_write_validate_and_migrate_lcg() {
        use liucast_graph::{CaptureNodeKind, NodeKind};
        assert!(run(vec!["graph".into(), "list-presets".into()]).is_ok());
        assert_eq!(
            liucast_graph::preset_catalog(),
            vec!["16:9-twitch", "dual-16x9-9x16", "local-mkv-1min"]
        );
        assert!(run(vec!["graph".into()]).is_err());
        assert!(run(vec!["graph".into(), "nope".into()]).is_err());

        let lcg = temporary_output().with_extension("lcg");
        let lcg_string = lcg.to_string_lossy().into_owned();
        assert!(run(vec![
            "graph".into(),
            "preset".into(),
            "local-mkv-1min".into(),
            "--output".into(),
            lcg_string.clone(),
        ])
        .is_ok());
        let archive = std::fs::read_to_string(&lcg).unwrap();
        assert!(archive.starts_with("LIUCAST-GRAPH 2\n"), "{archive}");
        let decoded = Graph::from_lcg(&archive).unwrap();
        assert_eq!(decoded.nodes.len(), 6);
        assert!(run(vec!["graph".into(), "validate".into(), lcg_string.clone()]).is_ok());
        assert!(run(vec![
            "graph".into(),
            "preset".into(),
            "nope".into(),
            "--output".into(),
            lcg_string.clone(),
        ])
        .is_err());
        assert!(run(vec![
            "graph".into(),
            "validate".into(),
            temporary_output()
                .with_extension("missing-lcg")
                .to_string_lossy()
                .into_owned(),
        ])
        .is_err());

        // Legacy JSON v1 without the .lcg header migrates to .lcg v2.
        let mut legacy = Graph::new();
        legacy
            .add_node(
                NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
                0,
                0,
                None,
            )
            .unwrap();
        let json = legacy.to_json().unwrap();
        let json_path = temporary_output().with_extension("json");
        let json_string = json_path.to_string_lossy().into_owned();
        std::fs::write(&json_path, &json).unwrap();
        let migrated = temporary_output().with_extension("lcg2");
        let migrated_string = migrated.to_string_lossy().into_owned();
        assert!(run(vec![
            "graph".into(),
            "migrate".into(),
            json_string.clone(),
            "--output".into(),
            migrated_string.clone(),
        ])
        .is_ok());
        let migrated_text = std::fs::read_to_string(&migrated).unwrap();
        assert!(migrated_text.starts_with("LIUCAST-GRAPH 2\n"));
        assert_eq!(Graph::from_lcg(&migrated_text).unwrap().nodes.len(), 1);
        assert!(run(vec!["graph".into(), "migrate".into(), json_string.clone()]).is_ok());
        assert!(run(vec!["graph".into(), "validate".into(), migrated_string]).is_ok());
        let _ = std::fs::remove_file(&lcg);
        let _ = std::fs::remove_file(&json_path);
        let _ = std::fs::remove_file(&migrated);
    }

    #[test]
    fn graph_validate_opens_typed_archives_and_rejects_unknown_macros() {
        let path = temporary_output().with_extension("typed-dag");
        let path_arg = path.to_string_lossy().into_owned();
        let validate = || run(vec!["graph".into(), "validate".into(), path_arg.clone()]);
        std::fs::write(&path, "LIUCAST-TYPED-DAG 1\n[[[[1,0,0]],[],[]],[]]\n").unwrap();
        let valid = validate();
        std::fs::write(&path, "LIUCAST-TYPED-DAG 1\n[[[],[[1,5]],[]],[]]\n").unwrap();
        let invalid = validate();
        std::fs::remove_file(&path).unwrap();
        assert!(valid.is_ok());
        assert!(invalid.unwrap_err().contains("UnknownDefinition(5)"));
    }

    #[test]
    fn chat_dry_run_validates_args_without_opening_a_network_session() {
        assert!(run(vec![
            "chat".into(),
            "--platform".into(),
            "twitch".into(),
            "--user".into(),
            "bot".into(),
            "--channel".into(),
            "canal".into(),
            "--token".into(),
            "tok".into(),
            "--dry-run".into(),
        ])
        .is_ok());
        assert!(run(vec![
            "chat".into(),
            "--platform".into(),
            "twitch".into(),
            "--user".into(),
            "bot".into(),
            "--channel".into(),
            "canal".into(),
            "--raw-irc".into(),
            "--dry-run".into(),
        ])
        .is_ok());
        assert!(run(vec![
            "chat".into(),
            "--platform".into(),
            "youtube".into(),
            "--live-chat-id".into(),
            "chat-1".into(),
            "--dry-run".into(),
        ])
        .is_ok());
        assert!(run(vec![
            "chat".into(),
            "--platform".into(),
            "twitch".into(),
            "--dry-run".into()
        ])
        .is_err());
        assert!(run(vec![
            "chat".into(),
            "--platform".into(),
            "youtube".into(),
            "--dry-run".into()
        ])
        .is_err());
    }

    #[test]
    fn chat_tiktok_is_honest_about_requiring_approval() {
        let error = run(vec!["chat".into(), "--platform".into(), "tiktok".into()]).unwrap_err();
        assert!(error.contains("approval"), "error: {error}");
        assert!(error.contains("bridge"), "error: {error}");
        assert!(run(vec!["chat".into(), "--platform".into(), "nope".into()]).is_err());
        assert!(run(vec!["chat".into()]).is_err());
    }

    #[test]
    fn ui_layout_round_trips_through_the_config_file() {
        use liucast_graph::{FilterKind, NodeKind};

        let path = temporary_output().with_extension("json");
        let mut core = UiCore::default();
        let id = core.add_widget(WidgetKind::Camera).unwrap();
        assert!(id > 0);
        save_ui_layout(&mut core, &path);
        let lut = core.palette_add(NodeKind::Filter(FilterKind::Lut)).unwrap();
        core.apply(UiCoreEvent::NodeParamStep {
            node: lut,
            control: liucast_ui_core::InspectorControl::LutIntensity,
            delta: -13,
        })
        .unwrap();
        let draft = core.preview_graph().to_json().unwrap();
        let program = core.snapshot().workspace.program_graph;
        save_ui_layout(&mut core, &path);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("camera"));

        let mut restored = UiCore::default();
        load_ui_layout(&mut restored, &path);
        assert_eq!(restored.preview_graph().to_json().unwrap(), draft);
        assert_eq!(restored.snapshot().workspace.program_graph, program);
        assert!(!restored.snapshot().workspace.can_undo);
        restored.studio_cut().unwrap();
        assert_eq!(
            restored.snapshot().workspace.program_graph,
            *restored.preview_graph()
        );
        restored.select_node(lut).unwrap();
        assert_eq!(
            restored
                .snapshot()
                .node_inspector
                .unwrap()
                .params
                .lut_intensity,
            core.snapshot().node_inspector.unwrap().params.lut_intensity
        );
        assert_eq!(restored.save_layout().unwrap(), text);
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
        // RSS is process-wide: isolate this check from parallel recording tests.
        if std::env::var_os("LIUCAST_HEADLESS_TEST_CHILD").is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tests::ui_headless_is_safe_and_mock_is_explicit",
                    "--nocapture",
                ])
                .env("LIUCAST_HEADLESS_TEST_CHILD", "1")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        assert!(run(vec!["ui".into(), "--headless".into()]).is_ok());
        assert!(run(vec!["ui".into(), "--headless".into(), "--mock".into()]).is_ok());
        assert!(run(vec![
            "ui".into(),
            "--blood-design".into(),
            "--headless".into()
        ])
        .is_ok());
        assert!(run(vec![
            "ui".into(),
            "--blood-design".into(),
            "--headless".into(),
            "--mock".into()
        ])
        .is_err());
        assert!(run(vec!["ui".into(), "--unknown".into()]).is_err());
        // Stability loop: mock events flow, RSS stays bounded and the flag
        // requires headless mode with an explicit value.
        assert!(run(vec![
            "ui".into(),
            "--headless".into(),
            "--mock".into(),
            "--duration-ms".into(),
            "80".into()
        ])
        .is_ok());
        assert!(run(vec![
            "ui".into(),
            "--headless".into(),
            "--duration-ms".into(),
            "40".into()
        ])
        .is_ok());
        assert!(run(vec!["ui".into(), "--duration-ms".into(), "50".into()]).is_err());
        assert!(run(vec![
            "ui".into(),
            "--headless".into(),
            "--duration-ms".into()
        ])
        .is_err());
        assert!(run(vec![
            "ui".into(),
            "--headless".into(),
            "--duration-ms".into(),
            "0".into()
        ])
        .is_err());
        assert!(run(vec![
            "ui".into(),
            "--headless".into(),
            "--duration-ms".into(),
            "abc".into()
        ])
        .is_err());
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
        assert_eq!(defaults.codec, VideoCodec::H264);
        for value in ["h264", "avc", "hevc", "h265", "av1"] {
            let parsed = parse_vaapi_smoke_options(&["--codec".into(), value.into()]).unwrap();
            assert!(matches!(
                parsed.codec,
                VideoCodec::H264 | VideoCodec::H265 | VideoCodec::Av1
            ));
        }
        assert_eq!(
            parse_vaapi_smoke_options(&["--codec".into(), "hevc".into()])
                .unwrap()
                .codec,
            VideoCodec::H265
        );
        assert_eq!(
            parse_vaapi_smoke_options(&["--codec".into(), "av1".into()])
                .unwrap()
                .codec,
            VideoCodec::Av1
        );
        assert!(parse_vaapi_smoke_options(&["--codec".into(), "vp9".into()]).is_err());
        assert!(parse_vaapi_smoke_options(&["--codec".into(), "foo".into()]).is_err());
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
    fn video_smoke_composes_deterministic_dual_canvases() {
        assert!(run(vec!["video-smoke".into()]).is_ok());
        assert!(run(vec!["video-smoke".into(), "--bad".into()]).is_err());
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

        // RAW video + internal AAC-LC audio is a live MKV path.
        let aac_path = temporary_output();
        let aac = run(vec![
            "record".into(),
            "--synthetic".into(),
            "--output".into(),
            aac_path.to_string_lossy().into_owned(),
            "--video-codec".into(),
            "raw".into(),
            "--audio-codec".into(),
            "aac".into(),
            "--container".into(),
            "mkv".into(),
            "--duration-ms".into(),
            "300".into(),
        ]);
        assert!(aac.is_ok(), "{aac:?}");
        let bytes = std::fs::read(&aac_path).unwrap();
        let parsed = liucast_mkv::parse_mkv(&bytes).unwrap();
        assert_eq!(parsed.tracks.len(), 2);
        assert_eq!(parsed.tracks[1].codec_id, "A_AAC");
        assert_eq!(parsed.tracks[1].codec_private, vec![0x11, 0x90]);
        assert!(!parsed
            .blocks
            .iter()
            .filter(|b| b.track_id == 2)
            .collect::<Vec<_>>()
            .is_empty());
        let _ = std::fs::remove_file(aac_path);

        // Opus is contract-only and must fail explicitly.
        let opus = run(vec![
            "record".into(),
            "--synthetic".into(),
            "--video-codec".into(),
            "raw".into(),
            "--audio-codec".into(),
            "opus".into(),
        ]);
        assert!(opus.is_err());
    }

    #[test]
    fn prepare_ui_outputs_needs_keyring_keys_and_honours_output_format() {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::ToggleModule(UiModuleKind::Rtmp))
            .unwrap();
        let empty = liucast_secrets::MemorySecretStore::default();
        let error = prepare_ui_outputs(&core, &empty).unwrap_err();
        assert!(error.contains("falta clave"), "unexpected error: {error}");
        assert!(
            error.contains("platform save-key"),
            "hint must be actionable"
        );

        PlatformCredentialStore::new(&empty)
            .save(PlatformKind::Rtmp, "test-only-key")
            .unwrap();
        let outputs = prepare_ui_outputs(&core, &empty).unwrap();
        assert_eq!(outputs.len(), 1);
        let (output, key) = &outputs[0];
        assert_eq!(key, "test-only-key");
        assert_eq!(output.destination, "rtmp://localhost/live");
        assert_eq!(output.canvas.width, 1920);
        assert_eq!(output.canvas.height, 1080);
        assert_eq!(output.canvas.fps, 60);
        assert_eq!(output.video_bitrate_kbps, 6_000);
        assert!(!output.allow_synthetic);

        // CFG -> FORMATO toggles the draft to 9:16 and the plan follows it.
        core.apply(UiCoreEvent::OpenConfigModule(UiModuleKind::Rtmp))
            .unwrap();
        core.apply(UiCoreEvent::Config(
            liucast_ui_core::ConfigAction::OutputFormatToggle,
        ))
        .unwrap();
        let outputs = prepare_ui_outputs(&core, &empty).unwrap();
        assert_eq!(outputs[0].0.canvas.width, 1080);
        assert_eq!(outputs[0].0.canvas.height, 1920);
        assert_eq!(outputs[0].0.canvas.fps, 30);
    }

    #[test]
    fn ui_events_cover_tabs_layers_config_and_mute_without_network() {
        let mut core = UiCore::default();
        let mut recording = new_ui_recording();
        let path = temporary_output().with_extension("json");
        let mut quit = false;
        apply_ui_event(
            &mut core,
            &mut recording,
            &path,
            UiEvent::SelectLeftTab(LeftTab::Layers),
            &mut quit,
        );
        assert_eq!(core.snapshot().left_tab, LeftTab::Layers);
        apply_ui_event(
            &mut core,
            &mut recording,
            &path,
            UiEvent::AddWidget(WidgetKind::Text),
            &mut quit,
        );
        let id = core.snapshot().selected_widget.unwrap();
        for event in [
            UiEvent::LayerUp(id),
            UiEvent::LayerDown(id),
            UiEvent::LayerToggleVisible(id),
            UiEvent::LayerToggleLock(id),
            UiEvent::OpenConfigWidget(id),
            UiEvent::Config(liucast_ui_core::ConfigAction::WidgetSizeDelta(1)),
            UiEvent::CloseConfig,
            UiEvent::OpenConfigModule(UiModuleKind::Twitch),
            UiEvent::Config(liucast_ui_core::ConfigAction::OutputFormatToggle),
            UiEvent::CloseConfig,
            UiEvent::ToggleMute(AudioChannel::Mic),
            UiEvent::ToggleMute(AudioChannel::System),
            UiEvent::ToggleSolo(AudioChannel::Mic),
            UiEvent::ChannelGainDelta {
                channel: AudioChannel::Mic,
                delta: 1,
            },
        ] {
            apply_ui_event(&mut core, &mut recording, &path, event, &mut quit);
        }

        let snapshot = core.snapshot();
        assert!(snapshot.mic_muted);
        assert!(snapshot.system_muted);
        assert!(snapshot.mic_solo);
        assert_eq!(snapshot.mic_gain_db, 1);
        assert!(snapshot.config.is_none());
        // EMITIR without an enabled Live output never opens a socket.
        apply_ui_event(&mut core, &mut recording, &path, UiEvent::Emit, &mut quit);
        assert!(core
            .snapshot()
            .status
            .contains("sin salidas listas activadas"));
        assert!(!core.controller().is_streaming());
        // Contract modules cannot be enabled as live outputs.
        apply_ui_event(
            &mut core,
            &mut recording,
            &path,
            UiEvent::ToggleModule(UiModuleKind::Srt),
            &mut quit,
        );
        assert!(core.snapshot().status.contains("no se puede activar"));
        assert!(!core.snapshot().enabled_modules.contains(&UiModuleKind::Srt));
        let _ = std::fs::remove_file(&path);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ui_mixer_events_publish_live_microphone_and_master_controls() {
        let mut core = UiCore::default();
        let sink = Arc::new(record_live::PreviewSink::new());
        let mut recording = UiRecording {
            preview: Some(Arc::clone(&sink)),
            ..UiRecording::default()
        };
        let path = PathBuf::from("unused-layout.json");
        let mut quit = false;
        let mut event = |core: &mut UiCore, event| {
            apply_ui_event(core, &mut recording, &path, event, &mut quit)
        };
        event(
            &mut core,
            UiEvent::ChannelGainDelta {
                channel: AudioChannel::Mic,
                delta: -6,
            },
        );
        assert!((sink.audio_mix().0 - 0.5011872).abs() < 0.0001);
        event(
            &mut core,
            UiEvent::ChannelGainDelta {
                channel: AudioChannel::Master,
                delta: 6,
            },
        );
        assert!((sink.audio_mix().1 - 1.9952623).abs() < 0.0001);
        event(&mut core, UiEvent::ToggleMute(AudioChannel::Mic));
        assert_eq!(sink.audio_mix().0, 0.0);
        event(&mut core, UiEvent::ToggleMute(AudioChannel::Mic));
        event(&mut core, UiEvent::ToggleSolo(AudioChannel::System));
        assert_eq!(sink.audio_mix().0, 0.0);
        event(&mut core, UiEvent::ToggleSolo(AudioChannel::Master));
        assert!(sink.audio_mix().0 > 0.0);
        event(&mut core, UiEvent::ToggleMute(AudioChannel::Master));
        assert_eq!(sink.audio_mix(), (0.0, 0.0));
    }
    #[test]
    fn ui_graph_view_events_apply_preset_and_validate_without_network() {
        let mut core = UiCore::default();
        let mut recording = new_ui_recording();
        let path = temporary_output().with_extension("json");
        let mut quit = false;
        for event in [
            UiEvent::SetViewMode(liucast_ui::ViewMode::Nodos),
            UiEvent::ApplyGraphPreset,
            UiEvent::SelectNode(4),
            UiEvent::MoveNode {
                node: 4,
                x: 320,
                y: 70,
            },
            UiEvent::ToggleSubgraph(2),
            UiEvent::BeginLink {
                node: 5,
                port: 0,
                out: true,
            },
            UiEvent::CompleteLink {
                node: 4,
                port: 2,
                out: false,
            },
            UiEvent::CancelLink,
            UiEvent::ToggleNodeBypass(3),
            UiEvent::ToggleNodeMute(6),
            UiEvent::ToggleNodeSolo(4),
        ] {
            apply_ui_event(&mut core, &mut recording, &path, event, &mut quit);
        }
        let snapshot = core.snapshot();
        assert_eq!(snapshot.view_mode, liucast_ui_core::ViewMode::Nodos);
        assert!(snapshot.graph_valid, "{}", snapshot.graph_status);
        assert_eq!(snapshot.selected_node, Some(4));
        let node = snapshot.graph.node(4).unwrap();
        assert_eq!((node.x, node.y), (320, 70));
        assert!(snapshot.graph.subgraph(2).unwrap().collapsed);
        assert!(snapshot.graph.edge_exists(5, 0, 4, 2));
        assert!(snapshot.link_source.is_none());
        assert_eq!(snapshot.graph.nodes.len(), 6);
        assert!(snapshot.graph.node(3).unwrap().bypass);
        assert!(snapshot.graph.node(6).unwrap().muted);
        assert!(snapshot.graph.node(4).unwrap().solo);
        // PREVIEW edits stay isolated until an explicit Cut publishes PROGRAM.
        assert!(!core.controller().graph().node(6).unwrap().muted);
        assert!(!core.controller().graph().node(4).unwrap().solo);
        apply_ui_event(
            &mut core,
            &mut recording,
            &path,
            UiEvent::StudioCut,
            &mut quit,
        );
        assert!(core.controller().graph().node(6).unwrap().muted);
        assert!(core.controller().graph().node(4).unwrap().solo);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ui_graph_multi_selection_palette_and_inspector_events_apply_offline() {
        use liucast_ui_core::PaletteCategory;
        let mut core = UiCore::default();
        let mut recording = new_ui_recording();
        let path = temporary_output().with_extension("json");
        let mut quit = false;
        let mut apply = |core: &mut UiCore, event: UiEvent| {
            apply_ui_event(core, &mut recording, &path, event, &mut quit);
        };
        apply(&mut core, UiEvent::SetViewMode(liucast_ui::ViewMode::Nodos));
        apply(&mut core, UiEvent::ToggleNodeSelection(1));
        apply(&mut core, UiEvent::ToggleNodeSelection(3));
        assert_eq!(core.snapshot().selected_nodes, vec![1, 3]);
        apply(&mut core, UiEvent::BeginMarquee { x: 0, y: 0 });
        apply(&mut core, UiEvent::UpdateMarquee { x: 150, y: 60 });
        apply(&mut core, UiEvent::EndMarquee);
        assert_eq!(core.snapshot().selected_nodes, vec![1, 3]);
        assert!(core.snapshot().marquee.is_none());
        apply(&mut core, UiEvent::ToggleSnapGrid);
        assert!(core.snapshot().snap_enabled);
        apply(
            &mut core,
            UiEvent::MoveNodes(vec![(1, 48, 49), (3, 168, 49)]),
        );
        let one = core.snapshot().graph.node(1).unwrap().clone();
        assert_eq!((one.x, one.y), (48, 48));
        apply(&mut core, UiEvent::ToggleSnapGrid);
        apply(
            &mut core,
            UiEvent::DisconnectPort {
                node: 4,
                port: 2,
                out: false,
            },
        );
        assert!(!core.snapshot().graph.edge_exists(5, 0, 4, 2));
        apply(&mut core, UiEvent::DisconnectNode(5));
        assert!(core.snapshot().graph_valid);

        apply(
            &mut core,
            UiEvent::SetPaletteCategory(PaletteCategory::Widget),
        );
        for ch in "chat".chars() {
            apply(&mut core, UiEvent::PaletteChar(ch));
        }
        assert!(core
            .snapshot()
            .palette_results
            .contains(&liucast_graph::NodeKind::Widget(
                liucast_graph::WidgetNodeKind::Chat
            )));
        apply(
            &mut core,
            UiEvent::PaletteAdd(liucast_graph::NodeKind::Widget(
                liucast_graph::WidgetNodeKind::Chat,
            )),
        );
        let chat = core
            .snapshot()
            .selected_node
            .expect("palette node selected");
        assert!(core.snapshot().graph.node(chat).is_some());
        assert!(core.controller().graph().node(chat).is_none());
        apply(&mut core, UiEvent::StudioCut);
        assert!(core.controller().graph().node(chat).is_some());
        assert!(
            core.snapshot().graph_valid,
            "{}",
            core.snapshot().graph_status
        );
        apply(&mut core, UiEvent::TogglePalette);
        apply(&mut core, UiEvent::TogglePalette);
        apply(&mut core, UiEvent::PaletteBackspace);

        // Inspector edits on the MIC ALSA node (2): gain + mute.
        apply(&mut core, UiEvent::SelectNode(2));
        apply(&mut core, UiEvent::NodeGainDelta { node: 2, delta: -6 });
        apply(&mut core, UiEvent::ToggleNodeParamMute(2));
        let inspector = core.snapshot().node_inspector.expect("inspector");
        assert_eq!(inspector.params.gain_db, -6);
        assert!(inspector.params.mute);
        // TEXTO node (5): mock + typed text.
        apply(&mut core, UiEvent::SelectNode(5));
        apply(&mut core, UiEvent::ToggleNodeMock(5));
        apply(&mut core, UiEvent::ToggleNodeTextFocus(5));
        apply(&mut core, UiEvent::NodeTextChar { node: 5, ch: 'H' });
        apply(&mut core, UiEvent::InspectorChar('I'));
        assert_eq!(core.snapshot().node_inspector.unwrap().params.text, "HI");
        apply(&mut core, UiEvent::InspectorBackspace);
        apply(&mut core, UiEvent::BlurInspector);
        assert!(!core.snapshot().inspector_text_focus);
        // Output node (4): ingest edit through the focused field.
        apply(&mut core, UiEvent::SelectNode(4));
        apply(&mut core, UiEvent::ToggleNodeIngestFocus(4));
        apply(&mut core, UiEvent::NodeIngestChar { node: 4, ch: '2' });
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.ingest,
            "grabacion.mkv2"
        );
        apply(&mut core, UiEvent::NodeIngestBackspace(4));
        apply(&mut core, UiEvent::BlurInspector);
        // Camera node from palette: crop/scale edits.
        apply(
            &mut core,
            UiEvent::PaletteAdd(liucast_graph::NodeKind::Widget(
                liucast_graph::WidgetNodeKind::Camera,
            )),
        );
        let camera = core.snapshot().selected_node.expect("camera selected");
        apply(
            &mut core,
            UiEvent::NodeCropDelta {
                node: camera,
                delta: 10,
            },
        );
        apply(
            &mut core,
            UiEvent::NodeScaleDelta {
                node: camera,
                delta: 5,
            },
        );
        let params = core.snapshot().node_inspector.unwrap().params;
        assert_eq!(params.crop_percent, 10);
        assert_eq!(params.scale_tenths, 15);
        // Delete the selected node and clear the selection remaining empty.
        apply(&mut core, UiEvent::DeleteSelectedNodes);
        assert!(core.snapshot().graph.node(camera).is_none());
        assert!(core.snapshot().selected_nodes.is_empty());
        apply(&mut core, UiEvent::ClearNodeSelection);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn stream_key_resolution_prefers_stdin_and_never_echoes_the_key() {
        // Explicit flag still works for backwards compatibility.
        let key = resolve_stream_key(Some("abc".into()), false, || {
            panic!("stdin reader must not run when --stream-key is given")
        })
        .unwrap();
        assert_eq!(key, "abc");
        // --stream-key-stdin uses the reader callback.
        let key = resolve_stream_key(None, true, || Ok("from-stdin".into())).unwrap();
        assert_eq!(key, "from-stdin");
        // Both flags together, neither flag, and a failing reader are rejected
        // with messages that never contain the secret value.
        assert!(resolve_stream_key(Some("secret".into()), true, || Ok("x".into())).is_err());
        assert!(resolve_stream_key(None, false, || Ok("x".into())).is_err());
        let error =
            resolve_stream_key(None, true, || Err("stdin estaba vacio".into())).unwrap_err();
        assert!(!error.contains("secret"));
    }

    #[test]
    fn platform_save_key_rejects_missing_or_empty_keys_without_touching_keyring() {
        assert!(run(vec![
            "platform".into(),
            "save-key".into(),
            "--platform".into(),
            "twitch".into()
        ])
        .is_err());
        assert!(run(vec![
            "platform".into(),
            "save-key".into(),
            "--platform".into(),
            "twitch".into(),
            "--stream-key".into(),
            "   ".into()
        ])
        .is_err());
        assert!(run(vec![
            "platform".into(),
            "save-key".into(),
            "--platform".into(),
            "nope".into(),
            "--stream-key".into(),
            "k".into()
        ])
        .is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn preview_filter_edit_keeps_capture_but_rejects_source_changes() {
        let original = Graph::preset_local_mkv_1min();
        let mut rewired = original.clone();
        assert!(rewired.disconnect(3, 0, 4, 0));
        rewired.connect(1, 0, 4, 0).unwrap();
        assert!(preview_filter_edit(&original, &rewired));
        assert!(preview_filter_edit(&rewired, &original));
        let mut edited = original.clone();
        let filter = edited
            .nodes
            .iter_mut()
            .find(|node| {
                matches!(
                    node.kind,
                    liucast_graph::NodeKind::Filter(liucast_graph::FilterKind::ColorDitherNoise)
                )
            })
            .unwrap();
        filter.bypass = !filter.bypass;
        assert!(preview_filter_edit(&original, &edited));
        edited
            .nodes
            .iter_mut()
            .find(|node| node.id == 1)
            .unwrap()
            .muted = true;
        assert!(!preview_filter_edit(&original, &edited));
    }
}
