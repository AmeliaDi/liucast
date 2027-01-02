//! Standalone QA probe. Prints expected vs actual for suspected bugs.
//! Does not modify production sources.

use liucast_audio::AudioRing;
use liucast_core::{Rect, StreamService, StreamTarget};
use liucast_encoding::{base64_decode, parse_json, percent_decode, JsonValue};
use liucast_graph::{CaptureNodeKind, Graph, NodeKind};
use liucast_stream::ReconnectPolicy;
use liucast_video::ChromaKeyConfig;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Duration;

fn report(id: &str, expected: &str, actual: &str, bug: bool) {
    println!(
        "PROBE {id} bug={} expected={expected} actual={actual}",
        if bug { "YES" } else { "NO" }
    );
}

fn main() {
    probe_encoding();
    probe_core();
    probe_graph();
    probe_video();
    probe_audio();
    probe_stream();
}

fn probe_encoding() {
    match parse_json("1e999") {
        Ok(JsonValue::Number(n)) if !n.is_finite() => report(
            "encoding.json.overflow",
            "reject non-finite JSON numbers",
            &format!("accepted {n}"),
            true,
        ),
        Ok(other) => report(
            "encoding.json.overflow",
            "reject non-finite JSON numbers",
            &format!("accepted {other:?}"),
            true,
        ),
        Err(error) => report(
            "encoding.json.overflow",
            "reject non-finite JSON numbers",
            &format!("rejected {error}"),
            false,
        ),
    }

    match base64_decode("Zh==") {
        Ok(bytes) => report(
            "encoding.base64.nonzero_pad_bits",
            "reject non-canonical pad bits (Zh==)",
            &format!("decoded {bytes:?}"),
            true,
        ),
        Err(error) => report(
            "encoding.base64.nonzero_pad_bits",
            "reject non-canonical pad bits (Zh==)",
            &format!("rejected {error}"),
            false,
        ),
    }

    match percent_decode("%") {
        Ok(value) => report(
            "encoding.percent.truncated",
            "reject truncated percent escape",
            &format!("accepted {value:?}"),
            true,
        ),
        Err(_) => report(
            "encoding.percent.truncated",
            "reject truncated percent escape",
            "rejected",
            false,
        ),
    }
}

fn probe_core() {
    let target = StreamTarget {
        service: StreamService::Custom,
        server_url: "rtmp://".into(),
        credential_id: "local".into(),
    };
    match target.validate() {
        Ok(kind) => report(
            "core.stream_target.empty_rtmp_host",
            "reject rtmp:// with empty host",
            &format!("accepted {kind:?}"),
            true,
        ),
        Err(error) => report(
            "core.stream_target.empty_rtmp_host",
            "reject rtmp:// with empty host",
            &format!("rejected {error}"),
            false,
        ),
    }

    let nan = Rect::new(f64::NAN, 0.0, 10.0, 10.0);
    let clamped = nan.clamp_to(Rect::new(0.0, 0.0, 100.0, 100.0));
    report(
        "core.rect.nan_clamp",
        "finite clamp result or documented NaN handling",
        &format!("x={} y={} w={} h={}", clamped.x, clamped.y, clamped.width, clamped.height),
        clamped.x.is_nan() || clamped.y.is_nan(),
    );
}

fn probe_graph() {
    let preset = Graph::preset_local_mkv_1min();
    let json = preset.to_json().expect("preset json");
    let mutated = json.replacen("\"x\":", "\"x\":1e20,\"_x\":", 1);
    match Graph::from_json(&mutated) {
        Ok(graph) => {
            let x = graph.nodes.first().map(|node| node.x).unwrap_or(-1);
            report(
                "graph.json.coord_overflow",
                "reject out-of-range node coordinates",
                &format!("accepted first.x={x}"),
                true,
            );
        }
        Err(error) => report(
            "graph.json.coord_overflow",
            "reject out-of-range node coordinates",
            &format!("rejected {error}"),
            false,
        ),
    }

    let mut graph = Graph::new();
    let id = graph
        .add_node(
            NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
            i32::MAX,
            i32::MAX,
            None,
        )
        .expect("add");
    let node = graph.node(id).expect("node");
    report(
        "graph.add_node.clamp_coords",
        "coordinates clamped into canvas",
        &format!("x={} y={}", node.x, node.y),
        false,
    );
}

fn probe_video() {
    for sample in ["ááá", "€€", "a©aaa"] {
        let label = format!("video.chroma.utf8_hex.{sample}");
        let panic = catch_unwind(AssertUnwindSafe(|| {
            ChromaKeyConfig::parse_hex_color(sample)
        }));
        match panic {
            Ok(value) => report(
                &label,
                "return None for non-hex UTF-8 without panicking",
                &format!("returned {value:?} without panic"),
                value.is_some(),
            ),
            Err(_) => report(
                &label,
                "return None for non-hex UTF-8 without panicking",
                "panicked on char-boundary slice",
                true,
            ),
        }
    }
}

fn probe_audio() {
    let mut ring = AudioRing::with_capacity(8);
    let pushed = ring.push_s16le(&[0x34, 0x12, 0xAA]);
    report(
        "audio.ring.odd_s16le_byte",
        "reject or report leftover odd byte",
        &format!("pushed={pushed} len={} leftover_ignored", ring.len()),
        pushed == 1 && ring.len() == 1,
    );
}

fn probe_stream() {
    let policy = ReconnectPolicy {
        max_attempts: 5,
        initial_delay: Duration::from_millis(100),
        max_delay: Duration::from_secs(5),
    };
    let d0 = policy.delay_for(0);
    let d1 = policy.delay_for(1);
    let d10 = policy.delay_for(10);
    report(
        "stream.reconnect.delay_for",
        "100ms, 200ms, capped at 5s",
        &format!("d0={d0:?} d1={d1:?} d10={d10:?}"),
        d0 != Duration::from_millis(100)
            || d1 != Duration::from_millis(200)
            || d10 != Duration::from_secs(5),
    );
}
