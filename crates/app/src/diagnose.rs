//! Repeatable peripheral diagnose loop.
//!
//! Host probes collect integers and short status strings. Blood ABI v13 owns
//! classification, mock scenarios, fingerprinting and retry interval.
//! Logs never include restore tokens, stream keys or OAuth secrets.

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use liucast_blood::{diagnose_cycle, DiagnoseSnapshot};
use liucast_capture::{inspect_peripherals, CaptureAvailability};
use liucast_encoder::{Availability, EncoderBackendKind, EncoderRegistry};
use liucast_hw_probe::{probe as probe_hardware, ProbeOptions};

use crate::outln;

const STATUS_UNAVAILABLE: u32 = 0;
const STATUS_DETECTED: u32 = 1;
const STATUS_LIVE: u32 = 2;
const STATUS_ERROR: u32 = 3;
const STATUS_DENIED: u32 = 4;
const STATUS_TIMEOUT: u32 = 5;

pub fn run(arguments: &[String]) -> Result<(), String> {
    let mut cycles = 1_u32;
    let mut watch = false;
    let mut mock = 0_u32;
    let mut snapshot: Option<PathBuf> = None;
    let mut portal_session = false;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--cycles" => {
                index += 1;
                cycles = arguments
                    .get(index)
                    .ok_or_else(|| "missing --cycles value".to_string())?
                    .parse()
                    .map_err(|_| "invalid --cycles value".to_string())?;
                if cycles == 0 {
                    return Err("--cycles must be greater than 0".into());
                }
            }
            "--watch" => watch = true,
            "--mock" => {
                index += 1;
                mock = parse_mock(
                    arguments
                        .get(index)
                        .ok_or_else(|| "missing --mock value".to_string())?,
                )?;
            }
            "--snapshot" => {
                index += 1;
                snapshot = Some(PathBuf::from(
                    arguments
                        .get(index)
                        .ok_or_else(|| "missing --snapshot value".to_string())?,
                ));
            }
            "--portal-session" => portal_session = true,
            other => {
                return Err(format!(
                    "unknown diagnose option `{other}`; usage: liucast diagnose [--cycles N] [--watch] [--mock monitor-change|audio-disconnect|portal-fail|permission-denied] [--snapshot PATH] [--portal-session]"
                ));
            }
        }
        index += 1;
    }

    let mut prev = 0_u32;
    let mut cycle = 1_u32;
    loop {
        let report = collect(cycle, mock, prev, portal_session)?;
        emit(&report);
        if let Some(path) = &snapshot {
            write_snapshot(path, &report)?;
        }
        prev = report.decision.fingerprint;
        if !watch && cycle >= cycles {
            break;
        }
        thread::sleep(Duration::from_millis(u64::from(report.decision.retry_ms)));
        cycle = cycle.saturating_add(1);
        if !watch && cycle > cycles {
            break;
        }
    }
    Ok(())
}

struct CycleReport {
    decision: liucast_blood::DiagnoseDecision,
    lines: Vec<String>,
}

fn collect(cycle: u32, mock: u32, prev: u32, portal_session: bool) -> Result<CycleReport, String> {
    let peripherals = inspect_peripherals(portal_session);
    let hardware = probe_hardware(&ProbeOptions {
        refresh: false,
        ..ProbeOptions::default()
    })
    .map_err(|error| format!("hw-probe: {error}"))?;
    let vaapi = EncoderRegistry::platform()
        .backends()
        .into_iter()
        .find(|info| info.kind == EncoderBackendKind::Vaapi);

    let portal = portal_status(&peripherals.display);
    let pipewire = if peripherals.display.pipewire_library && peripherals.display.pipewire_socket {
        STATUS_LIVE
    } else if peripherals.display.pipewire_library {
        STATUS_DETECTED
    } else {
        STATUS_UNAVAILABLE
    };
    let drm_card = peripherals
        .display
        .drm_cards
        .iter()
        .find(|card| card.master || card.width > 0)
        .or_else(|| peripherals.display.drm_cards.first());
    let drm = drm_status(drm_card);
    let alsa = alsa_status(&peripherals.audio);
    let vaapi_status = vaapi
        .as_ref()
        .map(|info| encoder_status(info.availability))
        .unwrap_or(STATUS_UNAVAILABLE);
    let dxgi = capture_status(peripherals.display.dxgi);
    let wgc = capture_status(peripherals.display.wgc);
    let wasapi = capture_status(peripherals.audio.wasapi);

    let snapshot = DiagnoseSnapshot {
        cycle,
        mock,
        prev_fingerprint: prev,
        portal,
        portal_width: peripherals.display.portal_width,
        portal_height: peripherals.display.portal_height,
        portal_stride: peripherals.display.portal_stride,
        portal_format: peripherals.display.portal_format,
        pipewire,
        drm,
        drm_width: drm_card.map(|card| card.width).unwrap_or(0),
        drm_height: drm_card.map(|card| card.height).unwrap_or(0),
        drm_stride: drm_card.map(|card| card.stride).unwrap_or(0),
        alsa,
        alsa_rate: peripherals.audio.rate,
        alsa_channels: u32::from(peripherals.audio.channels),
        alsa_xruns: peripherals.audio.xruns,
        gpus: hardware.gpus.len() as u32,
        vaapi: vaapi_status,
        dxgi,
        wgc,
        wasapi,
    };
    let decision = diagnose_cycle(snapshot).map_err(|error| format!("blood diagnose: {error}"))?;

    let mut lines = Vec::new();
    let os_code = host_os_code();
    let platform_state = liucast_blood::platform_capture_state(os_code).unwrap_or(0);
    lines.push(format!(
        "diagnose target_os={} target_arch={} platform_capture={} cycle={} mock={} overall={} changed={} fingerprint={:08x} retry_ms={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        platform_capture_name(platform_state),
        decision.cycle,
        mock_name(decision.mock),
        status_name(decision.overall),
        u8::from(decision.changed),
        decision.fingerprint,
        decision.retry_ms
    ));
    lines.push(format!(
        "portal target_os={} backend_state={} session={} timeout_ms={} wayland={} dbus={} bus={} size={}x{} stride={} format={} state={} error={}",
        std::env::consts::OS,
        status_name(decision.portal),
        u8::from(peripherals.display.portal_session),
        peripherals.display.portal_timeout_ms,
        u8::from(peripherals.display.portal_wayland),
        u8::from(peripherals.display.portal_dbus),
        u8::from(peripherals.display.portal_session_bus),
        peripherals.display.portal_width,
        peripherals.display.portal_height,
        peripherals.display.portal_stride,
        peripherals.display.portal_format,
        status_name(decision.portal),
        redact(&peripherals.display.portal_error)
    ));
    lines.push(format!(
        "pipewire target_os={} backend_state={} dlopen={} socket={} state={}",
        std::env::consts::OS,
        status_name(decision.pipewire),
        u8::from(peripherals.display.pipewire_library),
        u8::from(peripherals.display.pipewire_socket),
        status_name(decision.pipewire)
    ));
    if peripherals.display.drm_cards.is_empty() {
        lines.push(format!(
            "drm target_os={} backend_state={} cards=0 state={}",
            std::env::consts::OS,
            status_name(decision.drm),
            status_name(decision.drm)
        ));
    }
    for card in &peripherals.display.drm_cards {
        lines.push(format!(
            "drm target_os={} backend_state={} path={} crtcs={} connectors={} GETRESOURCES/GETCRTC/GETFB2 size={}x{} stride={} format=0x{:08x} master={} state={} error={}",
            std::env::consts::OS,
            status_name(decision.drm),
            card.path,
            card.crtcs,
            card.connectors,
            card.width,
            card.height,
            card.stride,
            card.format,
            u8::from(card.master),
            status_name(decision.drm),
            redact(&card.error)
        ));
    }
    lines.push(format!(
        "alsa target_os={} backend_state={} libasound={} device={} rate={} channels={} latency_us={} recover={} xruns={} state={} error={}",
        std::env::consts::OS,
        status_name(decision.alsa),
        u8::from(peripherals.audio.library),
        peripherals.audio.device,
        peripherals.audio.rate,
        peripherals.audio.channels,
        peripherals.audio.latency_us,
        u8::from(peripherals.audio.recover),
        peripherals.audio.xruns,
        status_name(decision.alsa),
        redact(&peripherals.audio.error)
    ));
    lines.push(format!(
        "windows target_os={} dxgi={} wgc={} wasapi={}",
        std::env::consts::OS,
        status_name(dxgi),
        status_name(wgc),
        status_name(wasapi)
    ));
    lines.push(format!(
        "gpu target_os={} target_arch={} count={} cache={:?} path={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        hardware.gpus.len(),
        hardware.cache.state,
        hardware
            .cache
            .path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "none".into())
    ));
    for gpu in &hardware.gpus {
        lines.push(format!(
            "gpu pci={} {:04x}:{:04x} vram_bytes={} name={}",
            gpu.id.pci_address,
            gpu.vendor_id,
            gpu.device_id,
            gpu.vram_total_bytes
                .map(|value| value.to_string())
                .unwrap_or_else(|| "unknown".into()),
            gpu.name
        ));
    }
    for node in render_nodes() {
        lines.push(format!("gpu render_node={node}"));
    }
    if let Some(info) = vaapi {
        lines.push(format!(
            "vaapi target_os={} backend_state={} libva state={} codecs={} reason={}",
            std::env::consts::OS,
            status_name(decision.vaapi),
            status_name(decision.vaapi),
            info.supported_codecs
                .iter()
                .map(|codec| codec.name())
                .collect::<Vec<_>>()
                .join("+"),
            redact(&info.reason)
        ));
    } else {
        lines.push(format!(
            "vaapi target_os={} backend_state={} libva state={} reason=backend missing",
            std::env::consts::OS,
            status_name(decision.vaapi),
            status_name(decision.vaapi)
        ));
    }
    Ok(CycleReport { decision, lines })
}

fn emit(report: &CycleReport) {
    for line in &report.lines {
        liucast_log::info!("diagnose", "{line}");
        outln!("{line}");
    }
}

fn write_snapshot(path: &PathBuf, report: &CycleReport) -> Result<(), String> {
    let mut text = String::new();
    text.push_str(&format!(
        "cycle={} mock={} fingerprint={:08x} overall={}\n",
        report.decision.cycle,
        report.decision.mock,
        report.decision.fingerprint,
        report.decision.overall
    ));
    for line in &report.lines {
        text.push_str(line);
        text.push('\n');
    }
    if text.to_ascii_lowercase().contains("token") || text.to_ascii_lowercase().contains("secret") {
        return Err("diagnose snapshot refused a token or secret field".into());
    }
    fs::write(path, text).map_err(|error| format!("write snapshot {}: {error}", path.display()))
}

fn parse_mock(value: &str) -> Result<u32, String> {
    match value {
        "live" | "0" => Ok(0),
        "monitor-change" | "1" => Ok(1),
        "audio-disconnect" | "2" => Ok(2),
        "portal-fail" | "3" => Ok(3),
        "permission-denied" | "4" => Ok(4),
        other => Err(format!("unknown mock `{other}`")),
    }
}

fn mock_name(mock: u32) -> &'static str {
    match mock {
        1 => "monitor-change",
        2 => "audio-disconnect",
        3 => "portal-fail",
        4 => "permission-denied",
        _ => "live",
    }
}

fn host_os_code() -> u32 {
    match std::env::consts::OS {
        "linux" => 1,
        "windows" => 2,
        "macos" => 3,
        _ => 4,
    }
}

fn platform_capture_name(state: u32) -> &'static str {
    match state {
        2 => "Host",
        1 => "Pending",
        _ => "Unsupported",
    }
}

fn status_name(status: u32) -> &'static str {
    match status {
        STATUS_DETECTED => "Detected",
        STATUS_LIVE => "Live",
        STATUS_ERROR => "Error",
        STATUS_DENIED => "Denied",
        STATUS_TIMEOUT => "Timeout",
        _ => "Unavailable",
    }
}

fn capture_status(availability: CaptureAvailability) -> u32 {
    match availability {
        CaptureAvailability::Live => STATUS_LIVE,
        CaptureAvailability::Detected
        | CaptureAvailability::Contract
        | CaptureAvailability::Pending => STATUS_DETECTED,
        CaptureAvailability::Unavailable => STATUS_UNAVAILABLE,
    }
}

fn encoder_status(availability: Availability) -> u32 {
    match availability {
        Availability::Live => STATUS_LIVE,
        Availability::Detected | Availability::Contract | Availability::Pending => STATUS_DETECTED,
        Availability::Unavailable => STATUS_UNAVAILABLE,
    }
}

fn portal_status(display: &liucast_capture::DisplayInspect) -> u32 {
    let error = display.portal_error.to_ascii_lowercase();
    if error.contains("timed out") || error.contains("timeout") {
        return STATUS_TIMEOUT;
    }
    if error.contains("denied") || error.contains("cancel") || error.contains("permission") {
        return STATUS_DENIED;
    }
    if !display.portal_error.is_empty() {
        return STATUS_ERROR;
    }
    if display.portal_session && display.portal_width > 0 && display.portal_height > 0 {
        return STATUS_LIVE;
    }
    if display.portal_wayland
        && display.portal_session_bus
        && display.portal_dbus
        && display.pipewire_library
    {
        return STATUS_DETECTED;
    }
    STATUS_UNAVAILABLE
}

fn drm_status(card: Option<&liucast_capture::DrmCardInspect>) -> u32 {
    let Some(card) = card else {
        return STATUS_UNAVAILABLE;
    };
    let error = card.error.to_ascii_lowercase();
    if error.contains("permission denied") {
        return STATUS_DENIED;
    }
    if card.master && card.width > 0 {
        return STATUS_LIVE;
    }
    if card.crtcs > 0 {
        return STATUS_DETECTED;
    }
    if !card.error.is_empty() {
        return STATUS_ERROR;
    }
    STATUS_DETECTED
}

fn alsa_status(audio: &liucast_capture::AudioInspect) -> u32 {
    if !audio.library {
        return STATUS_UNAVAILABLE;
    }
    let error = audio.error.to_ascii_lowercase();
    if error.contains("permission denied") {
        return STATUS_DENIED;
    }
    if !audio.error.is_empty() {
        return STATUS_ERROR;
    }
    if audio.rate > 0 && audio.channels > 0 {
        STATUS_LIVE
    } else {
        STATUS_DETECTED
    }
}

fn render_nodes() -> Vec<String> {
    let mut nodes: Vec<String> = fs::read_dir("/dev/dri")
        .ok()
        .into_iter()
        .flat_map(|entries| entries.filter_map(Result::ok))
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            name.strip_prefix("renderD")
                .filter(|suffix| !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()))
                .map(|_| entry.path().display().to_string())
        })
        .collect();
    nodes.sort();
    nodes
}

fn redact(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if lower.contains("token") || lower.contains("secret") || lower.contains("password") {
        "[REDACTED]".into()
    } else if value.is_empty() {
        "none".into()
    } else {
        value.to_string()
    }
}
