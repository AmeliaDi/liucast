//! Typed node graph model for LiuCast: ports, DAG validation, collapsible
//! subgraphs, deterministic serialization and the one-click
//! `local-mkv-1min` preset.
//!
//! This crate owns the *plan*: nodes, typed ports and edges. It does not open
//! capture devices, encoders or sockets; availability is derived from the
//! real capture/transport/platform layers so the UI never shows a fake live
//! state.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use liucast_blood::{DagAvailability, DagDependency, DagEffectiveness};
use liucast_capture::{CaptureAvailability, CaptureBackendKind, CaptureRegistry};
use liucast_codec::{AudioCodec, VideoCodec};
use liucast_encoding::{parse_json, to_json, JsonValue};
use liucast_platform::{PlatformKind, PlatformRegistry};
use liucast_transport::{protocol_statuses, TransportAvailability, TransportProtocol};

#[cfg(feature = "obs-sidecar")]
pub mod obs;
pub mod realtime;

fn topology(sources: &[bool], edges: &[(u32, u32)]) -> Result<(Vec<u32>, Vec<bool>), GraphError> {
    use liucast_blood::{dag_reachability, BloodError, DagOrderError};
    match dag_reachability(sources, edges) {
        Ok(plan) => Ok(plan),
        Err(DagOrderError::Cycle) => Err(GraphError::Cycle),
        Err(DagOrderError::Bounds) => Err(GraphError::TopologyBounds),
        Err(DagOrderError::Ports) => Err(GraphError::TopologyRuntime(BloodError::BloodStatus(4))),
        // Preserve offline/project validation in builds without a Blood library.
        Err(DagOrderError::Runtime(error @ BloodError::Unavailable(_))) => {
            static WARN: std::sync::Once = std::sync::Once::new();
            WARN.call_once(|| liucast_log::warn!("graph", "using Rust topology fallback: {error}"));
            fallback_topology(sources, edges)
        }
        Err(DagOrderError::Runtime(error)) => Err(GraphError::TopologyRuntime(error)),
    }
}

fn fallback_topology(
    sources: &[bool],
    edges: &[(u32, u32)],
) -> Result<(Vec<u32>, Vec<bool>), GraphError> {
    let nodes = sources.len();
    let mut reached = sources.to_vec();
    let mut incoming = vec![0; nodes];
    let mut outgoing = vec![Vec::new(); nodes];
    for &(a, b) in edges {
        let to = incoming
            .get_mut(b as usize)
            .ok_or(GraphError::TopologyBounds)?;
        *to += 1;
        outgoing
            .get_mut(a as usize)
            .ok_or(GraphError::TopologyBounds)?
            .push(b);
    }
    let mut ready: BTreeSet<_> = (0..nodes as u32)
        .filter(|&i| incoming[i as usize] == 0)
        .collect();
    let mut order = Vec::with_capacity(nodes);
    while let Some(node) = ready.pop_first() {
        order.push(node);
        for &next in &outgoing[node as usize] {
            reached[next as usize] |= reached[node as usize];
            incoming[next as usize] -= 1;
            if incoming[next as usize] == 0 {
                ready.insert(next);
            }
        }
    }
    if order.len() != nodes {
        return Err(GraphError::Cycle);
    }
    Ok((order, reached))
}

fn branch_masks(
    nodes: usize,
    targets: &[u32],
    edges: &[(u32, u32)],
) -> Result<Vec<u32>, GraphError> {
    use liucast_blood::{dag_branch_masks, BloodError, DagOrderError};
    match dag_branch_masks(nodes, targets, edges) {
        Ok(masks) => Ok(masks),
        Err(DagOrderError::Runtime(BloodError::Unavailable(_))) => {
            // Inputs have already been validated and indexed in topological order.
            let mut incoming = vec![Vec::new(); nodes];
            for &(from, to) in edges {
                incoming[to as usize].push(from as usize);
            }

            let mut masks = vec![0; nodes];
            for (bit, &target) in targets.iter().enumerate() {
                masks[target as usize] = 1 << bit;
            }
            for (to, upstream) in incoming.iter().enumerate().rev() {
                for &from in upstream {
                    masks[from] |= masks[to];
                }
            }
            Ok(masks)
        }
        Err(DagOrderError::Bounds) => Err(GraphError::TopologyBounds),
        Err(DagOrderError::Cycle) => Err(GraphError::Cycle),
        Err(DagOrderError::Ports) => Err(GraphError::TopologyRuntime(BloodError::BloodStatus(4))),
        Err(DagOrderError::Runtime(error)) => Err(GraphError::TopologyRuntime(error)),
    }
}

fn fallback_degradation(nodes: &[DagAvailability]) -> Vec<DagEffectiveness> {
    use DagEffectiveness::*;
    let mut states = Vec::with_capacity(nodes.len());
    for node in nodes {
        let state = if node.muted {
            Muted
        } else if node.outside_solo {
            OutsideSolo
        } else if node.bypassed {
            Transparent
        } else if node.unavailable {
            Unavailable
        } else {
            node.required
                .iter()
                .copied()
                .find(|dependency| match dependency {
                    DagDependency::Producer(slot) => states.get(*slot as usize) != Some(&Active),
                    DagDependency::BrokenBypass(_) => true,
                })
                .map_or(Active, Blocked)
        };
        states.push(state);
    }
    states
}

pub const SCHEMA_VERSION: u32 = 1;

/// Header line of the `.lcg` graph archive: `LIUCAST-GRAPH <version>`.
pub const LCG_HEADER: &str = "LIUCAST-GRAPH";
/// Current `.lcg` archive version. The embedded JSON document keeps its own
/// `schema_version = 1` so `to_json`/`from_json` stay byte-compatible.
pub const LCG_VERSION: u32 = 2;
/// Built-in presets accepted by [`Graph::preset`], in stable order.
pub const PRESETS: &[&str] = &["16:9-twitch", "dual-16x9-9x16", "local-mkv-1min"];

/// Node box size in graph-local pixels (relative to the graph panel origin).
pub const NODE_WIDTH: i32 = 104;
pub const NODE_HEIGHT: i32 = 34;
/// Pixel size of the cached per-node thumbnail (matches the UI bitmap
/// thumbnail slot inside a node box).
pub const THUMBNAIL_WIDTH: u32 = 12;
pub const THUMBNAIL_HEIGHT: u32 = 10;
/// Hard bound on the number of thumbnails kept per runner (one per node).
pub const MAX_THUMBNAILS: usize = 128;
/// Largest `x`/`y` a node origin may take inside the graph canvas.
pub const GRAPH_MAX_X: i32 = 492;
pub const GRAPH_MAX_Y: i32 = 260;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum PortKind {
    Video,
    Audio,
    Widget,
    Control,
}

impl PortKind {
    pub const ALL: [Self; 4] = [Self::Video, Self::Audio, Self::Widget, Self::Control];

    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Video => "VIDEO",
            Self::Audio => "AUDIO",
            Self::Widget => "WIDGET",
            Self::Control => "CONTROL",
        }
    }

    /// Stable palette slot used by the renderer for ports and wires.
    pub const fn slot(self) -> u8 {
        match self {
            Self::Video => 0,
            Self::Audio => 1,
            Self::Widget => 2,
            Self::Control => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum PortCodec {
    Any,
    Video(VideoCodec),
    Audio(AudioCodec),
}

impl PortCodec {
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Any => "ANY",
            Self::Video(VideoCodec::H264) => "H264",
            Self::Video(VideoCodec::H265) => "H265",
            Self::Video(VideoCodec::Av1) => "AV1",
            Self::Video(VideoCodec::Vp9) => "VP9",
            Self::Video(VideoCodec::RawRgba) => "RGBA",
            Self::Audio(AudioCodec::AacLc) => "AAC",
            Self::Audio(AudioCodec::Opus) => "OPUS",
            Self::Audio(AudioCodec::Flac) => "FLAC",
            Self::Audio(AudioCodec::PcmS16Le) => "PCM",
        }
    }

    pub fn compatible(self, other: Self) -> bool {
        matches!(self, Self::Any) || matches!(other, Self::Any) || self == other
    }
}

/// Uncompressed video layout carried by a `VideoFrame` port.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum VideoLayout {
    Rgba8,
    Bgra8,
    /// Packed 8-bit opaque layout with a padding byte (alpha ignored).
    Bgrx8,
    Rgbx8,
    Nv12,
    Yuv420p,
    /// 10-bit semi-planar (4:2:0, P010), carried as little-endian `u16`.
    P010,
}

impl VideoLayout {
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Rgba8 => "RGBA8",
            Self::Bgra8 => "BGRA8",
            Self::Bgrx8 => "BGRX8",
            Self::Rgbx8 => "RGBX8",
            Self::Nv12 => "NV12",
            Self::Yuv420p => "YUV420P",
            Self::P010 => "P010",
        }
    }

    /// True for the packed 4-byte layouts (alpha or padding byte).
    pub const fn is_4byte(self) -> bool {
        matches!(self, Self::Rgba8 | Self::Bgra8 | Self::Bgrx8 | Self::Rgbx8)
    }

    /// True for layouts whose 4th byte is padding instead of alpha.
    pub const fn has_padding_byte(self) -> bool {
        matches!(self, Self::Bgrx8 | Self::Rgbx8)
    }

    /// True for 10-bit layouts.
    pub const fn is_10bit(self) -> bool {
        matches!(self, Self::P010)
    }
}

/// Uncompressed audio layout carried by an `AudioPcm` port.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum PcmLayout {
    S16Le,
    F32Le,
    /// Mixed stereo bus that output nodes encode internally.
    MixBus,
}

impl PcmLayout {
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::S16Le => "PCM S16LE",
            Self::F32Le => "PCM F32LE",
            Self::MixBus => "MEZCLA",
        }
    }
}

/// Strongly typed value carried by a port: `VideoFrame`, `AudioPcm`,
/// `WidgetOverlay` or `ControlSignal`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum PortPayload {
    VideoFrame(VideoLayout),
    AudioPcm(PcmLayout),
    WidgetOverlay,
    ControlSignal,
}

impl PortPayload {
    pub const fn kind(self) -> PortKind {
        match self {
            Self::VideoFrame(_) => PortKind::Video,
            Self::AudioPcm(_) => PortKind::Audio,
            Self::WidgetOverlay => PortKind::Widget,
            Self::ControlSignal => PortKind::Control,
        }
    }

    pub const fn label_es(self) -> &'static str {
        match self {
            Self::VideoFrame(layout) => layout.label_es(),
            Self::AudioPcm(layout) => layout.label_es(),
            Self::WidgetOverlay => "WIDGET OVERLAY",
            Self::ControlSignal => "CONTROL",
        }
    }
}

/// Explicit conversion declared between two payload layouts. Wires may only
/// cross payloads present in [`DECLARED_CONVERSIONS`] (or identical ones);
/// anything else is rejected deterministically.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Conversion {
    Identity,
    RgbaToBgra,
    BgraToRgba,
    BgrxToBgra,
    RgbxToRgba,
    RgbaToNv12,
    BgraToNv12,
    RgbaToP010,
    BgraToP010,
    BgrxToP010,
    RgbxToP010,
    P010ToNv12,
    Pcm16ToMixBus,
    PcmF32ToMixBus,
    MixBusToPcm16,
}

impl Conversion {
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Identity => "IDENTIDAD",
            Self::RgbaToBgra => "RGBA->BGRA",
            Self::BgraToRgba => "BGRA->RGBA",
            Self::BgrxToBgra => "BGRX->BGRA",
            Self::RgbxToRgba => "RGBX->RGBA",
            Self::RgbaToNv12 => "RGBA->NV12",
            Self::BgraToNv12 => "BGRA->NV12",
            Self::RgbaToP010 => "RGBA->P010",
            Self::BgraToP010 => "BGRA->P010",
            Self::BgrxToP010 => "BGRX->P010",
            Self::RgbxToP010 => "RGBX->P010",
            Self::P010ToNv12 => "P010->NV12",
            Self::Pcm16ToMixBus => "PCM16->MEZCLA",
            Self::PcmF32ToMixBus => "PCM32->MEZCLA",
            Self::MixBusToPcm16 => "MEZCLA->PCM16",
        }
    }

    /// Kernel that will execute this conversion when the plan is compiled.
    /// The graph crate only declares the contract; media stays in `video`,
    /// `audio` and `codec`.
    pub const fn media_path_es(self) -> &'static str {
        match self {
            Self::Identity => "copia directa (mismo layout)",
            Self::RgbaToBgra | Self::BgraToRgba | Self::BgrxToBgra | Self::RgbxToRgba => {
                "liucast-video (permuta de canales)"
            }
            Self::RgbaToNv12 | Self::BgraToNv12 => "liucast-video::rgba_to_nv12",
            Self::RgbaToP010 | Self::BgraToP010 | Self::BgrxToP010 | Self::RgbxToP010 => {
                "liucast-video::pixel::rgba_to_p010"
            }
            Self::P010ToNv12 => "liucast-video::pixel::p010_to_nv12",
            Self::Pcm16ToMixBus | Self::PcmF32ToMixBus | Self::MixBusToPcm16 => {
                "liucast-audio::AudioMixer"
            }
        }
    }

    /// Relative cost class (0 = copy, 1 = swizzle, 2 = color/mix kernel).
    pub const fn cost_class(self) -> u8 {
        match self {
            Self::Identity => 0,
            Self::RgbaToBgra | Self::BgraToRgba | Self::BgrxToBgra | Self::RgbxToRgba => 1,
            Self::RgbaToNv12
            | Self::BgraToNv12
            | Self::RgbaToP010
            | Self::BgraToP010
            | Self::BgrxToP010
            | Self::RgbxToP010
            | Self::P010ToNv12
            | Self::Pcm16ToMixBus
            | Self::PcmF32ToMixBus
            | Self::MixBusToPcm16 => 2,
        }
    }
}

/// Single source of truth for conversions the graph accepts.
// TODO(opt-hw): when the execution engine imports this plan it should run
// `BgraToNv12`/`RgbaToNv12` on the GPU/VA-API path (zero-copy) instead of a
// CPU swizzle+convert per frame; keep the table identical either way.
pub const DECLARED_CONVERSIONS: &[(PortPayload, PortPayload, Conversion)] = &[
    (
        PortPayload::VideoFrame(VideoLayout::Rgba8),
        PortPayload::VideoFrame(VideoLayout::Bgra8),
        Conversion::RgbaToBgra,
    ),
    (
        PortPayload::VideoFrame(VideoLayout::Bgra8),
        PortPayload::VideoFrame(VideoLayout::Rgba8),
        Conversion::BgraToRgba,
    ),
    (
        PortPayload::VideoFrame(VideoLayout::Rgba8),
        PortPayload::VideoFrame(VideoLayout::Nv12),
        Conversion::RgbaToNv12,
    ),
    (
        PortPayload::VideoFrame(VideoLayout::Bgra8),
        PortPayload::VideoFrame(VideoLayout::Nv12),
        Conversion::BgraToNv12,
    ),
    (
        PortPayload::VideoFrame(VideoLayout::Bgrx8),
        PortPayload::VideoFrame(VideoLayout::Bgra8),
        Conversion::BgrxToBgra,
    ),
    (
        PortPayload::VideoFrame(VideoLayout::Rgbx8),
        PortPayload::VideoFrame(VideoLayout::Rgba8),
        Conversion::RgbxToRgba,
    ),
    (
        PortPayload::VideoFrame(VideoLayout::Rgba8),
        PortPayload::VideoFrame(VideoLayout::P010),
        Conversion::RgbaToP010,
    ),
    (
        PortPayload::VideoFrame(VideoLayout::Bgra8),
        PortPayload::VideoFrame(VideoLayout::P010),
        Conversion::BgraToP010,
    ),
    (
        PortPayload::VideoFrame(VideoLayout::Bgrx8),
        PortPayload::VideoFrame(VideoLayout::P010),
        Conversion::BgrxToP010,
    ),
    (
        PortPayload::VideoFrame(VideoLayout::Rgbx8),
        PortPayload::VideoFrame(VideoLayout::P010),
        Conversion::RgbxToP010,
    ),
    (
        PortPayload::VideoFrame(VideoLayout::P010),
        PortPayload::VideoFrame(VideoLayout::Nv12),
        Conversion::P010ToNv12,
    ),
    (
        PortPayload::AudioPcm(PcmLayout::S16Le),
        PortPayload::AudioPcm(PcmLayout::MixBus),
        Conversion::Pcm16ToMixBus,
    ),
    (
        PortPayload::AudioPcm(PcmLayout::F32Le),
        PortPayload::AudioPcm(PcmLayout::MixBus),
        Conversion::PcmF32ToMixBus,
    ),
    (
        PortPayload::AudioPcm(PcmLayout::MixBus),
        PortPayload::AudioPcm(PcmLayout::S16Le),
        Conversion::MixBusToPcm16,
    ),
];

/// Returns the declared conversion between two payloads, or `None` when the
/// wire is not allowed.
pub fn declared_conversion(from: PortPayload, to: PortPayload) -> Option<Conversion> {
    if from == to {
        return Some(Conversion::Identity);
    }
    DECLARED_CONVERSIONS
        .iter()
        .find(|(source, target, _)| *source == from && *target == to)
        .map(|(_, _, conversion)| *conversion)
}

/// Reason a wire between two ports is rejected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PortCompatError {
    Kind { from: PortKind, to: PortKind },
    Codec,
    UndeclaredConversion { from: PortPayload, to: PortPayload },
}

/// Resolves whether an output spec may feed an input spec and which explicit
/// conversion is required. This is the single gate used by `connect` and
/// `validate`.
pub fn resolve_conversion(out: &PortSpec, input: &PortSpec) -> Result<Conversion, PortCompatError> {
    if out.kind != input.kind || out.payload.kind() != input.payload.kind() {
        return Err(PortCompatError::Kind {
            from: out.kind,
            to: input.kind,
        });
    }
    if !out.codec.compatible(input.codec) {
        return Err(PortCompatError::Codec);
    }
    declared_conversion(out.payload, input.payload).ok_or(PortCompatError::UndeclaredConversion {
        from: out.payload,
        to: input.payload,
    })
}

/// Value synthesized when an optional input is disconnected or its source is
/// inactive, so the node degrades instead of invalidating the whole graph.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum PortFallback {
    Silence,
    BlackFrame,
    EmptyOverlay,
    IgnoreControl,
}

impl PortFallback {
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Silence => "SILENCIO",
            Self::BlackFrame => "CUADRO NEGRO",
            Self::EmptyOverlay => "OVERLAY VACIO",
            Self::IgnoreControl => "IGNORAR CONTROL",
        }
    }
}

/// Resolution state of an input port of a concrete graph.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PortStatus {
    Connected {
        from: u64,
        from_port: u8,
        conversion: Conversion,
    },
    Fallback(PortFallback),
    Missing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PortSpec {
    pub name: &'static str,
    pub kind: PortKind,
    pub codec: PortCodec,
    /// Strongly typed payload carried by the port.
    pub payload: PortPayload,
    /// Required inputs must be connected for the strict graph to validate.
    pub required: bool,
    /// Value used when an optional input is disconnected or degraded.
    pub fallback: Option<PortFallback>,
}

impl PortSpec {
    pub const fn new(
        name: &'static str,
        payload: PortPayload,
        codec: PortCodec,
        required: bool,
        fallback: Option<PortFallback>,
    ) -> Self {
        Self {
            name,
            kind: payload.kind(),
            codec,
            payload,
            required,
            fallback,
        }
    }
}

const NO_PORTS: &[PortSpec] = &[];

/// Real Wayland/PipeWire/DRM captures deliver BGRA; the filter works in BGRA
/// too so the wire is identity. Outputs consume NV12 (declared conversion).
const VIDEO_BGRA_OUT: &[PortSpec] = &[PortSpec::new(
    "video",
    PortPayload::VideoFrame(VideoLayout::Bgra8),
    PortCodec::Any,
    false,
    None,
)];

/// Synthetic test capture generates RGBA8 (declared RGBA->BGRA swizzle into
/// the filter, RGBA->NV12 into an output).
const VIDEO_RGBA_OUT: &[PortSpec] = &[PortSpec::new(
    "video",
    PortPayload::VideoFrame(VideoLayout::Rgba8),
    PortCodec::Any,
    false,
    None,
)];

const AUDIO_PCM_OUT: &[PortSpec] = &[PortSpec::new(
    "audio",
    PortPayload::AudioPcm(PcmLayout::S16Le),
    PortCodec::Any,
    false,
    None,
)];

const WIDGET_OUT: &[PortSpec] = &[
    PortSpec::new(
        "widget",
        PortPayload::WidgetOverlay,
        PortCodec::Any,
        false,
        None,
    ),
    PortSpec::new(
        "control",
        PortPayload::ControlSignal,
        PortCodec::Any,
        false,
        None,
    ),
];

/// Widgets accept an optional control bus input; cycles through it are only
/// allowed when explicitly declared with `connect_feedback`.
const WIDGET_IN: &[PortSpec] = &[PortSpec::new(
    "control",
    PortPayload::ControlSignal,
    PortCodec::Any,
    false,
    Some(PortFallback::IgnoreControl),
)];

const fn overlay_input(name: &'static str) -> PortSpec {
    PortSpec::new(
        name,
        PortPayload::WidgetOverlay,
        PortCodec::Any,
        false,
        Some(PortFallback::EmptyOverlay),
    )
}

const OVERLAY_STACK_IN: &[PortSpec] = &[overlay_input("bottom"), overlay_input("top")];
const OVERLAY_EFFECT_IN: &[PortSpec] = &[overlay_input("overlay"), overlay_input("mask")];
const OVERLAY_OUT: &[PortSpec] = &[WIDGET_OUT[0]];

const VIDEO_IN: &[PortSpec] = &[PortSpec::new(
    "video",
    PortPayload::VideoFrame(VideoLayout::Bgra8),
    PortCodec::Any,
    true,
    None,
)];

const AUDIO_MIX_IN: &[PortSpec] = &[
    PortSpec::new(
        "mic",
        PortPayload::AudioPcm(PcmLayout::MixBus),
        PortCodec::Any,
        true,
        None,
    ),
    PortSpec::new(
        "system",
        PortPayload::AudioPcm(PcmLayout::MixBus),
        PortCodec::Any,
        false,
        Some(PortFallback::Silence),
    ),
];

const AUDIO_MIX_OUT: &[PortSpec] = &[PortSpec::new(
    "audio",
    PortPayload::AudioPcm(PcmLayout::MixBus),
    PortCodec::Any,
    false,
    None,
)];

const OUTPUT_IN: &[PortSpec] = &[
    PortSpec::new(
        "video",
        PortPayload::VideoFrame(VideoLayout::Nv12),
        PortCodec::Any,
        true,
        None,
    ),
    PortSpec::new(
        "audio",
        PortPayload::AudioPcm(PcmLayout::MixBus),
        PortCodec::Any,
        true,
        None,
    ),
    PortSpec::new(
        "widget",
        PortPayload::WidgetOverlay,
        PortCodec::Any,
        false,
        Some(PortFallback::EmptyOverlay),
    ),
    PortSpec::new(
        "control",
        PortPayload::ControlSignal,
        PortCodec::Any,
        false,
        Some(PortFallback::IgnoreControl),
    ),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CaptureNodeKind {
    WaylandPortal,
    PipeWire,
    DrmKms,
    SyntheticVideo,
    AlsaAudio,
}

impl CaptureNodeKind {
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::WaylandPortal => "PORTAL WAYLAND",
            Self::PipeWire => "PIPEWIRE",
            Self::DrmKms => "DRM/KMS",
            Self::SyntheticVideo => "SINTETICO",
            Self::AlsaAudio => "ALSA MIC",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::WaylandPortal => "wayland-portal",
            Self::PipeWire => "pipewire",
            Self::DrmKms => "drm-kms",
            Self::SyntheticVideo => "synthetic-video",
            Self::AlsaAudio => "alsa-audio",
        }
    }

    pub const fn backend(self) -> CaptureBackendKind {
        match self {
            Self::WaylandPortal => CaptureBackendKind::WaylandPortal,
            Self::PipeWire => CaptureBackendKind::PipeWire,
            Self::DrmKms => CaptureBackendKind::DrmKms,
            Self::SyntheticVideo => CaptureBackendKind::Synthetic,
            Self::AlsaAudio => CaptureBackendKind::Alsa,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum FilterKind {
    ColorDitherNoise,
    AudioMix,
    Lut,
    ChromaKey,
    LumaKey,
    Transform,
    Gain,
    NoiseGate,
    Limiter,
    EncoderH264,
    EncoderHevc,
    EncoderAac,
}

impl FilterKind {
    pub const ALL: [Self; 12] = [
        Self::ColorDitherNoise,
        Self::AudioMix,
        Self::Lut,
        Self::ChromaKey,
        Self::LumaKey,
        Self::Transform,
        Self::Gain,
        Self::NoiseGate,
        Self::Limiter,
        Self::EncoderH264,
        Self::EncoderHevc,
        Self::EncoderAac,
    ];

    pub const fn label_es(self) -> &'static str {
        match self {
            Self::ColorDitherNoise => "COLOR/TRAMA",
            Self::AudioMix => "MEZCLA AUDIO",
            Self::Lut => "LUT",
            Self::ChromaKey => "CHROMA KEY",
            Self::LumaKey => "LUMA KEY",
            Self::Transform => "TRANSFORMAR",
            Self::Gain => "GANANCIA",
            Self::NoiseGate => "PUERTA RUIDO",
            Self::Limiter => "LIMITADOR",
            Self::EncoderH264 => "ENC H.264",
            Self::EncoderHevc => "ENC HEVC",
            Self::EncoderAac => "ENC AAC",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::ColorDitherNoise => "color-dither-noise",
            Self::AudioMix => "audio-mix",
            Self::Lut => "lut",
            Self::ChromaKey => "chroma-key",
            Self::LumaKey => "luma-key",
            Self::Transform => "transform",
            Self::Gain => "gain",
            Self::NoiseGate => "noise-gate",
            Self::Limiter => "limiter",
            Self::EncoderH264 => "encoder-h264",
            Self::EncoderHevc => "encoder-hevc",
            Self::EncoderAac => "encoder-aac",
        }
    }

    pub const fn is_video(self) -> bool {
        matches!(
            self,
            Self::ColorDitherNoise
                | Self::Lut
                | Self::ChromaKey
                | Self::LumaKey
                | Self::Transform
                | Self::EncoderH264
                | Self::EncoderHevc
        )
    }

    pub const fn is_audio(self) -> bool {
        matches!(
            self,
            Self::AudioMix | Self::Gain | Self::NoiseGate | Self::Limiter | Self::EncoderAac
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum WidgetNodeKind {
    Camera,
    Text,
    Image,
    Chat,
    Alert,
    Donation,
    Metrics,
    Stack,
    Effect,
}

impl WidgetNodeKind {
    pub const ALL: [Self; 9] = [
        Self::Camera,
        Self::Text,
        Self::Image,
        Self::Chat,
        Self::Alert,
        Self::Donation,
        Self::Metrics,
        Self::Stack,
        Self::Effect,
    ];

    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Camera => "CAMARA",
            Self::Text => "TEXTO",
            Self::Image => "IMAGEN",
            Self::Chat => "CHAT",
            Self::Alert => "ALERTA",
            Self::Donation => "DONAC",
            Self::Metrics => "METRIC",
            Self::Stack => "CAPAS",
            Self::Effect => "EFECTO",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Camera => "camera",
            Self::Text => "text",
            Self::Image => "image",
            Self::Chat => "chat",
            Self::Alert => "alert",
            Self::Donation => "donation",
            Self::Metrics => "metrics",
            Self::Stack => "stack",
            Self::Effect => "effect",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum OutputNodeKind {
    Mkv,
    Fmp4,
    Twitch,
    YouTube,
    TikTok,
    Rtmp,
    Rtmps,
    Srt,
    Whip,
}

impl OutputNodeKind {
    pub const ALL: [Self; 9] = [
        Self::Mkv,
        Self::Fmp4,
        Self::Twitch,
        Self::YouTube,
        Self::TikTok,
        Self::Rtmp,
        Self::Rtmps,
        Self::Srt,
        Self::Whip,
    ];

    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Mkv => "MKV",
            Self::Fmp4 => "FMP4",
            Self::Twitch => "TWITCH",
            Self::YouTube => "YOUTUBE",
            Self::TikTok => "TIKTOK",
            Self::Rtmp => "RTMP",
            Self::Rtmps => "RTMPS",
            Self::Srt => "SRT",
            Self::Whip => "WHIP",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Mkv => "mkv",
            Self::Fmp4 => "fmp4",
            Self::Twitch => "twitch",
            Self::YouTube => "youtube",
            Self::TikTok => "tiktok",
            Self::Rtmp => "rtmp",
            Self::Rtmps => "rtmps",
            Self::Srt => "srt",
            Self::Whip => "whip",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum NodeKind {
    Capture(CaptureNodeKind),
    Filter(FilterKind),
    Widget(WidgetNodeKind),
    Output(OutputNodeKind),
}

impl NodeKind {
    pub const fn type_name(self) -> &'static str {
        match self {
            Self::Capture(_) => "capture",
            Self::Filter(_) => "filter",
            Self::Widget(_) => "widget",
            Self::Output(_) => "output",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Capture(kind) => kind.name(),
            Self::Filter(kind) => kind.name(),
            Self::Widget(kind) => kind.name(),
            Self::Output(kind) => kind.name(),
        }
    }

    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Capture(kind) => kind.label_es(),
            Self::Filter(kind) => kind.label_es(),
            Self::Widget(kind) => kind.label_es(),
            Self::Output(kind) => kind.label_es(),
        }
    }

    /// Typed input and output ports of a node kind.
    pub const fn ports(self) -> (&'static [PortSpec], &'static [PortSpec]) {
        match self {
            Self::Capture(CaptureNodeKind::AlsaAudio) => (NO_PORTS, AUDIO_PCM_OUT),
            Self::Capture(CaptureNodeKind::SyntheticVideo) => (NO_PORTS, VIDEO_RGBA_OUT),
            Self::Capture(_) => (NO_PORTS, VIDEO_BGRA_OUT),
            Self::Filter(kind) if kind.is_video() => (VIDEO_IN, VIDEO_BGRA_OUT),
            Self::Filter(kind) if kind.is_audio() => (AUDIO_MIX_IN, AUDIO_MIX_OUT),
            Self::Filter(_) => (NO_PORTS, NO_PORTS),
            Self::Widget(WidgetNodeKind::Stack) => (OVERLAY_STACK_IN, OVERLAY_OUT),
            Self::Widget(WidgetNodeKind::Effect) => (OVERLAY_EFFECT_IN, OVERLAY_OUT),
            Self::Widget(_) => (WIDGET_IN, WIDGET_OUT),
            Self::Output(_) => (OUTPUT_IN, NO_PORTS),
        }
    }

    pub const fn is_output(self) -> bool {
        matches!(self, Self::Output(_))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum NodeAvailability {
    Live,
    Contract,
    Unavailable,
}

/// Last bitmap produced by a node, cached for UI previews.
///
/// Pixels are packed `0x00RRGGBB` in row-major order and must match
/// `width * height`. The thumbnail is a *derived* view of the real frame: the
/// pipeline owns the source pixels and downscales them once per publish.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NodeThumbnail {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
}

impl NodeThumbnail {
    /// Builds a thumbnail, rejecting invalid sizes or mismatched buffers.
    pub fn new(seq: u64, width: u32, height: u32, pixels: Vec<u32>) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        if width > THUMBNAIL_WIDTH || height > THUMBNAIL_HEIGHT {
            return None;
        }
        if pixels.len() != (width as usize) * (height as usize) {
            return None;
        }
        Some(Self {
            seq,
            width,
            height,
            pixels,
        })
    }

    /// Pixel at `(x, y)`, or `None` outside the bitmap.
    pub fn pixel_at(&self, x: u32, y: u32) -> Option<u32> {
        if x >= self.width || y >= self.height {
            return None;
        }
        self.pixels.get((y * self.width + x) as usize).copied()
    }
}

impl NodeAvailability {
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Live => "EN VIVO",
            Self::Contract => "CONTRATO",
            Self::Unavailable => "NO DISP.",
        }
    }
}

fn transport_availability(protocol: TransportProtocol) -> NodeAvailability {
    protocol_statuses()
        .into_iter()
        .find(|status| status.protocol == protocol)
        .map(|status| match status.availability {
            TransportAvailability::Live => NodeAvailability::Live,
            TransportAvailability::Contract => NodeAvailability::Contract,
            TransportAvailability::Unavailable => NodeAvailability::Unavailable,
        })
        .unwrap_or(NodeAvailability::Unavailable)
}

fn social_availability(platform: PlatformKind) -> NodeAvailability {
    if PlatformRegistry::new().connector(platform).is_none() {
        return NodeAvailability::Unavailable;
    }
    transport_availability(TransportProtocol::Rtmp)
}

fn output_availability(kind: OutputNodeKind) -> NodeAvailability {
    match kind {
        OutputNodeKind::Mkv | OutputNodeKind::Fmp4 => NodeAvailability::Live,
        OutputNodeKind::Rtmp => transport_availability(TransportProtocol::Rtmp),
        OutputNodeKind::Rtmps => transport_availability(TransportProtocol::Rtmps),
        OutputNodeKind::Srt => transport_availability(TransportProtocol::Srt),
        OutputNodeKind::Whip => transport_availability(TransportProtocol::Whip),
        OutputNodeKind::Twitch => social_availability(PlatformKind::Twitch),
        OutputNodeKind::YouTube => social_availability(PlatformKind::YouTube),
        OutputNodeKind::TikTok => {
            let descriptor = PlatformRegistry::new()
                .connector(PlatformKind::TikTok)
                .map(|connector| connector.descriptor());
            match descriptor {
                None => NodeAvailability::Unavailable,
                // Live API and ingest require TikTok approval: never `Live`.
                Some(_) => NodeAvailability::Contract,
            }
        }
    }
}

// TODO(opt-hw): node availability re-queries capture backends (filesystem
// stats) and platform/transport registries on every call. Cache it in the
// snapshot once per frame/probe instead of per rendered node.
fn capture_availability(kind: CaptureNodeKind) -> NodeAvailability {
    let registry = CaptureRegistry::platform();
    for info in registry.backends() {
        if info.kind == kind.backend() {
            return match info.availability {
                CaptureAvailability::Live => NodeAvailability::Live,
                CaptureAvailability::Detected | CaptureAvailability::Contract => {
                    NodeAvailability::Contract
                }
                CaptureAvailability::Unavailable => NodeAvailability::Unavailable,
            };
        }
    }
    NodeAvailability::Unavailable
}

pub fn node_availability(kind: NodeKind) -> NodeAvailability {
    match kind {
        NodeKind::Capture(kind) => capture_availability(kind),
        NodeKind::Filter(FilterKind::EncoderHevc) => NodeAvailability::Contract,
        NodeKind::Filter(_) | NodeKind::Widget(_) => NodeAvailability::Live,
        NodeKind::Output(kind) => output_availability(kind),
    }
}

/// Deterministic, host-independent availability oracle. It mirrors the
/// declared cross-platform contract (what a fully provisioned Linux desktop
/// reports): capture backends, filters and widgets are `Live`; MKV/fMP4,
/// RTMP, Twitch and YouTube outputs are `Live`; TikToK, SRT and WHIP stay
/// `Contract`; RTMPS is `Live` only where the fail-closed TLS stack exists.
///
/// Tests, offline previews and headless modes use it so their outcome never
/// depends on whether the machine has a Wayland portal, ALSA device or DRM
/// node. Production code must keep using [`node_availability`].
pub fn nominal_availability(kind: NodeKind) -> NodeAvailability {
    match kind {
        NodeKind::Filter(FilterKind::EncoderHevc) => NodeAvailability::Contract,
        NodeKind::Capture(_) | NodeKind::Filter(_) | NodeKind::Widget(_) => NodeAvailability::Live,
        NodeKind::Output(OutputNodeKind::Mkv | OutputNodeKind::Fmp4) => NodeAvailability::Live,
        NodeKind::Output(OutputNodeKind::Rtmp) => NodeAvailability::Live,
        NodeKind::Output(OutputNodeKind::Twitch | OutputNodeKind::YouTube) => {
            NodeAvailability::Live
        }
        NodeKind::Output(OutputNodeKind::TikTok | OutputNodeKind::Srt | OutputNodeKind::Whip) => {
            NodeAvailability::Contract
        }
        NodeKind::Output(OutputNodeKind::Rtmps) => {
            if cfg!(target_os = "linux") {
                NodeAvailability::Live
            } else {
                NodeAvailability::Unavailable
            }
        }
    }
}

fn parse_node_kind(type_name: &str, kind: &str) -> Option<NodeKind> {
    match (type_name, kind) {
        ("capture", "wayland-portal") => Some(NodeKind::Capture(CaptureNodeKind::WaylandPortal)),
        ("capture", "pipewire") => Some(NodeKind::Capture(CaptureNodeKind::PipeWire)),
        ("capture", "drm-kms") => Some(NodeKind::Capture(CaptureNodeKind::DrmKms)),
        ("capture", "synthetic-video") => Some(NodeKind::Capture(CaptureNodeKind::SyntheticVideo)),
        ("capture", "alsa-audio") => Some(NodeKind::Capture(CaptureNodeKind::AlsaAudio)),
        ("filter", "color-dither-noise") => Some(NodeKind::Filter(FilterKind::ColorDitherNoise)),
        ("filter", "audio-mix") => Some(NodeKind::Filter(FilterKind::AudioMix)),
        ("filter", "lut") => Some(NodeKind::Filter(FilterKind::Lut)),
        ("filter", "chroma-key") => Some(NodeKind::Filter(FilterKind::ChromaKey)),
        ("filter", "luma-key") => Some(NodeKind::Filter(FilterKind::LumaKey)),
        ("filter", "transform") => Some(NodeKind::Filter(FilterKind::Transform)),
        ("filter", "gain") => Some(NodeKind::Filter(FilterKind::Gain)),
        ("filter", "noise-gate") => Some(NodeKind::Filter(FilterKind::NoiseGate)),
        ("filter", "limiter") => Some(NodeKind::Filter(FilterKind::Limiter)),
        ("filter", "encoder-h264") => Some(NodeKind::Filter(FilterKind::EncoderH264)),
        ("filter", "encoder-hevc") => Some(NodeKind::Filter(FilterKind::EncoderHevc)),
        ("filter", "encoder-aac") => Some(NodeKind::Filter(FilterKind::EncoderAac)),
        ("widget", "camera") => Some(NodeKind::Widget(WidgetNodeKind::Camera)),
        ("widget", "text") => Some(NodeKind::Widget(WidgetNodeKind::Text)),
        ("widget", "image") => Some(NodeKind::Widget(WidgetNodeKind::Image)),
        ("widget", "chat") => Some(NodeKind::Widget(WidgetNodeKind::Chat)),
        ("widget", "alert") => Some(NodeKind::Widget(WidgetNodeKind::Alert)),
        ("widget", "donation") => Some(NodeKind::Widget(WidgetNodeKind::Donation)),
        ("widget", "metrics") => Some(NodeKind::Widget(WidgetNodeKind::Metrics)),
        ("widget", "stack") => Some(NodeKind::Widget(WidgetNodeKind::Stack)),
        ("widget", "effect") => Some(NodeKind::Widget(WidgetNodeKind::Effect)),
        ("output", "mkv") => Some(NodeKind::Output(OutputNodeKind::Mkv)),
        ("output", "fmp4") => Some(NodeKind::Output(OutputNodeKind::Fmp4)),
        ("output", "twitch") => Some(NodeKind::Output(OutputNodeKind::Twitch)),
        ("output", "youtube") => Some(NodeKind::Output(OutputNodeKind::YouTube)),
        ("output", "tiktok") => Some(NodeKind::Output(OutputNodeKind::TikTok)),
        ("output", "rtmp") => Some(NodeKind::Output(OutputNodeKind::Rtmp)),
        ("output", "rtmps") => Some(NodeKind::Output(OutputNodeKind::Rtmps)),
        ("output", "srt") => Some(NodeKind::Output(OutputNodeKind::Srt)),
        ("output", "whip") => Some(NodeKind::Output(OutputNodeKind::Whip)),
        _ => None,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GraphNode {
    pub id: u64,
    pub kind: NodeKind,
    pub title: String,
    /// Graph-local pixel coordinates of the node's top-left corner.
    pub x: i32,
    pub y: i32,
    pub subgraph: Option<u32>,
    /// `[B]` bypass: the node is not evaluated and its output forwards the
    /// upstream source straight to its consumers (no-op branch).
    pub bypass: bool,
    /// `[M]` mute: the node and every downstream consumer with required inputs
    /// leave the active plan (recording lanes that do not depend on it keep
    /// running).
    pub muted: bool,
    /// `[S]` solo: when any node is soloed, only the solo branches (solo
    /// nodes plus their ancestors and descendants) stay in the active plan.
    pub solo: bool,
    /// Node parameters persisted with the graph and edited from the
    /// contextual inspector (crop, gain, opacity, bitrate, ...). Sorted by
    /// key on serialization; an empty list keeps the legacy JSON shape.
    pub params: Vec<PublishedParam>,
}

/// Maximum accepted parameter key/value lengths (deterministic validation).
pub const MAX_PARAM_KEY_LEN: usize = 40;
pub const MAX_PARAM_VALUE_LEN: usize = 128;

impl GraphNode {
    pub fn new(id: u64, kind: NodeKind, x: i32, y: i32, subgraph: Option<u32>) -> Self {
        Self {
            id,
            kind,
            title: kind.label_es().into(),
            x: clamp_x(x),
            y: clamp_y(y),
            subgraph,
            bypass: false,
            muted: false,
            solo: false,
            params: Vec::new(),
        }
    }

    pub fn param(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|param| param.key == key)
            .map(|param| param.value.as_str())
    }

    /// Upserts a node parameter and returns the previous value, if any.
    pub fn set_param(&mut self, key: &str, value: &str) -> Option<String> {
        if let Some(param) = self.params.iter_mut().find(|param| param.key == key) {
            let previous = std::mem::replace(&mut param.value, value.to_string());
            return Some(previous);
        }
        self.params.push(PublishedParam::new(key, value));
        None
    }

    pub fn remove_param(&mut self, key: &str) -> Option<String> {
        let index = self.params.iter().position(|param| param.key == key)?;
        Some(self.params.remove(index).value)
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    pub fn inputs(&self) -> &'static [PortSpec] {
        self.kind.ports().0
    }

    pub fn outputs(&self) -> &'static [PortSpec] {
        self.kind.ports().1
    }

    pub fn is_source(&self) -> bool {
        // A widget with only optional control inputs still generates events on
        // its own, so "source" means "needs no required input".
        self.inputs().iter().all(|port| !port.required)
    }

    pub fn availability(&self) -> NodeAvailability {
        node_availability(self.kind)
    }

    /// Screen rectangle of an input port square in graph-local pixels.
    pub fn input_port_xy(&self, port: u8) -> Option<(i32, i32)> {
        port_xy(
            self.x,
            self.y,
            u8::try_from(self.inputs().len()).ok()?,
            port,
            false,
        )
    }

    pub fn output_port_xy(&self, port: u8) -> Option<(i32, i32)> {
        port_xy(
            self.x,
            self.y,
            u8::try_from(self.outputs().len()).ok()?,
            port,
            true,
        )
    }
}

/// Port square centers: inputs hug the left edge, outputs the right edge,
/// spread vertically inside the node box.
fn port_xy(x: i32, y: i32, count: u8, port: u8, output: bool) -> Option<(i32, i32)> {
    if port >= count || count == 0 {
        return None;
    }
    let spacing = (NODE_HEIGHT - 10) / i32::from(count).max(1);
    let py = y + 6 + i32::from(port) * spacing;
    let px = if output { x + NODE_WIDTH - 3 } else { x + 1 };
    Some((px, py))
}

fn clamp_x(x: i32) -> i32 {
    x.clamp(0, GRAPH_MAX_X)
}

fn clamp_y(y: i32) -> i32 {
    y.clamp(0, GRAPH_MAX_Y)
}

/// Nature of a wire. Forward edges feed media or widgets. Feedback edges are
/// the only cycles the DAG accepts: they must be explicitly declared, carry a
/// `ControlSignal`, and are excluded from the topological order (the engine
/// delays them by one tick).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum EdgeKind {
    Forward,
    Feedback,
}

impl EdgeKind {
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Forward => "FLUJO",
            Self::Feedback => "RETROALIMENTACION",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct GraphEdge {
    pub from_node: u64,
    pub from_port: u8,
    pub to_node: u64,
    pub to_port: u8,
    pub kind: EdgeKind,
}

impl GraphEdge {
    pub const fn forward(from_node: u64, from_port: u8, to_node: u64, to_port: u8) -> Self {
        Self {
            from_node,
            from_port,
            to_node,
            to_port,
            kind: EdgeKind::Forward,
        }
    }

    pub const fn feedback(from_node: u64, from_port: u8, to_node: u64, to_port: u8) -> Self {
        Self {
            from_node,
            from_port,
            to_node,
            to_port,
            kind: EdgeKind::Feedback,
        }
    }

    pub const fn is_feedback(&self) -> bool {
        matches!(self.kind, EdgeKind::Feedback)
    }
}

/// Parameter published by a compound subgraph (visible on its collapsed box
/// and editable from the inspector without expanding the nodes).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishedParam {
    pub key: String,
    pub value: String,
}

impl PublishedParam {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
        }
    }
}

/// Collapsible subgraph. When it exposes boundary `inputs`/`outputs` and
/// publishes `params` it behaves as a compound node (e.g. `CANAL 9:16`): the
/// collapsed box shows the boundary ports, the published parameters and the
/// aggregate state of the nodes inside, without disturbing the DAG.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Subgraph {
    pub id: u32,
    pub title: String,
    /// Optional target canvas (`Some(1)` = 16:9, `Some(2)` = 9:16).
    pub canvas: Option<u64>,
    pub collapsed: bool,
    /// Boundary input ports exposed on the collapsed box (video/audio feed
    /// into the subgraph).
    pub inputs: Vec<PortSpec>,
    /// Boundary output ports exposed on the collapsed box.
    pub outputs: Vec<PortSpec>,
    /// Published parameters shown on the collapsed box.
    pub params: Vec<PublishedParam>,
}

impl Subgraph {
    pub fn new(id: u32, title: impl Into<String>, canvas: Option<u64>) -> Self {
        Self {
            id,
            title: title.into(),
            canvas,
            collapsed: false,
            inputs: Vec::new(),
            outputs: Vec::new(),
            params: Vec::new(),
        }
    }

    pub fn with_boundary(
        mut self,
        inputs: Vec<PortSpec>,
        outputs: Vec<PortSpec>,
        params: Vec<PublishedParam>,
    ) -> Self {
        self.inputs = inputs;
        self.outputs = outputs;
        self.params = params;
        self
    }

    pub fn is_compound(&self) -> bool {
        !self.inputs.is_empty() || !self.outputs.is_empty() || !self.params.is_empty()
    }
}

/// Execution plan of a graph. `order` contains the *active* nodes (sources and
/// forward edges only); `inactive` lists nodes left out because a node is
/// `Contract`/`Unavailable` or lacks a required input from an inactive node,
/// together with the reason. Degradation never invalidates the graph.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TopologicalPlan {
    /// Deterministic execution order: incoming forward edges precede consumers.
    pub order: Vec<u64>,
    /// Nodes degraded out of the active plan, sorted by node id.
    pub inactive: Vec<InactiveNode>,
}

impl TopologicalPlan {
    /// True when every node is active (no degraded node).
    pub fn is_fully_active(&self) -> bool {
        self.inactive.is_empty()
    }

    pub fn is_active(&self, node: u64) -> bool {
        self.order.contains(&node)
    }
}

/// Node left out of the active plan and why.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InactiveNode {
    pub node: u64,
    pub availability: NodeAvailability,
    pub reason: DegradeReason,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DegradeReason {
    NodeAvailability(NodeAvailability),
    SourceInactive(u64),
    /// A consumer lost a required input because a bypassed node had no
    /// compatible upstream source to forward (payload holds the bypassed node).
    Bypassed(u64),
    /// The node itself is muted (`[M]`).
    Muted(u64),
    /// The node is outside the active solo scope (`[S]`).
    NotSolo(u64),
}

impl DegradeReason {
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::NodeAvailability(NodeAvailability::Live) => "ACTIVO",
            Self::NodeAvailability(NodeAvailability::Contract) => "CONTRATO",
            Self::NodeAvailability(NodeAvailability::Unavailable) => "NO DISPONIBLE",
            Self::SourceInactive(_) => "ORIGEN INACTIVO",
            Self::Bypassed(_) => "BYPASS",
            Self::Muted(_) => "SILENCIADO",
            Self::NotSolo(_) => "FUERA DE SOLO",
        }
    }
}

/// Drop policy attached to a compiled branch. Local recordings never drop;
/// external outputs use the bounded queue with keyframe resync (DropOldest).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BranchDropPolicy {
    NeverDrop,
    DropOldestResyncKeyframe,
}

pub const fn drop_policy_for_node(kind: OutputNodeKind) -> BranchDropPolicy {
    match kind {
        OutputNodeKind::Mkv | OutputNodeKind::Fmp4 => BranchDropPolicy::NeverDrop,
        _ => BranchDropPolicy::DropOldestResyncKeyframe,
    }
}

/// Resolved wire entering a branch step. `from == None` means the input is
/// resolved through `fallback` or left disconnected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BranchInput {
    pub from: Option<(u64, u8)>,
    pub conversion: Conversion,
    pub fallback: Option<PortFallback>,
}

/// One node inside a compiled branch, in topological order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchStep {
    pub node: u64,
    pub availability: NodeAvailability,
    pub bypassed: bool,
    pub inputs: Vec<BranchInput>,
}

/// Executable branch ending in an output node (or a terminal node when the
/// graph has no outputs yet). Steps carry the solved upstream wires so a
/// bypassed node is never evaluated and its consumers read straight from the
/// real producer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Branch {
    pub source_node: u64,
    pub output_node: Option<u64>,
    pub steps: Vec<BranchStep>,
    pub active: bool,
    pub reason: Option<DegradeReason>,
    pub drop_policy: BranchDropPolicy,
}

/// Compiled execution plan of the whole graph: one branch per output, the
/// deterministic evaluation order and every degraded node with its reason.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BranchPlan {
    pub branches: Vec<Branch>,
    pub active_order: Vec<u64>,
    pub inactive: Vec<InactiveNode>,
    /// Nodes currently marked `[S]` so runners can expose the flag in metrics.
    pub solo_nodes: Vec<u64>,
}

/// State of the last-frame/last-segment cache of a node.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CacheState {
    Empty,
    Valid,
    Stale,
    Bypassed,
    Muted,
}

/// Reason a packet was dropped on an output node.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DropKind {
    QueueFull,
    AwaitingKeyframe,
    SinkFailed,
    OutputClosed,
    SyntheticBlocked,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NodeDropCounters {
    pub queue_full: u64,
    pub awaiting_keyframe: u64,
    pub sink_failed: u64,
    pub output_closed: u64,
    pub synthetic_blocked: u64,
}

impl NodeDropCounters {
    pub const fn total(&self) -> u64 {
        self.queue_full
            + self.awaiting_keyframe
            + self.sink_failed
            + self.output_closed
            + self.synthetic_blocked
    }

    pub fn add(&mut self, kind: DropKind) {
        match kind {
            DropKind::QueueFull => self.queue_full = self.queue_full.saturating_add(1),
            DropKind::AwaitingKeyframe => {
                self.awaiting_keyframe = self.awaiting_keyframe.saturating_add(1);
            }
            DropKind::SinkFailed => self.sink_failed = self.sink_failed.saturating_add(1),
            DropKind::OutputClosed => self.output_closed = self.output_closed.saturating_add(1),
            DropKind::SyntheticBlocked => {
                self.synthetic_blocked = self.synthetic_blocked.saturating_add(1);
            }
        }
    }
}

/// Per-node live metrics exposed by [`GraphRunner::metrics`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NodeMetrics {
    pub node: u64,
    pub evals: u64,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub bypassed: bool,
    pub muted: bool,
    pub solo: bool,
    pub last_eval_ns: u64,
    pub total_eval_ns: u64,
    pub max_eval_ns: u64,
    pub drop_counters: NodeDropCounters,
    pub cache_state: CacheState,
    pub availability: NodeAvailability,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BranchMetrics {
    pub node: u64,
    pub active: bool,
    pub drop_policy: BranchDropPolicy,
    pub reason: Option<DegradeReason>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GraphMetrics {
    pub nodes: Vec<NodeMetrics>,
    pub branches: Vec<BranchMetrics>,
    pub compiled_at_seq: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GraphError {
    SchemaVersion(u32),
    DuplicateNode(u64),
    DuplicateSubgraph(u32),
    UnknownNode(u64),
    UnknownSubgraph(u32),
    PortOutOfRange {
        node: u64,
        port: u8,
    },
    SelfLoop(u64),
    DuplicateEdge,
    InputOccupied {
        node: u64,
        port: u8,
    },
    IncompatiblePorts {
        from: u64,
        to: u64,
    },
    IncompatiblePayloads {
        from: u64,
        from_port: u8,
        to: u64,
        to_port: u8,
        from_payload: PortPayload,
        to_payload: PortPayload,
    },
    FeedbackNotControl {
        from: u64,
        from_port: u8,
    },
    MissingRequiredInput {
        node: u64,
        port: u8,
    },
    Cycle,
    TopologyBounds,
    TopologyRuntime(liucast_blood::BloodError),
    Unreachable(u64),
    Json(String),
    UnknownPreset(String),
}

impl fmt::Display for GraphError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SchemaVersion(version) => {
                write!(
                    formatter,
                    "grafo: version de esquema {version} no soportada"
                )
            }
            Self::DuplicateNode(id) => write!(formatter, "grafo: nodo duplicado {id}"),
            Self::DuplicateSubgraph(id) => write!(formatter, "grafo: subgrafo duplicado {id}"),
            Self::UnknownNode(id) => write!(formatter, "grafo: nodo {id} no existe"),
            Self::UnknownSubgraph(id) => write!(formatter, "grafo: subgrafo {id} no existe"),
            Self::PortOutOfRange { node, port } => {
                write!(
                    formatter,
                    "grafo: puerto {port} fuera de rango en nodo {node}"
                )
            }
            Self::SelfLoop(id) => write!(formatter, "grafo: bucle en nodo {id}"),
            Self::DuplicateEdge => write!(formatter, "grafo: cable duplicado"),
            Self::InputOccupied { node, port } => {
                write!(
                    formatter,
                    "grafo: entrada {port} del nodo {node} ya conectada"
                )
            }
            Self::IncompatiblePorts { from, to } => {
                write!(formatter, "grafo: puertos incompatibles {from} -> {to}")
            }
            Self::IncompatiblePayloads {
                from,
                from_port,
                to,
                to_port,
                from_payload,
                to_payload,
            } => {
                write!(
                    formatter,
                    "grafo: conversion no declarada {from}:{from_port} ({} ) -> {to}:{to_port} ({})",
                    from_payload.label_es(),
                    to_payload.label_es()
                )
            }
            Self::FeedbackNotControl { from, from_port } => {
                write!(
                    formatter,
                    "grafo: la retroalimentacion {from}:{from_port} debe ser CONTROL"
                )
            }
            Self::MissingRequiredInput { node, port } => {
                write!(formatter, "grafo: falta entrada {port} en nodo {node}")
            }
            Self::Cycle => write!(formatter, "grafo: ciclo detectado"),
            Self::TopologyBounds => {
                write!(formatter, "grafo: topologia fuera de los limites del ABI")
            }
            Self::TopologyRuntime(error) => write!(formatter, "grafo: planificador Blood: {error}"),
            Self::Unreachable(id) => write!(formatter, "grafo: nodo {id} sin origen"),
            Self::Json(message) => write!(formatter, "grafo: JSON invalido ({message})"),
            Self::UnknownPreset(name) => write!(formatter, "grafo: preset {name} desconocido"),
        }
    }
}

impl std::error::Error for GraphError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Graph {
    pub schema_version: u32,
    pub subgraphs: Vec<Subgraph>,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

impl Default for Graph {
    fn default() -> Self {
        Self::new()
    }
}

impl Graph {
    pub fn new() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            subgraphs: Vec::new(),
            nodes: Vec::new(),
            edges: Vec::new(),
        }
    }

    /// One-click recording preset: Wayland/PipeWire video + ALSA mic through
    /// the color/dither/noise filter into a local MKV, fanned out to a 9:16
    /// TikTok subgraph (contract-only) sharing the same sources.
    pub fn preset_local_mkv_1min() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            subgraphs: vec![
                Subgraph::new(1, "16:9 LOCAL", Some(1)),
                // Compound node: the collapsed 9:16 channel exposes its
                // boundary ports and published parameters on one box.
                Subgraph::new(2, "CANAL 9:16", Some(2)).with_boundary(
                    vec![
                        PortSpec::new(
                            "video",
                            PortPayload::VideoFrame(VideoLayout::Bgra8),
                            PortCodec::Any,
                            false,
                            None,
                        ),
                        PortSpec::new(
                            "audio",
                            PortPayload::AudioPcm(PcmLayout::S16Le),
                            PortCodec::Any,
                            false,
                            None,
                        ),
                    ],
                    Vec::new(),
                    vec![
                        PublishedParam::new("bitrate_kbps", "6000"),
                        PublishedParam::new("resolucion", "1080x1920"),
                    ],
                ),
            ],
            nodes: vec![
                GraphNode::new(
                    1,
                    NodeKind::Capture(CaptureNodeKind::WaylandPortal),
                    8,
                    24,
                    Some(1),
                )
                .with_title("PANTALLA"),
                GraphNode::new(
                    2,
                    NodeKind::Capture(CaptureNodeKind::AlsaAudio),
                    8,
                    92,
                    Some(1),
                )
                .with_title("MIC ALSA"),
                GraphNode::new(
                    3,
                    NodeKind::Filter(FilterKind::ColorDitherNoise),
                    140,
                    24,
                    Some(1),
                )
                .with_title("COLOR/TRAMA"),
                GraphNode::new(4, NodeKind::Output(OutputNodeKind::Mkv), 296, 48, Some(1))
                    .with_title("GRABAR MKV"),
                GraphNode::new(5, NodeKind::Widget(WidgetNodeKind::Text), 140, 100, Some(1))
                    .with_title("TEXTO"),
                GraphNode::new(
                    6,
                    NodeKind::Output(OutputNodeKind::TikTok),
                    432,
                    60,
                    Some(2),
                )
                .with_title("TIKTOK 9:16"),
            ],
            edges: vec![
                GraphEdge::forward(1, 0, 3, 0),
                GraphEdge::forward(2, 0, 4, 1),
                GraphEdge::forward(2, 0, 6, 1),
                GraphEdge::forward(3, 0, 4, 0),
                GraphEdge::forward(3, 0, 6, 0),
                GraphEdge::forward(5, 0, 4, 2),
                GraphEdge::forward(5, 1, 4, 3),
            ],
        }
    }

    /// Returns a built-in preset by name (see [`PRESETS`]) after validating it.
    pub fn preset(name: &str) -> Result<Self, GraphError> {
        let graph = match preset_id(name) {
            Some(0) => Self::preset_16_9_twitch(),
            Some(1) => Self::preset_dual_16x9_9x16(),
            Some(2) => Self::preset_local_mkv_1min(),
            _ => return Err(GraphError::UnknownPreset(name.to_string())),
        };
        graph.validate()?;
        Ok(graph)
    }

    /// 16:9 single-output preset: Wayland/PipeWire video + ALSA mic through the
    /// color/dither/noise filter into a Twitch output, with the chat widget
    /// wired as overlay/control.
    pub fn preset_16_9_twitch() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            subgraphs: vec![Subgraph::new(1, "16:9 TWITCH", Some(1))],
            nodes: vec![
                GraphNode::new(
                    1,
                    NodeKind::Capture(CaptureNodeKind::WaylandPortal),
                    8,
                    24,
                    Some(1),
                )
                .with_title("PANTALLA"),
                GraphNode::new(
                    2,
                    NodeKind::Capture(CaptureNodeKind::AlsaAudio),
                    8,
                    92,
                    Some(1),
                )
                .with_title("MIC ALSA"),
                GraphNode::new(
                    3,
                    NodeKind::Filter(FilterKind::ColorDitherNoise),
                    140,
                    24,
                    Some(1),
                )
                .with_title("COLOR/TRAMA"),
                GraphNode::new(
                    4,
                    NodeKind::Output(OutputNodeKind::Twitch),
                    296,
                    48,
                    Some(1),
                )
                .with_title("TWITCH 16:9"),
                GraphNode::new(5, NodeKind::Widget(WidgetNodeKind::Chat), 140, 100, Some(1))
                    .with_title("CHAT"),
            ],
            edges: vec![
                GraphEdge::forward(1, 0, 3, 0),
                GraphEdge::forward(2, 0, 4, 1),
                GraphEdge::forward(3, 0, 4, 0),
                GraphEdge::forward(5, 0, 4, 2),
                GraphEdge::forward(5, 1, 4, 3),
            ],
        }
    }

    /// Dual preset: identical to `local-mkv-1min` (16:9 MKV + 9:16 TikTok
    /// channel sharing sources) with the 16:9 lane modeled as a Twitch output.
    pub fn preset_dual_16x9_9x16() -> Self {
        let mut graph = Self::preset_local_mkv_1min();
        graph.subgraphs[0] = Subgraph::new(1, "16:9 TWITCH", Some(1));
        if let Some(node) = graph.nodes.iter_mut().find(|node| node.id == 4) {
            node.kind = NodeKind::Output(OutputNodeKind::Twitch);
            node.title = "TWITCH 16:9".into();
        }
        graph
    }

    pub fn node(&self, id: u64) -> Option<&GraphNode> {
        self.nodes.iter().find(|node| node.id == id)
    }

    pub fn node_mut(&mut self, id: u64) -> Option<&mut GraphNode> {
        self.nodes.iter_mut().find(|node| node.id == id)
    }

    pub fn node_param(&self, id: u64, key: &str) -> Option<&str> {
        self.node(id).and_then(|node| node.param(key))
    }

    /// Upserts a parameter on an existing node. Deterministic validation:
    /// empty keys, over-long keys/values and unknown nodes are rejected without
    /// touching the graph, so callers can apply it inside a hot-swap edit.
    pub fn set_node_param(&mut self, id: u64, key: &str, value: &str) -> Result<(), GraphError> {
        if !param_key_value_ok(key, value) {
            if key.is_empty() || key.len() > MAX_PARAM_KEY_LEN {
                return Err(GraphError::Json(format!("param invalido: clave {key:?}")));
            }
            return Err(GraphError::Json(format!(
                "param invalido: valor de {key} demasiado largo"
            )));
        }
        let node = self
            .nodes
            .iter_mut()
            .find(|node| node.id == id)
            .ok_or(GraphError::UnknownNode(id))?;
        node.set_param(key, value);
        Ok(())
    }

    pub fn remove_node_param(&mut self, id: u64, key: &str) -> Result<Option<String>, GraphError> {
        let node = self
            .nodes
            .iter_mut()
            .find(|node| node.id == id)
            .ok_or(GraphError::UnknownNode(id))?;
        Ok(node.remove_param(key))
    }

    pub fn subgraph(&self, id: u32) -> Option<&Subgraph> {
        self.subgraphs.iter().find(|subgraph| subgraph.id == id)
    }

    pub fn nodes_in_subgraph(&self, id: u32) -> Vec<&GraphNode> {
        self.nodes
            .iter()
            .filter(|node| node.subgraph == Some(id))
            .collect()
    }

    pub fn add_subgraph(&mut self, title: impl Into<String>, canvas: Option<u64>) -> u32 {
        let id = self
            .subgraphs
            .iter()
            .map(|subgraph| subgraph.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        self.subgraphs.push(Subgraph::new(id, title, canvas));
        id
    }

    pub fn add_node(
        &mut self,
        kind: NodeKind,
        x: i32,
        y: i32,
        subgraph: Option<u32>,
    ) -> Result<u64, GraphError> {
        if let Some(id) = subgraph {
            if self.subgraph(id).is_none() {
                return Err(GraphError::UnknownSubgraph(id));
            }
        }
        let id = self
            .nodes
            .iter()
            .map(|node| node.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        self.nodes.push(GraphNode::new(id, kind, x, y, subgraph));
        Ok(id)
    }

    pub fn remove_node(&mut self, id: u64) -> Result<(), GraphError> {
        let before = self.nodes.len();
        self.nodes.retain(|node| node.id != id);
        if self.nodes.len() == before {
            return Err(GraphError::UnknownNode(id));
        }
        self.edges
            .retain(|edge| edge.from_node != id && edge.to_node != id);
        Ok(())
    }

    pub fn move_node(&mut self, id: u64, x: i32, y: i32) -> Result<(), GraphError> {
        let node = self
            .nodes
            .iter_mut()
            .find(|node| node.id == id)
            .ok_or(GraphError::UnknownNode(id))?;
        node.x = clamp_x(x);
        node.y = clamp_y(y);
        Ok(())
    }

    pub fn set_subgraph_collapsed(&mut self, id: u32, collapsed: bool) -> Result<(), GraphError> {
        let subgraph = self
            .subgraphs
            .iter_mut()
            .find(|subgraph| subgraph.id == id)
            .ok_or(GraphError::UnknownSubgraph(id))?;
        subgraph.collapsed = collapsed;
        Ok(())
    }

    /// Flips a subgraph between expanded and collapsed and returns the new
    /// `collapsed` flag.
    pub fn toggle_subgraph(&mut self, id: u32) -> Result<bool, GraphError> {
        let subgraph = self
            .subgraphs
            .iter_mut()
            .find(|subgraph| subgraph.id == id)
            .ok_or(GraphError::UnknownSubgraph(id))?;
        subgraph.collapsed = !subgraph.collapsed;
        Ok(subgraph.collapsed)
    }

    /// `[B]` bypass: the node is skipped and its outputs forward the upstream
    /// source straight to consumers. Returns the new flag.
    pub fn set_node_bypass(&mut self, id: u64, bypass: bool) -> Result<(), GraphError> {
        let node = self
            .nodes
            .iter_mut()
            .find(|node| node.id == id)
            .ok_or(GraphError::UnknownNode(id))?;
        node.bypass = bypass;
        Ok(())
    }

    /// `[M]` mute: the node leaves the active plan; downstream lanes that do
    /// not depend on it keep running.
    pub fn set_node_muted(&mut self, id: u64, muted: bool) -> Result<(), GraphError> {
        let node = self
            .nodes
            .iter_mut()
            .find(|node| node.id == id)
            .ok_or(GraphError::UnknownNode(id))?;
        node.muted = muted;
        Ok(())
    }

    /// `[S]` solo: enabling it clears solo on every other node. When any node
    /// is soloed, only solo nodes, their ancestors and descendants stay active.
    pub fn set_node_solo(&mut self, id: u64, solo: bool) -> Result<(), GraphError> {
        if self.node(id).is_none() {
            return Err(GraphError::UnknownNode(id));
        }
        if solo {
            for node in &mut self.nodes {
                node.solo = node.id == id;
            }
        } else if let Some(node) = self.nodes.iter_mut().find(|node| node.id == id) {
            node.solo = false;
        }
        Ok(())
    }

    pub fn toggle_node_bypass(&mut self, id: u64) -> Result<bool, GraphError> {
        let node = self
            .nodes
            .iter_mut()
            .find(|node| node.id == id)
            .ok_or(GraphError::UnknownNode(id))?;
        node.bypass = !node.bypass;
        Ok(node.bypass)
    }

    pub fn toggle_node_muted(&mut self, id: u64) -> Result<bool, GraphError> {
        let node = self
            .nodes
            .iter_mut()
            .find(|node| node.id == id)
            .ok_or(GraphError::UnknownNode(id))?;
        node.muted = !node.muted;
        Ok(node.muted)
    }

    pub fn toggle_node_solo(&mut self, id: u64) -> Result<bool, GraphError> {
        let next = !self.node(id).ok_or(GraphError::UnknownNode(id))?.solo;
        self.set_node_solo(id, next)?;
        Ok(next)
    }

    /// Solved wire for an input port after bypass forwarding: follows bypassed
    /// nodes upstream (chaining) and returns the real producing node/port plus
    /// the conversion to the consumer's port. A direct non-bypassed source
    /// resolves to itself. When a bypassed node has no compatible upstream to
    /// forward, the wire resolves to `None` so the consumer falls back to the
    /// port's declared fallback (optional) or degrades as `Bypassed`
    /// (required).
    fn resolved_input(
        &self,
        node: u64,
        port: u8,
        bypassed: &BTreeSet<u64>,
    ) -> Option<(u64, u8, Conversion)> {
        let consumer = self.node(node)?;
        let consumer_port = consumer.inputs().get(usize::from(port))?;
        let mut current = self.input_source(node, port)?;
        let mut budget = self.nodes.len().saturating_add(1);
        while budget > 0 {
            budget -= 1;
            let source = self.node(current.0)?;
            let source_port = source.outputs().get(usize::from(current.1))?;
            if bypassed.contains(&source.id) {
                let mut forwarded = None;
                for (index, _input_port) in source.inputs().iter().enumerate() {
                    let input_index = u8::try_from(index).unwrap_or(u8::MAX);
                    let Some(upstream) = self.input_source(source.id, input_index) else {
                        continue;
                    };
                    let Some(upstream_node) = self.node(upstream.0) else {
                        continue;
                    };
                    let Some(upstream_port) = upstream_node.outputs().get(usize::from(upstream.1))
                    else {
                        continue;
                    };
                    // Forward only a wire that can carry the bypassed node's
                    // output payload to its consumers with a declared
                    // conversion.
                    if resolve_conversion(upstream_port, source_port).is_ok()
                        && resolve_conversion(upstream_port, consumer_port).is_ok()
                    {
                        forwarded = Some(upstream);
                        break;
                    }
                }
                current = forwarded?;
                continue;
            }
            let conversion = resolve_conversion(source_port, consumer_port).ok()?;
            return Some((current.0, current.1, conversion));
        }
        None
    }

    /// Compiled per-branch execution plan. `BranchStep::bypassed` marks nodes
    /// whose own work is skipped; their wires still resolve transparently to
    /// the upstream producer in `BranchStep::inputs`.
    ///
    /// Semantics, in precedence order:
    /// 1. `muted` nodes and every node that depends on them through a
    ///    required input leave the plan (`Muted` / `SourceInactive`).
    /// 2. When any node is `solo`, only solo nodes plus their ancestors and
    ///    descendants stay (`NotSolo` for the rest).
    /// 3. Eligible live `bypass` skips the node and forwards its wire to consumers;
    ///    if a required consumer ends up without a compatible source, it is
    ///    reported as `Bypassed`.
    /// 4. Availability `Contract`/`Unavailable` degrades the node and its
    ///    required-input descendants (`NodeAvailability` / `SourceInactive`).
    pub fn compile_with_availability<F>(&self, availability: F) -> Result<BranchPlan, GraphError>
    where
        F: Fn(NodeKind) -> NodeAvailability,
    {
        let base = self.validate()?;
        let soloing = self.nodes.iter().any(|node| node.solo);
        let mut availability_of: BTreeMap<u64, NodeAvailability> = BTreeMap::new();
        for node in &self.nodes {
            availability_of.insert(node.id, availability(node.kind));
        }

        let solo_scope = if soloing {
            self.solo_scope()?
        } else {
            BTreeSet::new()
        };

        // Bypassed nodes: evaluated-skipped nodes whose wires forward the
        // upstream producer straight to consumers. Sources have no upstream to
        // forward and outputs have no consumers, so neither is bypassed.
        use liucast_blood::{
            dag_bypass_scope, dag_degradation, BloodError, DagBypass, DagOrderError,
        };
        let eligibility: Vec<_> = self
            .nodes
            .iter()
            .map(|node| DagBypass {
                requested: node.bypass,
                muted: node.muted,
                outside_solo: soloing && !solo_scope.contains(&node.id),
                live: availability_of[&node.id] == NodeAvailability::Live,
                can_forward: !node.kind.is_output() && !node.inputs().is_empty(),
            })
            .collect();
        let selected = match dag_bypass_scope(&eligibility) {
            Ok(selected) => selected,
            Err(DagOrderError::Runtime(error @ BloodError::Unavailable(_))) => {
                static WARN: std::sync::Once = std::sync::Once::new();
                WARN.call_once(|| {
                    liucast_log::warn!("graph", "using Rust bypass fallback: {error}")
                });
                eligibility
                    .iter()
                    .map(|node| {
                        node.requested
                            && !node.muted
                            && !node.outside_solo
                            && node.live
                            && node.can_forward
                    })
                    .collect()
            }
            Err(DagOrderError::Bounds) => return Err(GraphError::TopologyBounds),
            Err(DagOrderError::Cycle) => return Err(GraphError::Cycle),
            Err(DagOrderError::Ports) => {
                return Err(GraphError::TopologyRuntime(BloodError::BloodStatus(4)))
            }
            Err(DagOrderError::Runtime(error)) => return Err(GraphError::TopologyRuntime(error)),
        };
        let bypassed: BTreeSet<_> = self
            .nodes
            .iter()
            .zip(selected)
            .filter_map(|(node, bypass)| bypass.then_some(node.id))
            .collect();

        // Resolve every input port (bypass chains solved to the real producer).
        let positions: BTreeMap<_, _> = base
            .order
            .iter()
            .copied()
            .enumerate()
            .map(|(slot, id)| (id, slot as u32))
            .collect();
        let mut availability_inputs = Vec::with_capacity(base.order.len());
        let mut steps_for = BTreeMap::new();
        for &id in &base.order {
            let node = self.node(id).ok_or(GraphError::UnknownNode(id))?;
            let mut inputs = Vec::with_capacity(node.inputs().len());
            let mut required = Vec::new();
            for (index, port) in node.inputs().iter().enumerate() {
                let port_index = u8::try_from(index).unwrap_or(u8::MAX);
                let source = self.input_source(node.id, port_index);
                let computed = match source {
                    Some(_) => self.resolved_input(node.id, port_index, &bypassed),
                    None => None,
                };
                if let (true, Some((original, _))) = (port.required, source) {
                    required.push(match computed {
                        Some((producer, _, _)) => DagDependency::Producer(positions[&producer]),
                        None => DagDependency::BrokenBypass(positions[&original]),
                    });
                }
                let input = match computed {
                    Some((from_node, from_port, conversion)) => BranchInput {
                        from: Some((from_node, from_port)),
                        conversion,
                        fallback: port.fallback,
                    },
                    None => BranchInput {
                        from: None,
                        conversion: Conversion::Identity,
                        fallback: port.fallback,
                    },
                };
                inputs.push(input);
            }
            let availability = availability_of[&id];
            let bypassed = bypassed.contains(&id);
            availability_inputs.push(DagAvailability {
                muted: node.muted,
                outside_solo: soloing && !solo_scope.contains(&id),
                bypassed,
                unavailable: availability != NodeAvailability::Live,
                required,
            });
            steps_for.insert(
                id,
                BranchStep {
                    node: id,
                    availability,
                    bypassed,
                    inputs,
                },
            );
        }

        let states = match dag_degradation(&availability_inputs) {
            Ok(states) => states,
            Err(DagOrderError::Runtime(error @ BloodError::Unavailable(_))) => {
                static WARN: std::sync::Once = std::sync::Once::new();
                WARN.call_once(|| {
                    liucast_log::warn!("graph", "using Rust degradation fallback: {error}")
                });
                fallback_degradation(&availability_inputs)
            }
            Err(DagOrderError::Bounds) => return Err(GraphError::TopologyBounds),
            Err(DagOrderError::Cycle) => return Err(GraphError::Cycle),
            Err(DagOrderError::Ports) => {
                return Err(GraphError::TopologyRuntime(BloodError::BloodStatus(4)));
            }
            Err(DagOrderError::Runtime(error)) => return Err(GraphError::TopologyRuntime(error)),
        };
        let mut reasons = BTreeMap::new();
        let mut effective = BTreeSet::new();
        let mut active_order = Vec::new();
        for (&id, state) in base.order.iter().zip(states) {
            let reason = match state {
                DagEffectiveness::Active => {
                    effective.insert(id);
                    active_order.push(id);
                    continue;
                }
                DagEffectiveness::Transparent => continue,
                DagEffectiveness::Muted => DegradeReason::Muted(id),
                DagEffectiveness::OutsideSolo => DegradeReason::NotSolo(id),
                DagEffectiveness::Unavailable => {
                    DegradeReason::NodeAvailability(availability_of[&id])
                }
                DagEffectiveness::Blocked(DagDependency::Producer(slot)) => {
                    DegradeReason::SourceInactive(base.order[slot as usize])
                }
                DagEffectiveness::Blocked(DagDependency::BrokenBypass(slot)) => {
                    DegradeReason::Bypassed(base.order[slot as usize])
                }
            };
            reasons.insert(id, reason);
        }

        let output_ids = self.branch_targets()?;

        let mut branches = Vec::with_capacity(output_ids.len());
        let edges: Vec<_> = self
            .edges
            .iter()
            .filter(|edge| !edge.is_feedback())
            .map(|edge| (positions[&edge.from_node], positions[&edge.to_node]))
            .collect();
        for batch in output_ids.chunks(32) {
            let targets: Vec<_> = batch.iter().map(|id| positions[id]).collect();
            let membership = branch_masks(base.order.len(), &targets, &edges)?;
            for (bit, &output) in batch.iter().enumerate() {
                let steps: Vec<BranchStep> = base
                    .order
                    .iter()
                    .zip(&membership)
                    .filter(|(_, mask)| *mask & (1 << bit) != 0)
                    .filter_map(|(id, _)| steps_for.get(id).cloned())
                    .collect();
                let reason = reasons.get(&output).copied();
                let is_active = effective.contains(&output) && reason.is_none();
                let drop_policy = self
                    .node(output)
                    .map(|node| match node.kind {
                        NodeKind::Output(kind) => drop_policy_for_node(kind),
                        _ => BranchDropPolicy::NeverDrop,
                    })
                    .unwrap_or(BranchDropPolicy::NeverDrop);
                branches.push(Branch {
                    source_node: output,
                    output_node: Some(output),
                    steps,
                    active: is_active,
                    reason,
                    drop_policy,
                });
            }
        }

        let inactive: Vec<InactiveNode> =
            self.nodes
                .iter()
                .filter(|node| {
                    !effective.contains(&node.id)
                        && !bypassed.contains(&node.id)
                        && reasons.contains_key(&node.id)
                })
                .map(|node| InactiveNode {
                    node: node.id,
                    availability: availability_of
                        .get(&node.id)
                        .copied()
                        .unwrap_or_else(|| node_availability(node.kind)),
                    reason: reasons.get(&node.id).copied().unwrap_or(
                        DegradeReason::NodeAvailability(NodeAvailability::Unavailable),
                    ),
                })
                .collect();

        let solo_nodes: Vec<u64> = self
            .nodes
            .iter()
            .filter(|node| node.solo)
            .map(|node| node.id)
            .collect();

        Ok(BranchPlan {
            branches,
            active_order,
            inactive,
            solo_nodes,
        })
    }

    /// Compiled execution plan using real host availability.
    pub fn execution_plan(&self) -> Result<BranchPlan, GraphError> {
        self.compile_with_availability(node_availability)
    }

    /// Called only after validation: endpoint IDs are known.
    fn branch_targets(&self) -> Result<Vec<u64>, GraphError> {
        use liucast_blood::{dag_branch_targets, BloodError, DagOrderError};
        let mut nodes: Vec<_> = self.nodes.iter().collect();
        nodes.sort_unstable_by_key(|node| node.id);
        let outputs: Vec<_> = nodes.iter().map(|node| node.kind.is_output()).collect();
        let producers: Vec<_> = self
            .edges
            .iter()
            .filter(|edge| !edge.is_feedback())
            .map(|edge| {
                nodes
                    .binary_search_by_key(&edge.from_node, |node| node.id)
                    .map(|slot| slot as u32)
                    .map_err(|_| GraphError::UnknownNode(edge.from_node))
            })
            .collect::<Result<_, _>>()?;
        let targets = match dag_branch_targets(&outputs, &producers) {
            Ok(targets) => targets,
            Err(DagOrderError::Runtime(error @ BloodError::Unavailable(_))) => {
                static WARN: std::sync::Once = std::sync::Once::new();
                WARN.call_once(|| {
                    liucast_log::warn!("graph", "using Rust branch target fallback: {error}")
                });
                let explicit = outputs.contains(&true);
                let outgoing: BTreeSet<_> = producers.into_iter().collect();
                outputs
                    .iter()
                    .zip(0u32..)
                    .filter_map(|(&output, slot)| {
                        (if explicit {
                            output
                        } else {
                            !outgoing.contains(&slot)
                        })
                        .then_some(slot)
                    })
                    .collect()
            }
            Err(DagOrderError::Bounds) => return Err(GraphError::TopologyBounds),
            Err(DagOrderError::Cycle) => return Err(GraphError::Cycle),
            Err(DagOrderError::Ports) => {
                return Err(GraphError::TopologyRuntime(BloodError::BloodStatus(4)))
            }
            Err(DagOrderError::Runtime(error)) => return Err(GraphError::TopologyRuntime(error)),
        };
        Ok(targets
            .into_iter()
            .map(|slot| nodes[slot as usize].id)
            .collect())
    }

    /// Called only after validation: endpoint IDs and acyclicity are known.
    fn solo_scope(&self) -> Result<BTreeSet<u64>, GraphError> {
        use liucast_blood::{dag_solo_scope, BloodError, DagOrderError};
        let positions: BTreeMap<_, _> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| (node.id, index as u32))
            .collect();
        let seeds: Vec<_> = self.nodes.iter().map(|node| node.solo).collect();
        let edges: Vec<_> = self
            .edges
            .iter()
            .filter(|edge| !edge.is_feedback())
            .map(|edge| (positions[&edge.from_node], positions[&edge.to_node]))
            .collect();
        let scope = match dag_solo_scope(&seeds, &edges) {
            Ok(scope) => scope,
            Err(DagOrderError::Runtime(BloodError::Unavailable(_))) => {
                let (_, mut forward) = fallback_topology(&seeds, &edges)?;
                let reverse: Vec<_> = edges.iter().map(|&(a, b)| (b, a)).collect();
                let (_, backward) = fallback_topology(&seeds, &reverse)?;
                for (mark, ancestor) in forward.iter_mut().zip(backward) {
                    *mark |= ancestor;
                }
                forward
            }
            Err(DagOrderError::Cycle) => return Err(GraphError::Cycle),
            Err(DagOrderError::Bounds) => return Err(GraphError::TopologyBounds),
            Err(DagOrderError::Ports) => {
                return Err(GraphError::TopologyRuntime(BloodError::BloodStatus(4)))
            }
            Err(DagOrderError::Runtime(error)) => return Err(GraphError::TopologyRuntime(error)),
        };
        Ok(self
            .nodes
            .iter()
            .zip(scope)
            .filter_map(|(node, marked)| marked.then_some(node.id))
            .collect())
    }

    pub fn edge_exists(&self, from_node: u64, from_port: u8, to_node: u64, to_port: u8) -> bool {
        self.edges.iter().any(|edge| {
            edge.from_node == from_node
                && edge.from_port == from_port
                && edge.to_node == to_node
                && edge.to_port == to_port
        })
    }

    /// Source feeding an input port, if any.
    pub fn input_source(&self, node: u64, port: u8) -> Option<(u64, u8)> {
        self.edges
            .iter()
            .find(|edge| edge.to_node == node && edge.to_port == port)
            .map(|edge| (edge.from_node, edge.from_port))
    }

    /// True when `to` is reachable from `from` following forward edges.
    pub fn reaches(&self, from: u64, to: u64) -> Result<bool, GraphError> {
        use liucast_blood::{dag_reaches, BloodError, DagOrderError};
        let positions: BTreeMap<_, _> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| (node.id, index as u32))
            .collect();
        let slot = |id| {
            positions
                .get(&id)
                .copied()
                .ok_or(GraphError::UnknownNode(id))
        };
        let start = slot(from)?;
        let target = slot(to)?;
        let edges = self
            .edges
            .iter()
            .filter(|edge| !edge.is_feedback())
            .map(|edge| Ok((slot(edge.from_node)?, slot(edge.to_node)?)))
            .collect::<Result<Vec<_>, GraphError>>()?;
        match dag_reaches(self.nodes.len(), start, target, &edges) {
            Ok(reaches) => Ok(reaches),
            Err(DagOrderError::Bounds) => Err(GraphError::TopologyBounds),
            Err(DagOrderError::Cycle) => Err(GraphError::Cycle),
            Err(DagOrderError::Ports) => {
                Err(GraphError::TopologyRuntime(BloodError::BloodStatus(4)))
            }
            Err(DagOrderError::Runtime(error @ BloodError::Unavailable(_))) => {
                static WARN: std::sync::Once = std::sync::Once::new();
                WARN.call_once(|| {
                    liucast_log::warn!("graph", "using Rust reachability fallback: {error}")
                });
                let mut seeds = vec![false; self.nodes.len()];
                seeds[start as usize] = true;
                let (_, reached) = fallback_topology(&seeds, &edges)?;
                Ok(reached[target as usize])
            }
            Err(DagOrderError::Runtime(error)) => Err(GraphError::TopologyRuntime(error)),
        }
    }

    pub fn connect(
        &mut self,
        from_node: u64,
        from_port: u8,
        to_node: u64,
        to_port: u8,
    ) -> Result<(), GraphError> {
        self.connect_edge(from_node, from_port, to_node, to_port, EdgeKind::Forward)
    }

    /// Declares an explicit feedback wire. Feedback edges are the only cycles
    /// the DAG accepts: they must carry a `ControlSignal` and are excluded from
    /// the topological order (the engine delays them by one tick). Forward
    /// edges closing a loop are always rejected with [`GraphError::Cycle`].
    pub fn connect_feedback(
        &mut self,
        from_node: u64,
        from_port: u8,
        to_node: u64,
        to_port: u8,
    ) -> Result<(), GraphError> {
        self.connect_edge(from_node, from_port, to_node, to_port, EdgeKind::Feedback)
    }

    fn connect_edge(
        &mut self,
        from_node: u64,
        from_port: u8,
        to_node: u64,
        to_port: u8,
        kind: EdgeKind,
    ) -> Result<(), GraphError> {
        if from_node == to_node {
            return Err(GraphError::SelfLoop(from_node));
        }
        let source = self
            .node(from_node)
            .ok_or(GraphError::UnknownNode(from_node))?;
        let target = self.node(to_node).ok_or(GraphError::UnknownNode(to_node))?;
        let Some(out_port) = source.outputs().get(usize::from(from_port)) else {
            return Err(GraphError::PortOutOfRange {
                node: from_node,
                port: from_port,
            });
        };
        let Some(in_port) = target.inputs().get(usize::from(to_port)) else {
            return Err(GraphError::PortOutOfRange {
                node: to_node,
                port: to_port,
            });
        };
        match resolve_conversion(out_port, in_port) {
            Ok(_) => {}
            Err(PortCompatError::Kind { .. } | PortCompatError::Codec) => {
                return Err(GraphError::IncompatiblePorts {
                    from: from_node,
                    to: to_node,
                });
            }
            Err(PortCompatError::UndeclaredConversion { from, to }) => {
                return Err(GraphError::IncompatiblePayloads {
                    from: from_node,
                    from_port,
                    to: to_node,
                    to_port,
                    from_payload: from,
                    to_payload: to,
                });
            }
        }
        if kind == EdgeKind::Feedback && !matches!(out_port.payload, PortPayload::ControlSignal) {
            return Err(GraphError::FeedbackNotControl {
                from: from_node,
                from_port,
            });
        }
        if self.edge_exists(from_node, from_port, to_node, to_port) {
            return Err(GraphError::DuplicateEdge);
        }
        if self.input_source(to_node, to_port).is_some() {
            return Err(GraphError::InputOccupied {
                node: to_node,
                port: to_port,
            });
        }
        if kind == EdgeKind::Forward && self.reaches(to_node, from_node)? {
            return Err(GraphError::Cycle);
        }
        self.edges.push(GraphEdge {
            from_node,
            from_port,
            to_node,
            to_port,
            kind,
        });
        Ok(())
    }

    pub fn disconnect(&mut self, from_node: u64, from_port: u8, to_node: u64, to_port: u8) -> bool {
        let before = self.edges.len();
        self.edges.retain(|edge| {
            !(edge.from_node == from_node
                && edge.from_port == from_port
                && edge.to_node == to_node
                && edge.to_port == to_port)
        });
        self.edges.len() != before
    }

    /// Full strict structural validation: schema, references, ports, typed
    /// payloads and declared conversions, single input occupancy, feedback
    /// rules, required inputs, acyclicity of forward edges and reachability
    /// from source nodes. Returns every node in execution order; use [`Graph::plan`]
    /// for the degraded active subset.
    pub fn validate(&self) -> Result<TopologicalPlan, GraphError> {
        self.validate_topology(true)
    }

    fn validate_topology(&self, require_complete: bool) -> Result<TopologicalPlan, GraphError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(GraphError::SchemaVersion(self.schema_version));
        }

        let mut subgraph_ids = BTreeSet::new();
        for subgraph in &self.subgraphs {
            if !subgraph_ids.insert(subgraph.id) {
                return Err(GraphError::DuplicateSubgraph(subgraph.id));
            }
        }

        let mut node_ids = BTreeSet::new();
        let nodes: BTreeMap<u64, &GraphNode> =
            self.nodes.iter().map(|node| (node.id, node)).collect();
        for node in &self.nodes {
            if !node_ids.insert(node.id) {
                return Err(GraphError::DuplicateNode(node.id));
            }
            if let Some(subgraph) = node.subgraph {
                if !subgraph_ids.contains(&subgraph) {
                    return Err(GraphError::UnknownSubgraph(subgraph));
                }
            }
            if node.x < 0 || node.x > GRAPH_MAX_X || node.y < 0 || node.y > GRAPH_MAX_Y {
                return Err(GraphError::Json(format!(
                    "coordenada fuera de rango en nodo {}",
                    node.id
                )));
            }
        }

        let mut edge_set = BTreeSet::new();
        let mut occupied: BTreeSet<(u64, u8)> = BTreeSet::new();
        for edge in &self.edges {
            if !edge_set.insert(*edge) {
                return Err(GraphError::DuplicateEdge);
            }
            let source = nodes
                .get(&edge.from_node)
                .ok_or(GraphError::UnknownNode(edge.from_node))?;
            let target = nodes
                .get(&edge.to_node)
                .ok_or(GraphError::UnknownNode(edge.to_node))?;
            if edge.from_node == edge.to_node {
                return Err(GraphError::SelfLoop(edge.from_node));
            }
            let Some(out_port) = source.outputs().get(usize::from(edge.from_port)) else {
                return Err(GraphError::PortOutOfRange {
                    node: edge.from_node,
                    port: edge.from_port,
                });
            };
            let Some(in_port) = target.inputs().get(usize::from(edge.to_port)) else {
                return Err(GraphError::PortOutOfRange {
                    node: edge.to_node,
                    port: edge.to_port,
                });
            };
            match resolve_conversion(out_port, in_port) {
                Ok(_) => {}
                Err(PortCompatError::Kind { .. } | PortCompatError::Codec) => {
                    return Err(GraphError::IncompatiblePorts {
                        from: edge.from_node,
                        to: edge.to_node,
                    });
                }
                Err(PortCompatError::UndeclaredConversion { from, to }) => {
                    return Err(GraphError::IncompatiblePayloads {
                        from: edge.from_node,
                        from_port: edge.from_port,
                        to: edge.to_node,
                        to_port: edge.to_port,
                        from_payload: from,
                        to_payload: to,
                    });
                }
            }
            if edge.is_feedback() && !matches!(out_port.payload, PortPayload::ControlSignal) {
                return Err(GraphError::FeedbackNotControl {
                    from: edge.from_node,
                    from_port: edge.from_port,
                });
            }
            if !occupied.insert((edge.to_node, edge.to_port)) {
                return Err(GraphError::InputOccupied {
                    node: edge.to_node,
                    port: edge.to_port,
                });
            }
        }

        if require_complete {
            for node in &self.nodes {
                for (index, _) in node
                    .inputs()
                    .iter()
                    .enumerate()
                    .filter(|(_, port)| port.required)
                {
                    let port_index = u8::try_from(index).unwrap_or(u8::MAX);
                    if !occupied.contains(&(node.id, port_index)) {
                        return Err(GraphError::MissingRequiredInput {
                            node: node.id,
                            port: port_index,
                        });
                    }
                }
            }
        }

        let indices: BTreeMap<_, _> = node_ids
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i as u32))
            .collect();
        let edges: Vec<_> = self
            .edges
            .iter()
            .filter(|edge| !edge.is_feedback())
            .map(|edge| (indices[&edge.from_node], indices[&edge.to_node]))
            .collect();
        let ids: Vec<_> = node_ids.into_iter().collect();
        let sources: Vec<_> = ids.iter().map(|id| nodes[id].is_source()).collect();
        let (order, reached) = topology(&sources, &edges)?;
        if require_complete {
            if let Some(node) = self
                .nodes
                .iter()
                .find(|node| !reached[indices[&node.id] as usize])
            {
                return Err(GraphError::Unreachable(node.id));
            }
        }

        Ok(TopologicalPlan {
            order: order.into_iter().map(|index| ids[index as usize]).collect(),
            inactive: Vec::new(),
        })
    }

    /// Degraded execution plan: nodes whose availability is not `Live`
    /// (`Contract`/`Unavailable`) and any downstream node whose required input
    /// depends on them are left out of `order` and listed in `inactive`.
    /// Optional inputs resolve through their declared fallback and never
    /// invalidate the plan. Structural errors still fail through `validate`.
    pub fn plan(&self) -> Result<TopologicalPlan, GraphError> {
        self.plan_with_availability(node_availability)
    }

    /// Same as [`Graph::plan`] but with an injected availability oracle so the
    /// host can reuse a cached probe per frame and tests stay deterministic
    /// regardless of the machine's capture/transport state.
    pub fn plan_with_availability<F>(&self, availability: F) -> Result<TopologicalPlan, GraphError>
    where
        F: Fn(NodeKind) -> NodeAvailability,
    {
        let base = self.validate()?;
        let mut inactive: BTreeMap<u64, InactiveNode> = BTreeMap::new();
        for id in &base.order {
            let Some(node) = self.node(*id) else {
                continue;
            };
            let availability = availability(node.kind);
            if availability != NodeAvailability::Live {
                inactive.insert(
                    *id,
                    InactiveNode {
                        node: *id,
                        availability,
                        reason: DegradeReason::NodeAvailability(availability),
                    },
                );
                continue;
            }
            let mut reason = None;
            for (index, port) in node.inputs().iter().enumerate() {
                let port_index = u8::try_from(index).unwrap_or(u8::MAX);
                if port.fallback.is_some() {
                    continue;
                }
                if let Some((from_node, _)) = self.input_source(*id, port_index) {
                    if inactive.contains_key(&from_node) {
                        reason = Some(DegradeReason::SourceInactive(from_node));
                        break;
                    }
                }
            }
            if let Some(reason) = reason {
                inactive.insert(
                    *id,
                    InactiveNode {
                        node: *id,
                        availability,
                        reason,
                    },
                );
            }
        }
        let order = base
            .order
            .into_iter()
            .filter(|id| !inactive.contains_key(id))
            .collect();
        Ok(TopologicalPlan {
            order,
            inactive: inactive.into_values().collect(),
        })
    }

    /// Resolution of every input port of `node` in the degraded plan:
    /// connected (with its explicit conversion), fallback, or missing.
    pub fn port_statuses(&self, node: u64) -> Result<Vec<PortStatus>, GraphError> {
        self.port_statuses_with_availability(node, node_availability)
    }

    /// Same as [`Graph::port_statuses`] but with an injected availability
    /// oracle, mirroring [`Graph::plan_with_availability`].
    pub fn port_statuses_with_availability<F>(
        &self,
        node: u64,
        availability: F,
    ) -> Result<Vec<PortStatus>, GraphError>
    where
        F: Fn(NodeKind) -> NodeAvailability,
    {
        let plan = self.plan_with_availability(availability)?;
        let active: BTreeSet<u64> = plan.order.iter().copied().collect();
        let graph_node = self.node(node).ok_or(GraphError::UnknownNode(node))?;
        let mut statuses = Vec::with_capacity(graph_node.inputs().len());
        for (index, port) in graph_node.inputs().iter().enumerate() {
            let port_index = u8::try_from(index).unwrap_or(u8::MAX);
            let status = match self.input_source(node, port_index) {
                Some((from_node, from_port)) => {
                    if active.contains(&from_node) {
                        let conversion = self
                            .node(from_node)
                            .and_then(|source| source.outputs().get(usize::from(from_port)))
                            .and_then(|out_port| resolve_conversion(out_port, port).ok())
                            .unwrap_or(Conversion::Identity);
                        PortStatus::Connected {
                            from: from_node,
                            from_port,
                            conversion,
                        }
                    } else if let Some(fallback) = port.fallback {
                        PortStatus::Fallback(fallback)
                    } else {
                        PortStatus::Missing
                    }
                }
                None => match port.fallback {
                    Some(fallback) => PortStatus::Fallback(fallback),
                    None => PortStatus::Missing,
                },
            };
            statuses.push(status);
        }
        Ok(statuses)
    }

    /// Updates or publishes a parameter on a compound subgraph.
    pub fn set_subgraph_param(
        &mut self,
        id: u32,
        key: &str,
        value: impl Into<String>,
    ) -> Result<(), GraphError> {
        let subgraph = self
            .subgraphs
            .iter_mut()
            .find(|subgraph| subgraph.id == id)
            .ok_or(GraphError::UnknownSubgraph(id))?;
        let value = value.into();
        if let Some(param) = subgraph.params.iter_mut().find(|param| param.key == key) {
            param.value = value;
        } else {
            subgraph.params.push(PublishedParam::new(key, value));
        }
        Ok(())
    }

    pub fn topological_order(&self) -> Result<Vec<u64>, GraphError> {
        Ok(self.validate()?.order)
    }

    /// Deterministic JSON: subgraphs sorted by id, nodes by id and edges by
    /// their tuple order, with a fixed field order.
    pub fn to_json(&self) -> Result<String, GraphError> {
        let mut subgraphs = self.subgraphs.clone();
        subgraphs.sort_by_key(|subgraph| subgraph.id);
        let mut nodes = self.nodes.clone();
        nodes.sort_by_key(|node| node.id);
        let mut edges = self.edges.clone();
        edges.sort();

        let subgraph_values: Vec<JsonValue> = subgraphs
            .iter()
            .map(|subgraph| {
                let port_values = |ports: &[PortSpec]| -> JsonValue {
                    JsonValue::Array(
                        ports
                            .iter()
                            .map(|port| {
                                JsonValue::Object(vec![
                                    (
                                        "name".into(),
                                        JsonValue::String(port_name_key(port.name).into()),
                                    ),
                                    (
                                        "payload".into(),
                                        JsonValue::String(payload_key(port.payload).into()),
                                    ),
                                    (
                                        "codec".into(),
                                        JsonValue::String(port.codec.label_es().into()),
                                    ),
                                    ("required".into(), JsonValue::Bool(port.required)),
                                    (
                                        "fallback".into(),
                                        port.fallback
                                            .map(|fallback| {
                                                JsonValue::String(fallback_key(fallback).into())
                                            })
                                            .unwrap_or(JsonValue::Null),
                                    ),
                                ])
                            })
                            .collect(),
                    )
                };
                let param_values: Vec<JsonValue> = subgraph
                    .params
                    .iter()
                    .map(|param| {
                        JsonValue::Object(vec![
                            ("key".into(), JsonValue::String(param.key.clone())),
                            ("value".into(), JsonValue::String(param.value.clone())),
                        ])
                    })
                    .collect();
                JsonValue::Object(vec![
                    ("id".into(), JsonValue::Number(f64::from(subgraph.id))),
                    ("title".into(), JsonValue::String(subgraph.title.clone())),
                    (
                        "canvas".into(),
                        subgraph
                            .canvas
                            .map(|canvas| JsonValue::Number(canvas as f64))
                            .unwrap_or(JsonValue::Null),
                    ),
                    ("collapsed".into(), JsonValue::Bool(subgraph.collapsed)),
                    ("inputs".into(), port_values(&subgraph.inputs)),
                    ("outputs".into(), port_values(&subgraph.outputs)),
                    ("params".into(), JsonValue::Array(param_values)),
                ])
            })
            .collect();
        let node_values: Vec<JsonValue> = nodes
            .iter()
            .map(|node| {
                let mut fields = vec![
                    ("id".into(), JsonValue::Number(node.id as f64)),
                    (
                        "type".into(),
                        JsonValue::String(node.kind.type_name().into()),
                    ),
                    ("kind".into(), JsonValue::String(node.kind.name().into())),
                    ("title".into(), JsonValue::String(node.title.clone())),
                    ("x".into(), JsonValue::Number(f64::from(node.x))),
                    ("y".into(), JsonValue::Number(f64::from(node.y))),
                    (
                        "subgraph".into(),
                        node.subgraph
                            .map(|subgraph| JsonValue::Number(f64::from(subgraph)))
                            .unwrap_or(JsonValue::Null),
                    ),
                    ("bypass".into(), JsonValue::Bool(node.bypass)),
                    ("muted".into(), JsonValue::Bool(node.muted)),
                    ("solo".into(), JsonValue::Bool(node.solo)),
                ];
                // Additive field: legacy v1 JSON without `params` stays
                // byte-identical for graphs that never published one.
                if !node.params.is_empty() {
                    let mut params = node.params.clone();
                    params.sort_by(|left, right| left.key.cmp(&right.key));
                    let param_values: Vec<JsonValue> = params
                        .iter()
                        .map(|param| {
                            JsonValue::Object(vec![
                                ("key".into(), JsonValue::String(param.key.clone())),
                                ("value".into(), JsonValue::String(param.value.clone())),
                            ])
                        })
                        .collect();
                    fields.push(("params".into(), JsonValue::Array(param_values)));
                }
                JsonValue::Object(fields)
            })
            .collect();
        let edge_values: Vec<JsonValue> = edges
            .iter()
            .map(|edge| {
                JsonValue::Object(vec![
                    ("from".into(), JsonValue::Number(edge.from_node as f64)),
                    (
                        "from_port".into(),
                        JsonValue::Number(f64::from(edge.from_port)),
                    ),
                    ("to".into(), JsonValue::Number(edge.to_node as f64)),
                    ("to_port".into(), JsonValue::Number(f64::from(edge.to_port))),
                    (
                        "kind".into(),
                        JsonValue::String(
                            match edge.kind {
                                EdgeKind::Forward => "forward",
                                EdgeKind::Feedback => "feedback",
                            }
                            .into(),
                        ),
                    ),
                ])
            })
            .collect();
        let root = JsonValue::Object(vec![
            (
                "schema_version".into(),
                JsonValue::Number(f64::from(self.schema_version)),
            ),
            ("subgraphs".into(), JsonValue::Array(subgraph_values)),
            ("nodes".into(), JsonValue::Array(node_values)),
            ("edges".into(), JsonValue::Array(edge_values)),
        ]);
        to_json(&root).map_err(|error| GraphError::Json(error.to_string()))
    }

    /// Deterministic `.lcg` archive: `LIUCAST-GRAPH 2` header followed by the
    /// canonical JSON document (`schema_version = 1`).
    pub fn to_lcg(&self) -> Result<String, GraphError> {
        Ok(format!("{LCG_HEADER} {LCG_VERSION}\n{}\n", self.to_json()?))
    }

    /// Parses a `.lcg` archive (`LIUCAST-GRAPH 2` header) or a legacy JSON v1
    /// graph without header (migrated transparently). Validates the result.
    pub fn from_lcg(text: &str) -> Result<Self, GraphError> {
        let prefix = format!("{LCG_HEADER} ");
        if let Some(rest) = text.strip_prefix(&prefix) {
            let (header, body) = rest.split_once('\n').unwrap_or((rest, ""));
            let version = header
                .trim()
                .parse::<u32>()
                .map_err(|_| GraphError::Json("cabecera .lcg invalida".into()))?;
            if version != LCG_VERSION {
                return Err(GraphError::SchemaVersion(version));
            }
            return Self::from_json(body);
        }
        Self::from_json(text)
    }

    pub fn from_json(text: &str) -> Result<Self, GraphError> {
        Self::decode_json(text, true)
    }

    /// Reads an editor draft without requiring every input to be wired.
    /// References, port compatibility and forward acyclicity remain mandatory.
    pub fn from_draft_json(text: &str) -> Result<Self, GraphError> {
        Self::decode_json(text, false)
    }

    fn decode_json(text: &str, require_complete: bool) -> Result<Self, GraphError> {
        let root = parse_json(text).map_err(|error| GraphError::Json(error.to_string()))?;
        let schema_version = root
            .get("schema_version")
            .and_then(json_u64)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| GraphError::Json("falta schema_version".into()))?;
        if schema_version != SCHEMA_VERSION {
            return Err(GraphError::SchemaVersion(schema_version));
        }
        if !require_complete {
            for key in ["subgraphs", "nodes", "edges"] {
                if !matches!(root.get(key), Some(JsonValue::Array(_))) {
                    return Err(GraphError::Json(format!(
                        "borrador: {key} debe ser un array"
                    )));
                }
            }
        }

        let mut subgraphs = Vec::new();
        if let Some(JsonValue::Array(values)) = root.get("subgraphs") {
            for value in values {
                let id = value
                    .get("id")
                    .and_then(json_u64)
                    .and_then(|id| u32::try_from(id).ok())
                    .ok_or_else(|| GraphError::Json("subgrafo sin id".into()))?;
                let title = value
                    .get("title")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("SUB")
                    .to_string();
                let canvas = match value.get("canvas") {
                    None | Some(JsonValue::Null) => None,
                    Some(other) => Some(
                        json_u64(other)
                            .ok_or_else(|| GraphError::Json("canvas invalido".into()))?,
                    ),
                };
                let collapsed = value
                    .get("collapsed")
                    .and_then(JsonValue::as_bool)
                    .unwrap_or(false);
                let ports_from_json = |key: &str| -> Result<Vec<PortSpec>, GraphError> {
                    let mut ports = Vec::new();
                    if let Some(JsonValue::Array(values)) = value.get(key) {
                        for port in values {
                            let name = port
                                .get("name")
                                .and_then(JsonValue::as_str)
                                .unwrap_or("port");
                            let payload = port
                                .get("payload")
                                .and_then(JsonValue::as_str)
                                .and_then(parse_payload_key)
                                .ok_or_else(|| {
                                    GraphError::Json(format!("payload invalido en {key}"))
                                })?;
                            let codec = port
                                .get("codec")
                                .and_then(JsonValue::as_str)
                                .and_then(parse_codec_label)
                                .unwrap_or(PortCodec::Any);
                            let required = port
                                .get("required")
                                .and_then(JsonValue::as_bool)
                                .unwrap_or(false);
                            let fallback = match port.get("fallback") {
                                None | Some(JsonValue::Null) => None,
                                Some(other) => {
                                    Some(other.as_str().and_then(parse_fallback_key).ok_or_else(
                                        || GraphError::Json("fallback invalido".into()),
                                    )?)
                                }
                            };
                            ports.push(PortSpec::new(
                                port_name_key(name),
                                payload,
                                codec,
                                required,
                                fallback,
                            ));
                        }
                    }
                    Ok(ports)
                };
                let inputs = ports_from_json("inputs")?;
                let outputs = ports_from_json("outputs")?;
                let mut params = Vec::new();
                if let Some(JsonValue::Array(values)) = value.get("params") {
                    for param in values {
                        let key = param
                            .get("key")
                            .and_then(JsonValue::as_str)
                            .ok_or_else(|| GraphError::Json("param sin key".into()))?;
                        let param_value =
                            param.get("value").and_then(JsonValue::as_str).unwrap_or("");
                        params.push(PublishedParam::new(key, param_value));
                    }
                }
                subgraphs.push(Subgraph {
                    id,
                    title,
                    canvas,
                    collapsed,
                    inputs,
                    outputs,
                    params,
                });
            }
        }

        let mut nodes = Vec::new();
        if let Some(JsonValue::Array(values)) = root.get("nodes") {
            for value in values {
                let id = value
                    .get("id")
                    .and_then(json_u64)
                    .ok_or_else(|| GraphError::Json("nodo sin id".into()))?;
                let type_name = value
                    .get("type")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| GraphError::Json("nodo sin type".into()))?;
                let kind_name = value
                    .get("kind")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| GraphError::Json("nodo sin kind".into()))?;
                let kind = parse_node_kind(type_name, kind_name).ok_or_else(|| {
                    GraphError::Json(format!("tipo desconocido {type_name}/{kind_name}"))
                })?;
                let title = value
                    .get("title")
                    .and_then(JsonValue::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| kind.label_es().to_string());
                let x = json_coord(value.get("x"), GRAPH_MAX_X)?;
                let y = json_coord(value.get("y"), GRAPH_MAX_Y)?;
                let subgraph = match value.get("subgraph") {
                    None | Some(JsonValue::Null) => None,
                    Some(other) => Some(
                        json_u64(other)
                            .and_then(|id| u32::try_from(id).ok())
                            .ok_or_else(|| GraphError::Json("subgrafo invalido".into()))?,
                    ),
                };
                let mut node = GraphNode::new(id, kind, x, y, subgraph).with_title(title);
                // Additive flags: legacy v1 JSON without them decodes as false.
                node.bypass = value
                    .get("bypass")
                    .and_then(JsonValue::as_bool)
                    .unwrap_or(false);
                node.muted = value
                    .get("muted")
                    .and_then(JsonValue::as_bool)
                    .unwrap_or(false);
                node.solo = value
                    .get("solo")
                    .and_then(JsonValue::as_bool)
                    .unwrap_or(false);
                // Additive params: absent in legacy v1 JSON means empty.
                if let Some(JsonValue::Array(values)) = value.get("params") {
                    for param in values {
                        let key = param
                            .get("key")
                            .and_then(JsonValue::as_str)
                            .ok_or_else(|| GraphError::Json("param de nodo sin key".into()))?;
                        if key.is_empty() || key.len() > MAX_PARAM_KEY_LEN {
                            return Err(GraphError::Json("param de nodo clave invalida".into()));
                        }
                        let param_value =
                            param.get("value").and_then(JsonValue::as_str).unwrap_or("");
                        if param_value.len() > MAX_PARAM_VALUE_LEN {
                            return Err(GraphError::Json("param de nodo valor invalido".into()));
                        }
                        node.set_param(key, param_value);
                    }
                }
                nodes.push(node);
            }
        }

        let mut edges = Vec::new();
        if let Some(JsonValue::Array(values)) = root.get("edges") {
            for value in values {
                let from_node = value
                    .get("from")
                    .and_then(json_u64)
                    .ok_or_else(|| GraphError::Json("cable sin origen".into()))?;
                let from_port = value
                    .get("from_port")
                    .and_then(json_u64)
                    .and_then(|port| u8::try_from(port).ok())
                    .ok_or_else(|| GraphError::Json("cable sin from_port".into()))?;
                let to_node = value
                    .get("to")
                    .and_then(json_u64)
                    .ok_or_else(|| GraphError::Json("cable sin destino".into()))?;
                let to_port = value
                    .get("to_port")
                    .and_then(json_u64)
                    .and_then(|port| u8::try_from(port).ok())
                    .ok_or_else(|| GraphError::Json("cable sin to_port".into()))?;
                let kind = match value.get("kind").and_then(JsonValue::as_str) {
                    None | Some("forward") | Some("FLUJO") => EdgeKind::Forward,
                    Some("feedback") | Some("RETROALIMENTACION") => EdgeKind::Feedback,
                    Some(other) => return Err(GraphError::Json(format!("kind de cable {other}"))),
                };
                edges.push(GraphEdge {
                    from_node,
                    from_port,
                    to_node,
                    to_port,
                    kind,
                });
            }
        }

        let graph = Self {
            schema_version,
            subgraphs,
            nodes,
            edges,
        };
        graph.validate_topology(require_complete)?;
        Ok(graph)
    }
}

#[derive(Debug)]
struct NodeSlot {
    id: u64,
    bypassed: bool,
    muted: bool,
    solo: bool,
    availability: NodeAvailability,
    active: bool,
    evals: AtomicU64,
    cache_hits: AtomicU64,
    cache_misses: AtomicU64,
    last_seq: AtomicU64,
    last_eval_ns: AtomicU64,
    total_eval_ns: AtomicU64,
    max_eval_ns: AtomicU64,
    queue_full: AtomicU64,
    awaiting_keyframe: AtomicU64,
    sink_failed: AtomicU64,
    output_closed: AtomicU64,
    synthetic_blocked: AtomicU64,
}

/// Lock-free per-node execution tracker for a compiled [`BranchPlan`].
///
/// The runner answers "should this node be evaluated for frame `seq`?" using
/// the last-frame cache semantics required by the live engine: a node is
/// evaluated at most once per frame sequence, bypassed/muted/inactive nodes
/// are never evaluated, and repeated requests in the same frame count as cache
/// hits. It never allocates in the hot path and only uses relaxed atomics.
// TODO(opt-hw): the last-frame cache is modeled as counters here; the real
// engine should back it with a shared-memory/DMA-BUF frame slot per node so a
// fan-out branch (16:9 + 9:16) reads the same surface zero-copy instead of
// cloning the frame per consumer.
#[derive(Debug)]
pub struct GraphRunner {
    slots: Vec<NodeSlot>,
    branches: Vec<BranchMetrics>,
    seq: AtomicU64,
    thumbnails: Mutex<BTreeMap<u64, NodeThumbnail>>,
}

impl GraphRunner {
    /// Builds a runner from a compiled plan. Nodes missing from the plan are
    /// ignored by `should_evaluate`/`note_evaluated` (no panic on stale ids).
    pub fn new(plan: &BranchPlan) -> Self {
        Self::build(plan, None)
    }

    /// Builds a runner for a hot-swapped plan, carrying the per-node counters
    /// and the frame sequence from `previous` for every node id that survives
    /// the swap. New node ids start at zero; the swap never resets metrics of
    /// the recording branch nor the A/V sequence.
    // TODO(opt-hw): the swap copies atomics/slots into a fresh Vec; the live
    // engine should reuse the slot storage in place or publish the plan with
    // RCU/ArcSwap so workers read it without a writer lock and without
    // cloning Vec/BTreeMap on every flag toggle.
    pub fn new_carrying(plan: &BranchPlan, previous: &GraphRunner) -> Self {
        Self::build(plan, Some(previous))
    }

    fn build(plan: &BranchPlan, previous: Option<&GraphRunner>) -> Self {
        let mut ids: BTreeSet<u64> = BTreeSet::new();
        for branch in &plan.branches {
            for step in &branch.steps {
                ids.insert(step.node);
            }
        }
        for entry in &plan.inactive {
            ids.insert(entry.node);
        }
        for id in &plan.solo_nodes {
            ids.insert(*id);
        }
        for id in &plan.active_order {
            ids.insert(*id);
        }
        let active_set: BTreeSet<u64> = plan.active_order.iter().copied().collect();
        let bypassed_set: BTreeSet<u64> = plan
            .branches
            .iter()
            .flat_map(|branch| branch.steps.iter())
            .filter(|step| step.bypassed)
            .map(|step| step.node)
            .collect();
        let muted_set: BTreeSet<u64> = plan
            .inactive
            .iter()
            .filter(|entry| matches!(entry.reason, DegradeReason::Muted(_)))
            .map(|entry| entry.node)
            .collect();
        let availability_map: BTreeMap<u64, NodeAvailability> = plan
            .branches
            .iter()
            .flat_map(|branch| branch.steps.iter())
            .map(|step| (step.node, step.availability))
            .chain(
                plan.inactive
                    .iter()
                    .map(|entry| (entry.node, entry.availability)),
            )
            .collect();
        let solo_set: BTreeSet<u64> = plan.solo_nodes.iter().copied().collect();

        let slots: Vec<NodeSlot> = ids
            .into_iter()
            .map(|id| {
                let archived = previous.and_then(|runner| runner.slot(id));
                let carried = |field: fn(&NodeSlot) -> &AtomicU64| -> AtomicU64 {
                    match archived {
                        Some(slot) => AtomicU64::new(field(slot).load(Ordering::Relaxed)),
                        None => AtomicU64::new(0),
                    }
                };
                let last_seq = match archived {
                    Some(slot) => slot.last_seq.load(Ordering::Relaxed),
                    None => u64::MAX,
                };
                NodeSlot {
                    id,
                    bypassed: bypassed_set.contains(&id),
                    muted: muted_set.contains(&id),
                    solo: solo_set.contains(&id),
                    availability: availability_map
                        .get(&id)
                        .copied()
                        .unwrap_or(NodeAvailability::Unavailable),
                    active: active_set.contains(&id),
                    evals: carried(|slot| &slot.evals),
                    cache_hits: carried(|slot| &slot.cache_hits),
                    cache_misses: carried(|slot| &slot.cache_misses),
                    last_seq: AtomicU64::new(last_seq),
                    last_eval_ns: carried(|slot| &slot.last_eval_ns),
                    total_eval_ns: carried(|slot| &slot.total_eval_ns),
                    max_eval_ns: carried(|slot| &slot.max_eval_ns),
                    queue_full: carried(|slot| &slot.queue_full),
                    awaiting_keyframe: carried(|slot| &slot.awaiting_keyframe),
                    sink_failed: carried(|slot| &slot.sink_failed),
                    output_closed: carried(|slot| &slot.output_closed),
                    synthetic_blocked: carried(|slot| &slot.synthetic_blocked),
                }
            })
            .collect();

        let branches = plan
            .branches
            .iter()
            .map(|branch| BranchMetrics {
                node: branch.source_node,
                active: branch.active,
                drop_policy: branch.drop_policy,
                reason: branch.reason,
            })
            .collect();

        let seq = previous
            .map(|runner| runner.seq.load(Ordering::Relaxed))
            .unwrap_or(0);
        // Surviving nodes keep their last thumbnail across a hot-swap so the
        // UI does not flash stale bitmaps for nodes that stayed in the plan.
        let mut carried_thumbnails = BTreeMap::new();
        if let Some(previous) = previous {
            let guard = previous.lock_thumbnails();
            for (node, thumbnail) in guard.iter() {
                if ids_contains(&slots, *node) {
                    carried_thumbnails.insert(*node, thumbnail.clone());
                }
            }
        }
        Self {
            slots,
            branches,
            seq: AtomicU64::new(seq),
            thumbnails: Mutex::new(carried_thumbnails),
        }
    }

    fn lock_thumbnails(&self) -> MutexGuard<'_, BTreeMap<u64, NodeThumbnail>> {
        self.thumbnails
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn slot(&self, node: u64) -> Option<&NodeSlot> {
        self.slots
            .binary_search_by_key(&node, |slot| slot.id)
            .ok()
            .map(|index| &self.slots[index])
    }

    /// Starts a new frame/segment sequence; resets the per-frame cache view.
    pub fn begin_frame(&self, seq: u64) {
        self.seq.store(seq, Ordering::Relaxed);
    }

    pub fn current_seq(&self) -> u64 {
        self.seq.load(Ordering::Relaxed)
    }

    pub fn is_node_active(&self, node: u64) -> bool {
        self.slot(node).is_some_and(|slot| slot.active)
    }

    /// True when the node must be evaluated for `seq`. Inactive, bypassed and
    /// muted nodes never evaluate; a node already evaluated for the same `seq`
    /// is a cache hit and returns false.
    pub fn should_evaluate(&self, node: u64, seq: u64) -> bool {
        let Some(slot) = self.slot(node) else {
            return false;
        };
        if !slot.active || slot.bypassed || slot.muted {
            return false;
        }
        if slot.last_seq.load(Ordering::Relaxed) == seq {
            slot.cache_hits.fetch_add(1, Ordering::Relaxed);
            false
        } else {
            slot.cache_misses.fetch_add(1, Ordering::Relaxed);
            true
        }
    }

    /// Records that `node` finished evaluating a frame in `elapsed_ns`, making
    /// its last-frame cache valid for the current sequence.
    pub fn note_evaluated(&self, node: u64, elapsed_ns: u64) {
        let Some(slot) = self.slot(node) else {
            return;
        };
        let seq = self.seq.load(Ordering::Relaxed);
        slot.last_seq.store(seq, Ordering::Relaxed);
        slot.evals.fetch_add(1, Ordering::Relaxed);
        slot.last_eval_ns.store(elapsed_ns, Ordering::Relaxed);
        slot.total_eval_ns.fetch_add(elapsed_ns, Ordering::Relaxed);
        slot.max_eval_ns.fetch_max(elapsed_ns, Ordering::Relaxed);
    }

    /// Attributes a dropped packet to an output node (e.g. DropOldest queue
    /// eviction or keyframe resync).
    pub fn note_drop(&self, output_node: u64, kind: DropKind) {
        let Some(slot) = self.slot(output_node) else {
            return;
        };
        let counter = match kind {
            DropKind::QueueFull => &slot.queue_full,
            DropKind::AwaitingKeyframe => &slot.awaiting_keyframe,
            DropKind::SinkFailed => &slot.sink_failed,
            DropKind::OutputClosed => &slot.output_closed,
            DropKind::SyntheticBlocked => &slot.synthetic_blocked,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    /// Stores the latest thumbnail for `node`. Returns `false` (without
    /// replacing anything) when the node is not part of the plan or when the
    /// thumbnail is older than the cached one, so out-of-order publishes from
    /// concurrent branches never regress the UI preview.
    // TODO(opt-hw): thumbnails are a derived 12x10 bitmap cloned under a
    // BTreeMap mutex. The live engine should write them into a per-node fixed
    // slot with a seqlock (double-buffer, no allocation, no lock) and let the
    // UI read a consistent snapshot per redraw.
    pub fn record_thumbnail(&self, node: u64, thumbnail: NodeThumbnail) -> bool {
        if self.slot(node).is_none() {
            return false;
        }
        if thumbnail.width == 0
            || thumbnail.height == 0
            || thumbnail.width > THUMBNAIL_WIDTH
            || thumbnail.height > THUMBNAIL_HEIGHT
            || thumbnail.pixels.len() != (thumbnail.width as usize) * (thumbnail.height as usize)
        {
            return false;
        }
        let mut guard = self.lock_thumbnails();
        if let Some(existing) = guard.get(&node) {
            if thumbnail.seq < existing.seq {
                return false;
            }
        } else if guard.len() >= MAX_THUMBNAILS {
            return false;
        }
        guard.insert(node, thumbnail);
        true
    }

    /// Cached thumbnail for `node`, if any frame was published yet.
    pub fn thumbnail(&self, node: u64) -> Option<NodeThumbnail> {
        self.lock_thumbnails().get(&node).cloned()
    }

    /// Cached thumbnails in ascending node id order.
    pub fn thumbnails(&self) -> Vec<(u64, NodeThumbnail)> {
        self.lock_thumbnails()
            .iter()
            .map(|(node, thumbnail)| (*node, thumbnail.clone()))
            .collect()
    }

    /// Snapshot of per-node and per-branch metrics.
    pub fn metrics(&self) -> GraphMetrics {
        let current = self.seq.load(Ordering::Relaxed);
        let nodes = self
            .slots
            .iter()
            .map(|slot| {
                let evals = slot.evals.load(Ordering::Relaxed);
                let last_seq = slot.last_seq.load(Ordering::Relaxed);
                let cache_state = if slot.muted {
                    CacheState::Muted
                } else if slot.bypassed {
                    CacheState::Bypassed
                } else if last_seq == current && evals > 0 {
                    CacheState::Valid
                } else if evals > 0 {
                    CacheState::Stale
                } else {
                    CacheState::Empty
                };
                NodeMetrics {
                    node: slot.id,
                    evals,
                    cache_hits: slot.cache_hits.load(Ordering::Relaxed),
                    cache_misses: slot.cache_misses.load(Ordering::Relaxed),
                    bypassed: slot.bypassed,
                    muted: slot.muted,
                    solo: slot.solo,
                    last_eval_ns: slot.last_eval_ns.load(Ordering::Relaxed),
                    total_eval_ns: slot.total_eval_ns.load(Ordering::Relaxed),
                    max_eval_ns: slot.max_eval_ns.load(Ordering::Relaxed),
                    drop_counters: NodeDropCounters {
                        queue_full: slot.queue_full.load(Ordering::Relaxed),
                        awaiting_keyframe: slot.awaiting_keyframe.load(Ordering::Relaxed),
                        sink_failed: slot.sink_failed.load(Ordering::Relaxed),
                        output_closed: slot.output_closed.load(Ordering::Relaxed),
                        synthetic_blocked: slot.synthetic_blocked.load(Ordering::Relaxed),
                    },
                    cache_state,
                    availability: slot.availability,
                }
            })
            .collect();
        GraphMetrics {
            nodes,
            branches: self.branches.clone(),
            compiled_at_seq: current,
        }
    }
}

fn ids_contains(slots: &[NodeSlot], node: u64) -> bool {
    slots.binary_search_by_key(&node, |slot| slot.id).is_ok()
}

fn payload_key(payload: PortPayload) -> &'static str {
    match payload {
        PortPayload::VideoFrame(VideoLayout::Rgba8) => "video:rgba8",
        PortPayload::VideoFrame(VideoLayout::Bgra8) => "video:bgra8",
        PortPayload::VideoFrame(VideoLayout::Bgrx8) => "video:bgrx8",
        PortPayload::VideoFrame(VideoLayout::Rgbx8) => "video:rgbx8",
        PortPayload::VideoFrame(VideoLayout::Nv12) => "video:nv12",
        PortPayload::VideoFrame(VideoLayout::Yuv420p) => "video:yuv420p",
        PortPayload::VideoFrame(VideoLayout::P010) => "video:p010",
        PortPayload::AudioPcm(PcmLayout::S16Le) => "audio:s16le",
        PortPayload::AudioPcm(PcmLayout::F32Le) => "audio:f32le",
        PortPayload::AudioPcm(PcmLayout::MixBus) => "audio:mixbus",
        PortPayload::WidgetOverlay => "widget:overlay",
        PortPayload::ControlSignal => "control:signal",
    }
}

fn parse_payload_key(key: &str) -> Option<PortPayload> {
    Some(match key {
        "video:rgba8" => PortPayload::VideoFrame(VideoLayout::Rgba8),
        "video:bgra8" => PortPayload::VideoFrame(VideoLayout::Bgra8),
        "video:bgrx8" => PortPayload::VideoFrame(VideoLayout::Bgrx8),
        "video:rgbx8" => PortPayload::VideoFrame(VideoLayout::Rgbx8),
        "video:nv12" => PortPayload::VideoFrame(VideoLayout::Nv12),
        "video:yuv420p" => PortPayload::VideoFrame(VideoLayout::Yuv420p),
        "video:p010" => PortPayload::VideoFrame(VideoLayout::P010),
        "audio:s16le" => PortPayload::AudioPcm(PcmLayout::S16Le),
        "audio:f32le" => PortPayload::AudioPcm(PcmLayout::F32Le),
        "audio:mixbus" => PortPayload::AudioPcm(PcmLayout::MixBus),
        "widget:overlay" => PortPayload::WidgetOverlay,
        "control:signal" => PortPayload::ControlSignal,
        _ => return None,
    })
}

fn parse_codec_label(label: &str) -> Option<PortCodec> {
    Some(match label {
        "ANY" => PortCodec::Any,
        "H264" => PortCodec::Video(VideoCodec::H264),
        "H265" => PortCodec::Video(VideoCodec::H265),
        "AV1" => PortCodec::Video(VideoCodec::Av1),
        "VP9" => PortCodec::Video(VideoCodec::Vp9),
        "RGBA" => PortCodec::Video(VideoCodec::RawRgba),
        "AAC" => PortCodec::Audio(AudioCodec::AacLc),
        "OPUS" => PortCodec::Audio(AudioCodec::Opus),
        "FLAC" => PortCodec::Audio(AudioCodec::Flac),
        "PCM" => PortCodec::Audio(AudioCodec::PcmS16Le),
        _ => return None,
    })
}

fn fallback_key(fallback: PortFallback) -> &'static str {
    match fallback {
        PortFallback::Silence => "silence",
        PortFallback::BlackFrame => "black-frame",
        PortFallback::EmptyOverlay => "empty-overlay",
        PortFallback::IgnoreControl => "ignore-control",
    }
}

fn parse_fallback_key(key: &str) -> Option<PortFallback> {
    Some(match key {
        "silence" => PortFallback::Silence,
        "black-frame" => PortFallback::BlackFrame,
        "empty-overlay" => PortFallback::EmptyOverlay,
        "ignore-control" => PortFallback::IgnoreControl,
        _ => return None,
    })
}

/// Canonical keys for the static port names used by node kinds; unknown
/// external names collapse to the generic `"port"` key so `PortSpec` stays
/// `Copy` with `&'static` fields.
fn port_name_key(name: &str) -> &'static str {
    match name {
        "video" => "video",
        "audio" => "audio",
        "widget" => "widget",
        "control" => "control",
        "mic" => "mic",
        "system" => "system",
        _ => "port",
    }
}

fn json_u64(value: &JsonValue) -> Option<u64> {
    let number = value.as_f64()?;
    if !number.is_finite()
        || number < 0.0
        || number.fract() != 0.0
        || number > 9_007_199_254_740_992.0
    {
        return None;
    }
    Some(number as u64)
}

fn json_i32(value: &JsonValue) -> Option<i32> {
    let number = value.as_f64()?;
    if !number.is_finite() || number.fract() != 0.0 {
        return None;
    }
    if number < f64::from(i32::MIN) || number > f64::from(i32::MAX) {
        return None;
    }
    Some(number as i32)
}

fn json_coord(value: Option<&JsonValue>, max: i32) -> Result<i32, GraphError> {
    match value {
        None => Ok(0),
        Some(raw) => {
            let coord = json_i32(raw)
                .ok_or_else(|| GraphError::Json("coordenada invalida".into()))?;
            if coord < 0 || coord > max {
                return Err(GraphError::Json("coordenada fuera de rango".into()));
            }
            Ok(coord)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_is_valid_and_contains_capture_filter_and_outputs() {
        let graph = Graph::preset_local_mkv_1min();
        let plan = graph.validate().unwrap();
        assert_eq!(plan.order.len(), graph.nodes.len());
        assert!(graph
            .nodes
            .iter()
            .any(|node| node.kind == NodeKind::Capture(CaptureNodeKind::WaylandPortal)));
        assert!(graph
            .nodes
            .iter()
            .any(|node| node.kind == NodeKind::Filter(FilterKind::ColorDitherNoise)));
        assert!(graph
            .nodes
            .iter()
            .any(|node| node.kind == NodeKind::Output(OutputNodeKind::Mkv)));
        assert!(graph
            .nodes
            .iter()
            .any(|node| node.kind == NodeKind::Output(OutputNodeKind::TikTok)));
        assert!(graph
            .subgraphs
            .iter()
            .any(|subgraph| subgraph.canvas == Some(1)));
        assert!(graph
            .subgraphs
            .iter()
            .any(|subgraph| subgraph.canvas == Some(2)));
        // Fan-out: the filter feeds both the MKV and the 9:16 vertical output.
        assert!(graph.edge_exists(3, 0, 4, 0));
        assert!(graph.edge_exists(3, 0, 6, 0));
        let order = &plan.order;
        let position = |id: u64| order.iter().position(|node| *node == id).unwrap();
        assert!(position(1) < position(3));
        assert!(position(3) < position(4));
        assert!(position(2) < position(6));
    }

    #[test]
    fn cycles_incompatible_ports_and_occupied_inputs_are_rejected() {
        let mut graph = Graph::new();
        let video = graph
            .add_node(
                NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
                0,
                0,
                None,
            )
            .unwrap();
        let audio = graph
            .add_node(NodeKind::Capture(CaptureNodeKind::AlsaAudio), 0, 40, None)
            .unwrap();
        let first = graph
            .add_node(NodeKind::Filter(FilterKind::ColorDitherNoise), 120, 0, None)
            .unwrap();
        let second = graph
            .add_node(NodeKind::Filter(FilterKind::ColorDitherNoise), 240, 0, None)
            .unwrap();
        let output = graph
            .add_node(NodeKind::Output(OutputNodeKind::Mkv), 360, 0, None)
            .unwrap();

        // Out-of-range port and type mismatch are rejected.
        assert_eq!(
            graph.connect(video, 3, first, 0),
            Err(GraphError::PortOutOfRange {
                node: video,
                port: 3
            })
        );
        assert_eq!(
            graph.connect(audio, 0, first, 0),
            Err(GraphError::IncompatiblePorts {
                from: audio,
                to: first
            })
        );
        assert_eq!(
            graph.connect(first, 0, first, 0),
            Err(GraphError::SelfLoop(first))
        );

        graph.connect(video, 0, first, 0).unwrap();
        graph.connect(first, 0, second, 0).unwrap();
        // Duplicate edge and occupied input.
        assert_eq!(
            graph.connect(video, 0, first, 0),
            Err(GraphError::DuplicateEdge)
        );
        assert_eq!(
            graph.connect(second, 0, first, 0),
            Err(GraphError::InputOccupied {
                node: first,
                port: 0
            })
        );
        // Closing the loop second -> first would create a cycle, but the input
        // is already occupied, so occupancy is reported first.
        assert_eq!(
            graph.connect(second, 0, first, 0),
            Err(GraphError::InputOccupied {
                node: first,
                port: 0
            })
        );
        graph.connect(second, 0, output, 0).unwrap();
        // A clean two-node ring is rejected as a cycle.
        let mut ring = Graph::new();
        let x = ring
            .add_node(NodeKind::Filter(FilterKind::ColorDitherNoise), 0, 0, None)
            .unwrap();
        let y = ring
            .add_node(NodeKind::Filter(FilterKind::ColorDitherNoise), 0, 0, None)
            .unwrap();
        ring.connect(x, 0, y, 0).unwrap();
        assert_eq!(ring.connect(y, 0, x, 0), Err(GraphError::Cycle));
        assert_eq!(
            ring.validate().unwrap_err(),
            GraphError::MissingRequiredInput { node: x, port: 0 }
        );
        assert_eq!(
            ring.validate().unwrap_err(),
            GraphError::MissingRequiredInput { node: x, port: 0 }
        );
    }

    #[test]
    fn audio_mix_requires_mic_and_accepts_optional_system_input() {
        let mut graph = Graph::new();
        let mic = graph
            .add_node(NodeKind::Capture(CaptureNodeKind::AlsaAudio), 0, 0, None)
            .unwrap();
        let mix = graph
            .add_node(NodeKind::Filter(FilterKind::AudioMix), 120, 0, None)
            .unwrap();
        let video = graph
            .add_node(
                NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
                0,
                40,
                None,
            )
            .unwrap();
        let output = graph
            .add_node(NodeKind::Output(OutputNodeKind::Mkv), 240, 0, None)
            .unwrap();
        graph.connect(mic, 0, mix, 1).unwrap();
        graph.connect(video, 0, output, 0).unwrap();
        graph.connect(mix, 0, output, 1).unwrap();
        assert_eq!(
            graph.validate().unwrap_err(),
            GraphError::MissingRequiredInput { node: mix, port: 0 }
        );
        graph.connect(mic, 0, mix, 0).unwrap();
        assert!(graph.validate().is_ok());
    }

    #[test]
    fn draft_json_accepts_unwired_inputs_but_rejects_cycles() {
        let mut draft = Graph::new();
        let a = draft
            .add_node(NodeKind::Filter(FilterKind::Lut), 0, 0, None)
            .unwrap();
        let b = draft
            .add_node(NodeKind::Filter(FilterKind::ChromaKey), 120, 0, None)
            .unwrap();
        draft.connect(a, 0, b, 0).unwrap();
        let json = draft.to_json().unwrap();
        assert_eq!(Graph::from_draft_json(&json).unwrap(), draft);
        assert!(matches!(
            Graph::from_json(&json),
            Err(GraphError::MissingRequiredInput { .. })
        ));
        draft.edges.push(GraphEdge::forward(b, 0, a, 0));
        assert!(matches!(
            Graph::from_draft_json(&draft.to_json().unwrap()),
            Err(GraphError::Cycle)
        ));
        assert!(Graph::from_draft_json(
            r#"{"schema_version":1,"subgraphs":[],"nodes":[],"edges":null}"#
        )
        .is_err());
    }

    #[test]
    fn json_round_trip_is_deterministic_and_rejects_bad_input() {
        let graph = Graph::preset_local_mkv_1min();
        let first = graph.to_json().unwrap();
        let second = graph.to_json().unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with("{\"schema_version\":1,"), "{first}");
        let decoded = Graph::from_json(&first).unwrap();
        assert_eq!(decoded, graph);
        assert_eq!(decoded.to_json().unwrap(), first);

        assert!(matches!(
            Graph::from_json("not json"),
            Err(GraphError::Json(_))
        ));
        assert_eq!(
            Graph::from_json("{\"schema_version\":99,\"nodes\":[],\"edges\":[]}"),
            Err(GraphError::SchemaVersion(99))
        );
        let bad_kind = "{\"schema_version\":1,\"nodes\":[{\"id\":1,\"type\":\"output\",\"kind\":\"nope\"}],\"edges\":[]}";
        assert!(matches!(
            Graph::from_json(bad_kind),
            Err(GraphError::Json(_))
        ));
    }

    #[test]
    fn subgraph_collapse_does_not_change_the_topological_plan() {
        let mut graph = Graph::preset_local_mkv_1min();
        let before = graph.validate().unwrap();
        assert!(graph.toggle_subgraph(2).unwrap());
        assert!(graph.subgraph(2).unwrap().collapsed);
        let after = graph.validate().unwrap();
        assert_eq!(before.order, after.order);
        assert!(!graph.toggle_subgraph(2).unwrap());
        assert_eq!(
            graph.toggle_subgraph(77),
            Err(GraphError::UnknownSubgraph(77))
        );
    }

    #[test]
    fn availability_reflects_transport_and_platform_contracts() {
        assert_eq!(
            node_availability(NodeKind::Output(OutputNodeKind::Mkv)),
            NodeAvailability::Live
        );
        assert_eq!(
            node_availability(NodeKind::Output(OutputNodeKind::Fmp4)),
            NodeAvailability::Live
        );
        assert_eq!(
            node_availability(NodeKind::Output(OutputNodeKind::Rtmp)),
            NodeAvailability::Live
        );
        assert_eq!(
            node_availability(NodeKind::Output(OutputNodeKind::Srt)),
            NodeAvailability::Contract
        );
        assert_eq!(
            node_availability(NodeKind::Output(OutputNodeKind::Whip)),
            NodeAvailability::Contract
        );
        assert_eq!(
            node_availability(NodeKind::Output(OutputNodeKind::TikTok)),
            NodeAvailability::Contract
        );
        assert_eq!(
            node_availability(NodeKind::Output(OutputNodeKind::Twitch)),
            NodeAvailability::Live
        );
        assert_eq!(
            node_availability(NodeKind::Output(OutputNodeKind::Rtmps)),
            if cfg!(target_os = "linux") {
                NodeAvailability::Live
            } else {
                NodeAvailability::Unavailable
            }
        );
        assert_eq!(
            node_availability(NodeKind::Capture(CaptureNodeKind::SyntheticVideo)),
            NodeAvailability::Live
        );
        assert_eq!(
            node_availability(NodeKind::Filter(FilterKind::ColorDitherNoise)),
            NodeAvailability::Live
        );
        assert_eq!(
            node_availability(NodeKind::Widget(WidgetNodeKind::Chat)),
            NodeAvailability::Live
        );
        assert_eq!(NodeAvailability::Live.label_es(), "EN VIVO");
        assert_eq!(NodeAvailability::Contract.label_es(), "CONTRATO");
        assert_eq!(NodeAvailability::Unavailable.label_es(), "NO DISP.");
    }

    #[test]
    fn move_node_clamps_remove_node_drops_edges_and_ports_are_stable() {
        let mut graph = Graph::new();
        let capture = graph
            .add_node(
                NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
                10,
                10,
                None,
            )
            .unwrap();
        let filter = graph
            .add_node(NodeKind::Filter(FilterKind::ColorDitherNoise), 20, 20, None)
            .unwrap();
        graph.connect(capture, 0, filter, 0).unwrap();
        graph.move_node(filter, 99_999, -50).unwrap();
        let node = graph.node(filter).unwrap();
        assert_eq!((node.x, node.y), (GRAPH_MAX_X, 0));
        // Port geometry stays inside the node box.
        let (ox, oy) = node.output_port_xy(0).unwrap();
        assert!(ox >= node.x && ox < node.x + NODE_WIDTH);
        assert!(oy >= node.y && oy < node.y + NODE_HEIGHT);
        let (ix, iy) = node.input_port_xy(0).unwrap();
        assert!(ix >= node.x && ix < node.x + NODE_WIDTH);
        assert!(iy >= node.y && iy < node.y + NODE_HEIGHT);
        assert!(node.input_port_xy(5).is_none());

        assert!(graph.disconnect(capture, 0, filter, 0));
        assert!(!graph.disconnect(capture, 0, filter, 0));
        graph.connect(capture, 0, filter, 0).unwrap();
        graph.remove_node(capture).unwrap();
        assert!(graph.edges.is_empty());
        assert_eq!(
            graph.remove_node(capture),
            Err(GraphError::UnknownNode(capture))
        );
        assert_eq!(
            graph.add_node(
                NodeKind::Filter(FilterKind::ColorDitherNoise),
                0,
                0,
                Some(9)
            ),
            Err(GraphError::UnknownSubgraph(9))
        );
        assert_eq!(
            graph.move_node(1234, 0, 0),
            Err(GraphError::UnknownNode(1234))
        );
    }

    #[test]
    fn duplicate_ids_and_unknown_references_fail_validation() {
        let mut graph = Graph::preset_local_mkv_1min();
        graph.nodes.push(GraphNode::new(
            1,
            NodeKind::Output(OutputNodeKind::Mkv),
            0,
            0,
            None,
        ));
        assert_eq!(graph.validate(), Err(GraphError::DuplicateNode(1)));

        let mut graph = Graph::preset_local_mkv_1min();
        graph.subgraphs.push(Subgraph::new(1, "dup", None));
        assert_eq!(graph.validate(), Err(GraphError::DuplicateSubgraph(1)));

        let mut graph = Graph::preset_local_mkv_1min();
        graph.edges.push(GraphEdge::forward(99, 0, 4, 0));
        assert_eq!(graph.validate(), Err(GraphError::UnknownNode(99)));

        let mut graph = Graph::preset_local_mkv_1min();
        graph.schema_version = 7;
        assert_eq!(graph.validate(), Err(GraphError::SchemaVersion(7)));
    }

    #[test]
    fn audio_codec_specific_ports_only_match_compatible_codecs() {
        assert!(PortCodec::Any.compatible(PortCodec::Video(VideoCodec::H264)));
        assert!(PortCodec::Audio(AudioCodec::AacLc).compatible(PortCodec::Any));
        assert!(!PortCodec::Audio(AudioCodec::Opus).compatible(PortCodec::Audio(AudioCodec::AacLc)));
        assert!(!PortCodec::Video(VideoCodec::H264).compatible(PortCodec::Audio(AudioCodec::Opus)));
        assert_eq!(PortCodec::Audio(AudioCodec::Opus).label_es(), "OPUS");
        assert_eq!(PortKind::ALL.len(), 4);
        assert_eq!(PortKind::Video.slot(), 0);
        assert_eq!(PortKind::Control.slot(), 3);
    }

    #[test]
    fn declared_conversions_gate_typed_payloads_and_reject_undeclared_ones() {
        let rgba = PortPayload::VideoFrame(VideoLayout::Rgba8);
        let bgra = PortPayload::VideoFrame(VideoLayout::Bgra8);
        let nv12 = PortPayload::VideoFrame(VideoLayout::Nv12);
        let yuv = PortPayload::VideoFrame(VideoLayout::Yuv420p);
        let pcm = PortPayload::AudioPcm(PcmLayout::S16Le);
        let mix = PortPayload::AudioPcm(PcmLayout::MixBus);

        assert_eq!(declared_conversion(rgba, rgba), Some(Conversion::Identity));
        assert_eq!(
            declared_conversion(bgra, nv12),
            Some(Conversion::BgraToNv12)
        );
        assert_eq!(
            declared_conversion(rgba, nv12),
            Some(Conversion::RgbaToNv12)
        );
        assert_eq!(
            declared_conversion(rgba, bgra),
            Some(Conversion::RgbaToBgra)
        );
        assert_eq!(
            declared_conversion(pcm, mix),
            Some(Conversion::Pcm16ToMixBus)
        );
        assert_eq!(
            declared_conversion(mix, pcm),
            Some(Conversion::MixBusToPcm16)
        );
        // Same kind, but the layout conversion is not declared.
        assert_eq!(declared_conversion(yuv, rgba), None);
        assert_eq!(declared_conversion(nv12, bgra), None);
        // Different kinds are never convertible.
        assert_eq!(declared_conversion(rgba, pcm), None);
        assert_eq!(Conversion::BgraToNv12.cost_class(), 2);
        assert!(Conversion::BgraToNv12
            .media_path_es()
            .contains("liucast-video"));
        assert_eq!(Conversion::Identity.cost_class(), 0);

        // New packed/opaque and 10-bit layouts follow the same gate.
        let bgrx = PortPayload::VideoFrame(VideoLayout::Bgrx8);
        let rgbx = PortPayload::VideoFrame(VideoLayout::Rgbx8);
        let p010 = PortPayload::VideoFrame(VideoLayout::P010);
        assert_eq!(
            declared_conversion(bgrx, bgra),
            Some(Conversion::BgrxToBgra)
        );
        assert_eq!(
            declared_conversion(rgbx, rgba),
            Some(Conversion::RgbxToRgba)
        );
        assert_eq!(
            declared_conversion(rgba, p010),
            Some(Conversion::RgbaToP010)
        );
        assert_eq!(
            declared_conversion(bgra, p010),
            Some(Conversion::BgraToP010)
        );
        assert_eq!(
            declared_conversion(bgrx, p010),
            Some(Conversion::BgrxToP010)
        );
        assert_eq!(
            declared_conversion(rgbx, p010),
            Some(Conversion::RgbxToP010)
        );
        assert_eq!(
            declared_conversion(p010, nv12),
            Some(Conversion::P010ToNv12)
        );
        // P010 -> NV12 is declared one way only; NV12 -> P010 is not.
        assert_eq!(declared_conversion(nv12, p010), None);
        assert!(VideoLayout::P010.is_10bit());
        assert!(VideoLayout::Bgrx8.has_padding_byte());
        assert!(VideoLayout::Rgba8.is_4byte());
        assert!(!VideoLayout::Nv12.is_4byte());
        assert_eq!(VideoLayout::Bgrx8.label_es(), "BGRX8");
        assert_eq!(VideoLayout::Rgbx8.label_es(), "RGBX8");
        assert_eq!(VideoLayout::P010.label_es(), "P010");

        // Undeclared layout conversion is rejected deterministically by the
        // single compatibility gate used by connect and validate.
        let yuv_out = PortSpec::new("video", yuv, PortCodec::Any, false, None);
        let rgba_in = PortSpec::new("video", rgba, PortCodec::Any, true, None);
        assert_eq!(
            resolve_conversion(&yuv_out, &rgba_in),
            Err(PortCompatError::UndeclaredConversion {
                from: yuv,
                to: rgba
            })
        );
        assert_eq!(
            resolve_conversion(&rgba_in, &yuv_out),
            Err(PortCompatError::UndeclaredConversion {
                from: rgba,
                to: yuv
            })
        );

        // End-to-end through connect/validate: synthetic RGBA -> Bgra filter
        // uses the declared swizzle, and the mixed audio path uses the
        // declared PCM->MixBus bus conversion.
        let mut graph = Graph::new();
        let synthetic = graph
            .add_node(
                NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
                0,
                0,
                None,
            )
            .unwrap();
        let filter = graph
            .add_node(NodeKind::Filter(FilterKind::ColorDitherNoise), 120, 0, None)
            .unwrap();
        graph.connect(synthetic, 0, filter, 0).unwrap();
        assert!(graph.validate().is_ok());

        let mut bad = Graph::new();
        let output = bad
            .add_node(NodeKind::Output(OutputNodeKind::Mkv), 0, 0, None)
            .unwrap();
        let audio = bad
            .add_node(NodeKind::Capture(CaptureNodeKind::AlsaAudio), 0, 40, None)
            .unwrap();
        let video = bad
            .add_node(
                NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
                0,
                80,
                None,
            )
            .unwrap();
        let video2 = bad
            .add_node(
                NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
                0,
                120,
                None,
            )
            .unwrap();
        bad.connect(video, 0, output, 0).unwrap();
        bad.connect(audio, 0, output, 1).unwrap();
        assert!(bad.validate().is_ok());
        // Audio into a widget/overlay input is rejected by kind, and the port
        // stays stable after the failed attempt.
        assert_eq!(
            bad.connect(audio, 0, output, 2),
            Err(GraphError::IncompatiblePorts {
                from: audio,
                to: output
            })
        );
        assert_eq!(
            bad.connect(video2, 0, output, 0),
            Err(GraphError::InputOccupied {
                node: output,
                port: 0
            })
        );
        assert!(bad.validate().is_ok());
    }

    #[test]
    fn feedback_cycles_must_be_declared_and_carry_control_signals() {
        let mut graph = Graph::new();
        let first = graph
            .add_node(NodeKind::Filter(FilterKind::ColorDitherNoise), 0, 0, None)
            .unwrap();
        let second = graph
            .add_node(NodeKind::Filter(FilterKind::ColorDitherNoise), 120, 0, None)
            .unwrap();
        let widget = graph
            .add_node(NodeKind::Widget(WidgetNodeKind::Chat), 240, 0, None)
            .unwrap();
        let video = graph
            .add_node(
                NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
                0,
                40,
                None,
            )
            .unwrap();
        let alert = graph
            .add_node(NodeKind::Widget(WidgetNodeKind::Alert), 360, 0, None)
            .unwrap();
        graph.connect(video, 0, first, 0).unwrap();
        graph.connect(first, 0, second, 0).unwrap();
        // A feedback wire carrying video instead of a control signal is
        // rejected even though it is declared.
        assert_eq!(
            graph.connect_feedback(second, 0, first, 0),
            Err(GraphError::FeedbackNotControl {
                from: second,
                from_port: 0
            })
        );
        // A widget control wire is a plain forward edge; closing the loop with
        // another forward edge is rejected as a cycle.
        graph.connect(widget, 1, alert, 0).unwrap();
        assert_eq!(graph.connect(alert, 1, widget, 0), Err(GraphError::Cycle));
        let before = graph.validate().unwrap().order;
        // The same loop declared as feedback is accepted; feedback edges are
        // delayed one tick and never reorder the forward plan.
        graph.connect_feedback(alert, 1, widget, 0).unwrap();
        let after = graph.validate().unwrap();
        assert_eq!(after.order, before);
        assert!(after.is_fully_active());
        assert_eq!(graph.reaches(widget, alert), Ok(true));
        assert_eq!(graph.reaches(alert, widget), Ok(false));
        assert_eq!(
            graph.reaches(widget, u64::MAX),
            Err(GraphError::UnknownNode(u64::MAX))
        );
        let planned = graph.plan_with_availability(nominal_availability).unwrap();
        assert!(planned.is_active(widget) && planned.is_active(alert));
        // Feedback survives the deterministic JSON round-trip.
        let json = graph.to_json().unwrap();
        let decoded = Graph::from_json(&json).unwrap();
        assert_eq!(decoded.to_json().unwrap(), json);
        assert!(decoded.edges.iter().any(|edge| edge.is_feedback()
            && edge.from_node == alert
            && edge.from_port == 1
            && edge.to_node == widget
            && edge.to_port == 0));
    }

    #[test]
    fn compound_subgraph_publishes_boundary_ports_and_params() {
        let mut graph = Graph::preset_local_mkv_1min();
        let vertical = graph.subgraph(2).unwrap();
        assert_eq!(vertical.title, "CANAL 9:16");
        assert!(vertical.is_compound());
        assert_eq!(vertical.inputs.len(), 2);
        assert_eq!(
            vertical.inputs[0].payload,
            PortPayload::VideoFrame(VideoLayout::Bgra8)
        );
        assert_eq!(
            vertical.inputs[1].payload,
            PortPayload::AudioPcm(PcmLayout::S16Le)
        );
        assert!(vertical
            .params
            .iter()
            .any(|param| param.key == "bitrate_kbps" && param.value == "6000"));
        assert!(!graph.subgraph(1).unwrap().is_compound());

        // Published params are editable and survive JSON round-trip.
        graph.set_subgraph_param(2, "bitrate_kbps", "8000").unwrap();
        graph.set_subgraph_param(2, "fps", "60").unwrap();
        let json = graph.to_json().unwrap();
        let decoded = Graph::from_json(&json).unwrap();
        assert_eq!(decoded, graph);
        let vertical = decoded.subgraph(2).unwrap();
        assert!(vertical
            .params
            .iter()
            .any(|param| param.key == "bitrate_kbps" && param.value == "8000"));
        assert!(vertical
            .params
            .iter()
            .any(|param| param.key == "fps" && param.value == "60"));

        // Old v1 JSON without the additive fields still decodes.
        let legacy = "{\"schema_version\":1,\"subgraphs\":[{\"id\":1,\"title\":\"S\",\"canvas\":null,\"collapsed\":false}],\"nodes\":[],\"edges\":[]}";
        let decoded = Graph::from_json(legacy).unwrap();
        assert!(!decoded.subgraph(1).unwrap().is_compound());
    }

    #[test]
    fn plan_degrades_contract_and_unavailable_nodes_without_invalidating() {
        let graph = Graph::preset_local_mkv_1min();
        // Strict validation still holds every node.
        let strict = graph.validate().unwrap();
        assert_eq!(strict.order.len(), 6);
        assert!(strict.is_fully_active());

        // Nominal host (deterministic oracle): TikTok is Contract, so it
        // degrades out while the MKV recording path stays active.
        let planned = graph.plan_with_availability(nominal_availability).unwrap();
        assert!(planned.is_active(4), "local MKV must stay active");
        assert!(planned.is_active(1) && planned.is_active(3));
        assert!(!planned.is_active(6), "TikTok (Contract) must degrade");
        let inactive = planned
            .inactive
            .iter()
            .find(|node| node.node == 6)
            .expect("TikTok inactive entry");
        assert_eq!(
            inactive.reason,
            DegradeReason::NodeAvailability(NodeAvailability::Contract)
        );

        // Injected oracle: make every node Unavailable except the 16:9 path.
        let degraded = graph
            .plan_with_availability(|kind| match kind {
                NodeKind::Output(OutputNodeKind::Mkv)
                | NodeKind::Capture(CaptureNodeKind::WaylandPortal)
                | NodeKind::Capture(CaptureNodeKind::AlsaAudio)
                | NodeKind::Filter(FilterKind::ColorDitherNoise)
                | NodeKind::Widget(WidgetNodeKind::Text) => NodeAvailability::Live,
                _ => NodeAvailability::Unavailable,
            })
            .unwrap();
        assert_eq!(degraded.order.len(), 5);
        assert_eq!(degraded.inactive.len(), 1);
        assert_eq!(degraded.inactive[0].node, 6);

        // Degrade a capture source: downstream nodes with required inputs
        // cascade to inactive with SourceInactive.
        let cascaded = graph
            .plan_with_availability(|kind| match kind {
                NodeKind::Capture(CaptureNodeKind::WaylandPortal) => NodeAvailability::Unavailable,
                _ => NodeAvailability::Live,
            })
            .unwrap();
        assert!(!cascaded.is_active(3), "filter depends on the screen;");
        assert!(!cascaded.is_active(4), "MKV depends on filter + mic");
        assert!(cascaded.is_active(2), "mic source is still active");
        let filter = cascaded
            .inactive
            .iter()
            .find(|node| node.node == 3)
            .unwrap();
        assert_eq!(filter.reason, DegradeReason::SourceInactive(1));

        // Port statuses: node 4 has video/audio connected with explicit
        // conversions, widget/control connected identity.
        let statuses = graph
            .port_statuses_with_availability(4, nominal_availability)
            .unwrap();
        assert!(matches!(
            statuses[0],
            PortStatus::Connected {
                from: 3,
                from_port: 0,
                conversion: Conversion::BgraToNv12
            }
        ));
        assert!(matches!(
            statuses[1],
            PortStatus::Connected {
                from: 2,
                from_port: 0,
                conversion: Conversion::Pcm16ToMixBus
            }
        ));
        assert!(matches!(
            statuses[2],
            PortStatus::Connected {
                from: 5,
                from_port: 0,
                conversion: Conversion::Identity
            }
        ));

        // Disconnected optional inputs resolve through their fallback.
        let mut partial = Graph::new();
        let mic = partial
            .add_node(NodeKind::Capture(CaptureNodeKind::AlsaAudio), 0, 0, None)
            .unwrap();
        let mix = partial
            .add_node(NodeKind::Filter(FilterKind::AudioMix), 120, 0, None)
            .unwrap();
        partial.connect(mic, 0, mix, 0).unwrap();
        let statuses = partial
            .port_statuses_with_availability(mix, nominal_availability)
            .unwrap();
        assert!(matches!(statuses[0], PortStatus::Connected { .. }));
        assert_eq!(statuses[1], PortStatus::Fallback(PortFallback::Silence));
    }
    #[test]
    fn branch_plan_batches_more_than_thirty_two_terminal_nodes() {
        let mut graph = Graph::new();
        for id in (1..=35).rev() {
            graph.nodes.push(GraphNode::new(
                id,
                NodeKind::Capture(CaptureNodeKind::WaylandPortal),
                0,
                0,
                None,
            ));
        }
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        assert_eq!(plan.branches.len(), 35);
        for (index, branch) in plan.branches.iter().enumerate() {
            assert_eq!(branch.output_node, Some(index as u64 + 1));
            assert_eq!(branch.steps.len(), 1);
            assert_eq!(Some(branch.steps[0].node), branch.output_node);
        }
    }

    #[test]
    fn branch_plan_has_one_branch_per_output_and_keeps_drop_policies() {
        let graph = Graph::preset_local_mkv_1min();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        assert_eq!(plan.branches.len(), 2, "MKV 16:9 and TikTok 9:16");
        let mkv = plan
            .branches
            .iter()
            .find(|branch| branch.output_node == Some(4))
            .expect("MKV branch");
        assert!(mkv.active);
        assert_eq!(mkv.drop_policy, BranchDropPolicy::NeverDrop);
        let steps: Vec<u64> = mkv.steps.iter().map(|step| step.node).collect();
        // Ancestors of node 4 in topological order: 1,2,3,5,4.
        assert_eq!(steps, vec![1, 2, 3, 5, 4]);
        assert!(mkv.steps.iter().all(|step| !step.bypassed));
        let tiktok = plan
            .branches
            .iter()
            .find(|branch| branch.output_node == Some(6))
            .expect("TikTok branch");
        assert!(tiktok.active);
        assert_eq!(
            tiktok.drop_policy,
            BranchDropPolicy::DropOldestResyncKeyframe
        );
        assert_eq!(plan.active_order, vec![1, 2, 3, 5, 4, 6]);
        assert!(plan.inactive.is_empty());
        assert_eq!(
            drop_policy_for_node(OutputNodeKind::Mkv),
            BranchDropPolicy::NeverDrop
        );
        assert_eq!(
            drop_policy_for_node(OutputNodeKind::Fmp4),
            BranchDropPolicy::NeverDrop
        );
        for kind in [
            OutputNodeKind::Twitch,
            OutputNodeKind::YouTube,
            OutputNodeKind::TikTok,
            OutputNodeKind::Rtmp,
            OutputNodeKind::Rtmps,
            OutputNodeKind::Srt,
            OutputNodeKind::Whip,
        ] {
            assert_eq!(
                drop_policy_for_node(kind),
                BranchDropPolicy::DropOldestResyncKeyframe
            );
        }

        // Nominal host: TikTok stays Contract and only its branch degrades.
        let real = graph
            .compile_with_availability(nominal_availability)
            .unwrap();
        let mkv = real
            .branches
            .iter()
            .find(|branch| branch.output_node == Some(4))
            .unwrap();
        assert!(mkv.active);
        let tiktok = real
            .branches
            .iter()
            .find(|branch| branch.output_node == Some(6))
            .unwrap();
        assert!(!tiktok.active);
        assert_eq!(
            tiktok.reason,
            Some(DegradeReason::NodeAvailability(NodeAvailability::Contract))
        );
    }

    #[test]
    fn bypass_skips_filter_and_solves_upstream_wires_with_declared_conversion() {
        let mut graph = Graph::preset_local_mkv_1min();
        graph.set_node_bypass(3, true).unwrap();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let mkv = plan
            .branches
            .iter()
            .find(|branch| branch.output_node == Some(4))
            .unwrap();
        assert!(mkv.active);
        let filter = mkv
            .steps
            .iter()
            .find(|step| step.node == 3)
            .expect("filter step kept for reporting");
        assert!(filter.bypassed);
        // MKV video input (port 0): bypassed filter forwards screen 1:0 to the
        // MKV's NV12 port via Bgra->Nv12 (the explicit declared conversion).
        let step4 = mkv.steps.iter().find(|step| step.node == 4).unwrap();
        assert_eq!(step4.inputs[0].from, Some((1, 0)));
        assert_eq!(step4.inputs[0].conversion, Conversion::BgraToNv12);
        // TikTok branch also resolves through the bypassed filter.
        let tiktok = plan
            .branches
            .iter()
            .find(|branch| branch.output_node == Some(6))
            .unwrap();
        let step6 = tiktok.steps.iter().find(|step| step.node == 6).unwrap();
        assert_eq!(step6.inputs[0].from, Some((1, 0)));
        assert_eq!(step6.inputs[0].conversion, Conversion::BgraToNv12);
        assert!(tiktok.active);
        // The bypassed filter is never on the evaluation order.
        assert!(!plan.active_order.contains(&3));
        assert!(plan.active_order.contains(&4));
        assert!(plan.active_order.contains(&6));
        // Bypass does not degrade anything.
        assert!(plan.inactive.is_empty());
    }

    #[test]
    fn studio_degradation_keeps_first_blocked_port_and_matches_offline_path() {
        use DagDependency::{BrokenBypass, Producer};
        use DagEffectiveness::{Active, Blocked, Muted, OutsideSolo, Transparent, Unavailable};
        let node = |flags: u8, required| DagAvailability {
            muted: flags & 1 != 0,
            outside_solo: flags & 2 != 0,
            bypassed: flags & 4 != 0,
            unavailable: flags & 8 != 0,
            required,
        };
        let nodes = [
            node(15, vec![]),
            node(14, vec![]),
            node(12, vec![]),
            node(8, vec![]),
            node(0, vec![Producer(6)]),
            node(0, vec![Producer(2), BrokenBypass(2)]),
            node(0, vec![]),
            node(0, vec![Producer(6), BrokenBypass(2), Producer(0)]),
            node(0, vec![Producer(7)]),
        ];
        let expected = [
            Muted,
            OutsideSolo,
            Transparent,
            Unavailable,
            Blocked(Producer(6)),
            Blocked(Producer(2)),
            Active,
            Blocked(BrokenBypass(2)),
            Blocked(Producer(7)),
        ];
        assert_eq!(fallback_degradation(&nodes), expected);
        match liucast_blood::dag_degradation(&nodes) {
            Ok(states) => assert_eq!(states, expected),
            Err(liucast_blood::DagOrderError::Runtime(liucast_blood::BloodError::Unavailable(
                _,
            ))) => {}
            Err(error) => panic!("Blood degradation failed: {error:?}"),
        }
    }

    #[test]
    fn mute_and_solo_leave_unrelated_recording_lanes_running() {
        // Mute the TikTok output: MKV keeps recording.
        let mut graph = Graph::preset_local_mkv_1min();
        graph.set_node_muted(6, true).unwrap();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        assert!(plan.active_order.contains(&4));
        assert!(!plan.active_order.contains(&6));
        let muted = plan
            .inactive
            .iter()
            .find(|entry| entry.node == 6)
            .expect("muted node listed");
        assert_eq!(muted.reason, DegradeReason::Muted(6));
        assert_eq!(DegradeReason::Muted(6).label_es(), "SILENCIADO");
        let tiktok_branch = plan
            .branches
            .iter()
            .find(|branch| branch.output_node == Some(6))
            .unwrap();
        assert!(!tiktok_branch.active);

        // Mute a capture source: required-input descendants leave the plan.
        let mut graph = Graph::preset_local_mkv_1min();
        graph.set_node_muted(1, true).unwrap();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        assert!(!plan.active_order.contains(&1));
        assert!(!plan.active_order.contains(&3));
        assert!(!plan.active_order.contains(&4));
        assert!(plan.active_order.contains(&2));
        let filter = plan.inactive.iter().find(|entry| entry.node == 3).unwrap();
        assert_eq!(filter.reason, DegradeReason::SourceInactive(1));
        // Optional-input victims (widget feeds MKV input 2 optional) do not
        // cascade; here the widget is unrelated to the screen so it stays.
        assert!(plan.active_order.contains(&5));

        // Solo the MKV output: only its ancestors (1,2,3,5,4) stay.
        let mut graph = Graph::preset_local_mkv_1min();
        graph.set_node_solo(4, true).unwrap();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        assert_eq!(plan.active_order, vec![1, 2, 3, 5, 4]);
        assert_eq!(plan.solo_nodes, vec![4]);
        let tiktok = plan.inactive.iter().find(|entry| entry.node == 6).unwrap();
        assert_eq!(tiktok.reason, DegradeReason::NotSolo(6));
        assert_eq!(DegradeReason::NotSolo(6).label_es(), "FUERA DE SOLO");
        // Setting solo on another node clears the previous one.
        graph.set_node_solo(6, true).unwrap();
        assert!(!graph.node(4).unwrap().solo);
        assert!(graph.node(6).unwrap().solo);
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        assert!(plan.active_order.contains(&6));
        assert!(!plan.active_order.contains(&4));
        // Clearing solo restores the full graph.
        graph.set_node_solo(6, false).unwrap();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        assert_eq!(plan.active_order, vec![1, 2, 3, 5, 4, 6]);
        assert_eq!(
            graph.toggle_node_muted(99),
            Err(GraphError::UnknownNode(99))
        );
        assert_eq!(
            graph.toggle_node_bypass(99),
            Err(GraphError::UnknownNode(99))
        );
        assert_eq!(graph.toggle_node_solo(99), Err(GraphError::UnknownNode(99)));
    }

    #[test]
    fn bypassed_widget_lets_optional_consumer_fall_back_and_required_degrades() {
        // Widget 5 feeds MKV inputs 2/widget (fallback EmptyOverlay) and
        // 3/control (fallback IgnoreControl). Bypassing the widget resolves
        // both to fallback without degrading MKV.
        let mut graph = Graph::preset_local_mkv_1min();
        graph.set_node_bypass(5, true).unwrap();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        assert!(plan.active_order.contains(&4));
        let step4 = plan
            .branches
            .iter()
            .find(|branch| branch.output_node == Some(4))
            .unwrap()
            .steps
            .iter()
            .find(|step| step.node == 4)
            .unwrap();
        assert_eq!(step4.inputs[2].from, None);
        assert_eq!(step4.inputs[2].fallback, Some(PortFallback::EmptyOverlay));
        assert_eq!(step4.inputs[3].from, None);
        assert_eq!(step4.inputs[3].fallback, Some(PortFallback::IgnoreControl));
        // A bypassed filter forwards the upstream producer to its consumer.
        let mut bare = Graph::new();
        let capture = bare
            .add_node(
                NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
                0,
                0,
                None,
            )
            .unwrap();
        let filter = bare
            .add_node(NodeKind::Filter(FilterKind::ColorDitherNoise), 120, 0, None)
            .unwrap();
        let audio = bare
            .add_node(NodeKind::Capture(CaptureNodeKind::AlsaAudio), 0, 40, None)
            .unwrap();
        let output = bare
            .add_node(NodeKind::Output(OutputNodeKind::Mkv), 240, 0, None)
            .unwrap();
        bare.connect(capture, 0, filter, 0).unwrap();
        bare.connect(filter, 0, output, 0).unwrap();
        bare.connect(audio, 0, output, 1).unwrap();
        bare.set_node_bypass(filter, true).unwrap();
        let plan = bare
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let mkv = plan
            .branches
            .iter()
            .find(|branch| branch.output_node == Some(output))
            .unwrap();
        assert!(mkv.active);
        let out_step = mkv.steps.iter().find(|step| step.node == output).unwrap();
        // Synthetic RGBA source forwards directly into NV12 via Rgba->Nv12.
        assert_eq!(out_step.inputs[0].from, Some((capture, 0)));
        assert_eq!(out_step.inputs[0].conversion, Conversion::RgbaToNv12);
        bare.set_node_muted(capture, true).unwrap();
        let plan = bare
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let blocked = plan
            .inactive
            .iter()
            .find(|entry| entry.node == output)
            .unwrap();
        assert_eq!(blocked.reason, DegradeReason::SourceInactive(capture));
        assert!(!plan.inactive.iter().any(|entry| entry.node == filter));
        // A bypassed node that is itself a source keeps evaluating its output.
        let mut src_bypass = Graph::preset_local_mkv_1min();
        src_bypass.set_node_bypass(1, true).unwrap();
        let plan = src_bypass
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        assert!(plan.active_order.contains(&1));
        assert!(plan.active_order.contains(&3));
    }

    #[test]
    fn graph_runner_caches_last_frame_per_sequence_and_records_metrics() {
        let graph = Graph::preset_local_mkv_1min();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let runner = GraphRunner::new(&plan);
        runner.begin_frame(1);
        assert_eq!(runner.current_seq(), 1);
        // Node 3 (filter) is active: evaluates once per sequence.
        assert!(runner.should_evaluate(3, 1));
        runner.note_evaluated(3, 250);
        assert!(!runner.should_evaluate(3, 1), "same seq is a cache hit");
        // Next frame re-evaluates.
        runner.begin_frame(2);
        assert!(runner.should_evaluate(3, 2));
        runner.note_evaluated(3, 750);
        // A second consumer in the same frame hits the cache.
        assert!(!runner.should_evaluate(3, 2));
        // Mute the TikTok output and rebuild; the runner never evaluates it.
        let mut muted = Graph::preset_local_mkv_1min();
        muted.set_node_muted(6, true).unwrap();
        let muted_plan = muted
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let runner2 = GraphRunner::new(&muted_plan);
        runner2.begin_frame(1);
        assert!(!runner2.is_node_active(6));
        assert!(!runner2.should_evaluate(6, 1));
        assert!(runner2.should_evaluate(4, 1));
        assert!(runner2.is_node_active(4));
        // Unknown ids are ignored, never a panic.
        assert!(!runner2.should_evaluate(999, 1));
        runner2.note_evaluated(999, 10);
        runner2.note_drop(999, DropKind::QueueFull);
        // Drop counters by reason.
        runner2.note_drop(4, DropKind::QueueFull);
        runner2.note_drop(4, DropKind::QueueFull);
        runner2.note_drop(4, DropKind::AwaitingKeyframe);
        let metrics = runner2.metrics();
        assert_eq!(metrics.compiled_at_seq, 1);
        let node4 = metrics.nodes.iter().find(|node| node.node == 4).unwrap();
        assert_eq!(node4.drop_counters.queue_full, 2);
        assert_eq!(node4.drop_counters.awaiting_keyframe, 1);
        assert_eq!(node4.drop_counters.total(), 3);
        assert_eq!(node4.cache_state, CacheState::Empty);
        // Branch metrics mirror the plan.
        assert_eq!(metrics.branches.len(), 2);
        let branch6 = metrics
            .branches
            .iter()
            .find(|branch| branch.node == 6)
            .unwrap();
        assert!(!branch6.active);
        assert_eq!(branch6.reason, Some(DegradeReason::Muted(6)));

        // Original runner metrics: evals, cache hits/misses and cache state.
        let m = runner.metrics();
        let node3 = m.nodes.iter().find(|node| node.node == 3).unwrap();
        assert_eq!(node3.evals, 2);
        assert_eq!(node3.cache_hits, 2);
        assert_eq!(node3.cache_misses, 2);
        assert_eq!(node3.last_eval_ns, 750);
        assert_eq!(node3.total_eval_ns, 1000);
        assert_eq!(node3.max_eval_ns, 750);
        assert_eq!(node3.cache_state, CacheState::Valid, "stored for seq 2");
        runner.begin_frame(3);
        let node3 = runner
            .metrics()
            .nodes
            .into_iter()
            .find(|node| node.node == 3)
            .unwrap();
        assert_eq!(node3.cache_state, CacheState::Stale, "seq advanced to 3");
    }

    #[test]
    fn json_round_trip_preserves_bypass_mute_solo_flags_and_legacy_defaults() {
        let mut graph = Graph::preset_local_mkv_1min();
        graph.set_node_bypass(3, true).unwrap();
        graph.set_node_muted(6, true).unwrap();
        graph.set_node_solo(4, true).unwrap();
        let json = graph.to_json().unwrap();
        assert!(json.contains("\"bypass\":true"), "{json}");
        assert!(json.contains("\"muted\":true"), "{json}");
        assert!(json.contains("\"solo\":true"), "{json}");
        let decoded = Graph::from_json(&json).unwrap();
        assert_eq!(decoded, graph);
        assert!(decoded.node(3).unwrap().bypass);
        assert!(decoded.node(6).unwrap().muted);
        assert!(decoded.node(4).unwrap().solo);
        // Legacy JSON without flag fields decodes with flags off.
        let legacy = "{\"schema_version\":1,\"subgraphs\":[],\"nodes\":[{\"id\":1,\"type\":\"capture\",\"kind\":\"synthetic-video\",\"title\":\"S\",\"x\":0,\"y\":0,\"subgraph\":null}],\"edges\":[]}";
        let decoded = Graph::from_json(legacy).unwrap();
        let node = decoded.node(1).unwrap();
        assert!(!node.bypass && !node.muted && !node.solo);
    }

    #[test]
    fn presets_validate_and_compile_with_expected_lanes() {
        assert_eq!(PRESETS.len(), 3);
        assert_eq!(
            PRESETS,
            &["16:9-twitch", "dual-16x9-9x16", "local-mkv-1min"]
        );
        for name in PRESETS {
            let graph = Graph::preset(name).unwrap();
            graph.validate().unwrap();
            let plan = graph
                .compile_with_availability(|_| NodeAvailability::Live)
                .unwrap();
            let outputs = graph
                .nodes
                .iter()
                .filter(|node| node.kind.is_output())
                .count();
            assert_eq!(plan.branches.len(), outputs, "{name}");
            assert_eq!(
                plan.branches.iter().filter(|branch| branch.active).count(),
                outputs,
                "{name} must keep every output live with the Live oracle"
            );
        }

        let local = Graph::preset("local-mkv-1min").unwrap();
        assert_eq!(local.nodes.len(), 6);
        assert_eq!(
            local.node(4).unwrap().kind,
            NodeKind::Output(OutputNodeKind::Mkv)
        );
        assert_eq!(
            local.node(6).unwrap().kind,
            NodeKind::Output(OutputNodeKind::TikTok)
        );
        assert_eq!(local.subgraphs.len(), 2);

        let twitch = Graph::preset("16:9-twitch").unwrap();
        assert_eq!(twitch.nodes.len(), 5);
        assert_eq!(
            twitch.node(4).unwrap().kind,
            NodeKind::Output(OutputNodeKind::Twitch)
        );
        assert!(twitch
            .nodes
            .iter()
            .any(|node| node.kind == NodeKind::Widget(WidgetNodeKind::Chat)));
        let plan = twitch
            .compile_with_availability(nominal_availability)
            .unwrap();
        let branch = plan
            .branches
            .iter()
            .find(|branch| branch.output_node == Some(4))
            .expect("Twitch branch");
        // Nominal host: RTMP/Twitch is Live, so the 16:9 Twitch lane compiles in.
        assert!(branch.active);

        let dual = Graph::preset("dual-16x9-9x16").unwrap();
        assert_eq!(dual.nodes.len(), 6);
        assert_eq!(
            dual.node(4).unwrap().kind,
            NodeKind::Output(OutputNodeKind::Twitch)
        );
        assert_eq!(
            dual.node(6).unwrap().kind,
            NodeKind::Output(OutputNodeKind::TikTok)
        );
        assert_eq!(dual.subgraph(1).unwrap().canvas, Some(1));
        assert_eq!(dual.subgraph(2).unwrap().canvas, Some(2));
        assert!(dual.subgraph(2).unwrap().is_compound());
        let plan = dual
            .compile_with_availability(nominal_availability)
            .unwrap();
        let twitch_branch = plan
            .branches
            .iter()
            .find(|branch| branch.output_node == Some(4))
            .expect("Twitch 16:9 branch");
        assert!(twitch_branch.active);
        let tiktok_branch = plan
            .branches
            .iter()
            .find(|branch| branch.output_node == Some(6))
            .expect("TikTok 9:16 branch");
        // TikTok stays Contract: never a fake live lane.
        assert!(!tiktok_branch.active);

        assert_eq!(
            Graph::preset("nope"),
            Err(GraphError::UnknownPreset("nope".into()))
        );
        assert!(Graph::preset("nope")
            .unwrap_err()
            .to_string()
            .contains("preset nope"));
    }

    #[test]
    fn lcg_round_trip_is_deterministic_and_migrates_legacy_json() {
        let graph = Graph::preset_local_mkv_1min();
        let archive = graph.to_lcg().unwrap();
        assert!(archive.starts_with("LIUCAST-GRAPH 2\n"), "{archive}");
        assert!(archive.ends_with('\n'));
        assert_eq!(archive, graph.to_lcg().unwrap());
        let decoded = Graph::from_lcg(&archive).unwrap();
        assert_eq!(decoded, graph);

        // Canonical output is independent of node/edge insertion order.
        let mut shuffled = graph.clone();
        shuffled.nodes.reverse();
        shuffled.edges.reverse();
        assert_eq!(shuffled.to_lcg().unwrap(), archive);

        // Unknown archive version is rejected deterministically.
        assert_eq!(
            Graph::from_lcg("LIUCAST-GRAPH 99\n{}"),
            Err(GraphError::SchemaVersion(99))
        );
        // Malformed header version and header without body fail as JSON errors.
        assert!(matches!(
            Graph::from_lcg("LIUCAST-GRAPH abc\n{}"),
            Err(GraphError::Json(_))
        ));
        assert!(matches!(
            Graph::from_lcg("LIUCAST-GRAPH 2"),
            Err(GraphError::Json(_))
        ));

        // Legacy JSON v1 without the .lcg header migrates transparently.
        let legacy_json = graph.to_json().unwrap();
        assert!(legacy_json.starts_with("{\"schema_version\":1,"));
        let migrated = Graph::from_lcg(&legacy_json).unwrap();
        assert_eq!(migrated, graph);
        assert_eq!(migrated.to_lcg().unwrap(), archive);

        // A structurally invalid graph serializes but never loads back.
        let mut broken = Graph::new();
        broken
            .add_node(NodeKind::Output(OutputNodeKind::Twitch), 0, 0, None)
            .unwrap();
        let broken_archive = broken.to_lcg().unwrap();
        assert_eq!(
            Graph::from_lcg(&broken_archive),
            Err(GraphError::MissingRequiredInput { node: 1, port: 0 })
        );
    }

    #[test]
    fn graph_runner_new_carrying_preserves_metrics_by_node_id_and_sequence() {
        let graph = Graph::preset_local_mkv_1min();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let runner = GraphRunner::new(&plan);
        runner.begin_frame(7);
        assert!(runner.should_evaluate(3, 7));
        runner.note_evaluated(3, 500);
        assert!(!runner.should_evaluate(3, 7));
        runner.note_drop(4, DropKind::QueueFull);
        let before = runner.metrics();
        let node3_before = before.nodes.iter().find(|node| node.node == 3).unwrap();
        assert_eq!(node3_before.evals, 1);
        assert_eq!(node3_before.cache_hits, 1);
        assert_eq!(node3_before.cache_misses, 1);

        // Hot-swap: bypass the filter and add a new widget node.
        let mut edited = graph.clone();
        edited.set_node_bypass(3, true).unwrap();
        let camera = edited
            .add_node(NodeKind::Widget(WidgetNodeKind::Camera), 20, 160, None)
            .unwrap();
        assert_eq!(camera, 7);
        let plan2 = edited
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let carried = GraphRunner::new_carrying(&plan2, &runner);
        assert_eq!(carried.current_seq(), 7);
        let metrics = carried.metrics();
        let node3 = metrics.nodes.iter().find(|node| node.node == 3).unwrap();
        assert!(node3.bypassed);
        assert_eq!(node3.evals, 1);
        assert_eq!(node3.cache_hits, 1);
        assert_eq!(node3.last_eval_ns, 500);
        assert_eq!(node3.total_eval_ns, 500);
        assert_eq!(node3.max_eval_ns, 500);
        assert_eq!(node3.cache_state, CacheState::Bypassed);
        let node4 = metrics.nodes.iter().find(|node| node.node == 4).unwrap();
        assert_eq!(node4.drop_counters.queue_full, 1);
        // The new node id starts clean.
        let fresh = metrics.nodes.iter().find(|node| node.node == 7).unwrap();
        assert_eq!(fresh.evals, 0);
        assert_eq!(fresh.cache_state, CacheState::Empty);
        assert!(!carried.should_evaluate(3, 7));

        // The frame sequence keeps advancing after the swap.
        carried.begin_frame(8);
        assert_eq!(carried.current_seq(), 8);
        assert!(!carried.should_evaluate(3, 8));
        assert!(carried.should_evaluate(4, 8));
        carried.note_evaluated(4, 250);
        let node4 = carried
            .metrics()
            .nodes
            .into_iter()
            .find(|node| node.node == 4)
            .unwrap();
        assert_eq!(node4.evals, 1);
        assert_eq!(node4.cache_state, CacheState::Valid);
    }

    #[test]
    fn node_thumbnail_validates_dimensions_and_keeps_latest_seq_per_node() {
        let graph = Graph::preset_local_mkv_1min();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let runner = GraphRunner::new(&plan);
        assert!(runner.thumbnails().is_empty());
        assert!(runner.thumbnail(1).is_none());

        let first = NodeThumbnail::new(1, 12, 10, vec![0x0011_2233; 120]).unwrap();
        assert!(runner.record_thumbnail(1, first.clone()));
        assert_eq!(runner.thumbnail(1), Some(first.clone()));
        assert_eq!(runner.thumbnails().len(), 1);

        // Same sequence is idempotent for the cache (replaces with equal data).
        assert!(runner.record_thumbnail(1, first.clone()));
        // Stale sequence never regresses the cached thumbnail.
        let stale = NodeThumbnail::new(0, 12, 10, vec![0x00ff_0000; 120]).unwrap();
        assert!(!runner.record_thumbnail(1, stale));
        assert_eq!(runner.thumbnail(1), Some(first));

        // Newer sequence replaces the bitmap.
        let newer = NodeThumbnail::new(2, 12, 10, vec![0x0000_ff00; 120]).unwrap();
        assert!(runner.record_thumbnail(1, newer.clone()));
        assert_eq!(runner.thumbnail(1), Some(newer.clone()));
        assert_eq!(newer.pixel_at(11, 9), Some(0x0000_ff00));
        assert_eq!(newer.pixel_at(12, 0), None);

        // Unknown node ids and malformed thumbnails are ignored.
        assert!(!runner.record_thumbnail(999, NodeThumbnail::new(3, 12, 10, vec![0; 120]).unwrap()));
        assert!(NodeThumbnail::new(3, 0, 10, Vec::new()).is_none());
        assert!(NodeThumbnail::new(3, 12, 10, vec![0; 119]).is_none());
        assert!(NodeThumbnail::new(3, THUMBNAIL_WIDTH + 1, 10, vec![0; 130]).is_none());
        let bogus = NodeThumbnail {
            seq: 4,
            width: 12,
            height: 10,
            pixels: vec![0; 5],
        };
        assert!(!runner.record_thumbnail(1, bogus));
        assert_eq!(runner.thumbnail(1), Some(newer));
    }

    #[test]
    fn hot_swap_carries_thumbnails_only_for_surviving_nodes() {
        let graph = Graph::preset_local_mkv_1min();
        let plan = graph
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let runner = GraphRunner::new(&plan);
        let node3 = NodeThumbnail::new(5, 12, 10, vec![0x00aa_bbcc; 120]).unwrap();
        let node4 = NodeThumbnail::new(5, 12, 10, vec![0x0000_00ff; 120]).unwrap();
        assert!(runner.record_thumbnail(3, node3.clone()));
        assert!(runner.record_thumbnail(4, node4.clone()));

        // Hot-swap: bypass the filter (node 3 survives as bypassed) and drop
        // the filter->MKV connection so node 4 stays in the plan as inactive.
        let mut edited = graph.clone();
        edited.set_node_bypass(3, true).unwrap();
        let plan2 = edited
            .compile_with_availability(|_| NodeAvailability::Live)
            .unwrap();
        let carried = GraphRunner::new_carrying(&plan2, &runner);
        assert_eq!(carried.thumbnail(3), Some(node3));
        let metrics = carried.metrics();
        let survived: Vec<u64> = metrics.nodes.iter().map(|node| node.node).collect();
        for (node, _) in carried.thumbnails() {
            assert!(survived.contains(&node), "node {node} left the plan");
        }
        // The carried cache stays bounded by the surviving plan size.
        assert!(carried.thumbnails().len() <= survived.len());
    }

    #[test]
    fn node_params_round_trip_are_sorted_and_legacy_json_stays_unchanged() {
        let graph = Graph::preset_local_mkv_1min();
        // No params published: legacy shape (no node-level `params` field; the
        // single subgraph still publishes its own empty list).
        let legacy = graph.to_json().unwrap();
        assert!(!legacy.contains("\"solo\":false,\"params\""));
        assert_eq!(legacy.matches("\"params\"").count(), graph.subgraphs.len());
        let decoded = Graph::from_json(&legacy).unwrap();
        assert_eq!(decoded.to_json().unwrap(), legacy);
        assert!(decoded.node(4).unwrap().params.is_empty());

        let mut edited = graph.clone();
        edited.set_node_param(4, "bitrate_kbps", "6000").unwrap();
        edited.set_node_param(4, "codec", "h264").unwrap();
        edited.set_node_param(4, "crop_left", "4").unwrap();
        assert_eq!(edited.node_param(4, "codec"), Some("h264"));
        assert_eq!(edited.node_param(4, "bitrate_kbps"), Some("6000"));
        assert_eq!(edited.node_param(1, "codec"), None);
        // Upsert replaces instead of appending.
        edited.set_node_param(4, "codec", "hevc").unwrap();
        assert_eq!(edited.node(4).unwrap().params.len(), 3);
        assert_eq!(edited.node_param(4, "codec"), Some("hevc"));

        let text = edited.to_json().unwrap();
        let decoded = Graph::from_json(&text).unwrap();
        assert_eq!(decoded.to_json().unwrap(), text);
        assert_eq!(decoded.node_param(4, "codec"), Some("hevc"));
        assert_eq!(decoded.node_param(4, "crop_left"), Some("4"));
        // Deterministic order: keys sorted in the emitted JSON (look only at
        // node 4's block, the subgraph publishes its own params earlier).
        let node4 = &text[text.find("\"id\":4,").unwrap()..];
        let codec_at = node4.find("\"key\":\"codec\"").unwrap();
        let crop_at = node4.find("\"key\":\"crop_left\"").unwrap();
        let bitrate_at = node4.find("\"key\":\"bitrate_kbps\"").unwrap();
        assert!(bitrate_at < codec_at && codec_at < crop_at);
        // `.lcg` round-trip carries params too.
        let lcg = edited.to_lcg().unwrap();
        let from_lcg = Graph::from_lcg(&lcg).unwrap();
        assert_eq!(from_lcg.node_param(4, "codec"), Some("hevc"));
    }

    #[test]
    fn node_param_validation_rejects_unknown_nodes_and_bad_keys_without_mutating() {
        let mut graph = Graph::preset_local_mkv_1min();
        let before = graph.to_json().unwrap();
        assert_eq!(
            graph.set_node_param(99, "codec", "h264"),
            Err(GraphError::UnknownNode(99))
        );
        assert!(matches!(
            graph.set_node_param(4, "", "h264"),
            Err(GraphError::Json(_))
        ));
        let long_key = "k".repeat(MAX_PARAM_KEY_LEN + 1);
        assert!(matches!(
            graph.set_node_param(4, &long_key, "v"),
            Err(GraphError::Json(_))
        ));
        let long_value = "v".repeat(MAX_PARAM_VALUE_LEN + 1);
        assert!(matches!(
            graph.set_node_param(4, "codec", &long_value),
            Err(GraphError::Json(_))
        ));
        assert_eq!(graph.to_json().unwrap(), before);
        // remove_node_param drops only the requested key.
        graph.set_node_param(4, "codec", "h264").unwrap();
        assert_eq!(
            graph.remove_node_param(4, "codec").unwrap(),
            Some("h264".into())
        );
        assert_eq!(graph.node_param(4, "codec"), None);
        assert_eq!(
            graph.remove_node_param(99, "codec"),
            Err(GraphError::UnknownNode(99))
        );
    }

    #[test]
    fn from_json_rejects_malformed_node_params() {
        let graph = Graph::preset_local_mkv_1min();
        let text = graph.to_json().unwrap();
        let malformed = text.replace(
            "\"solo\":false",
            "\"solo\":false,\"params\":[{\"value\":\"h264\"}]",
        );
        assert!(matches!(
            Graph::from_json(&malformed),
            Err(GraphError::Json(_))
        ));
        let empty_key = text.replace(
            "\"solo\":false",
            "\"solo\":false,\"params\":[{\"key\":\"\",\"value\":\"x\"}]",
        );
        assert!(matches!(
            Graph::from_json(&empty_key),
            Err(GraphError::Json(_))
        ));
    }

    #[test]
    fn legacy_v1_json_without_node_params_decodes_as_empty() {
        let graph = Graph::preset_local_mkv_1min();
        let text = graph.to_json().unwrap();
        assert!(!text.contains("\"solo\":false,\"params\""));
        assert_eq!(text.matches("\"params\"").count(), graph.subgraphs.len());
        let decoded = Graph::from_json(&text).unwrap();
        for node in &decoded.nodes {
            assert!(node.params.is_empty());
        }
        assert_eq!(decoded.to_json().unwrap(), text);
    }

    #[test]
    fn from_json_rejects_out_of_range_node_coordinates() {
        let mut root = parse_json(&Graph::preset_local_mkv_1min().to_json().unwrap()).unwrap();
        if let JsonValue::Object(fields) = &mut root {
            if let Some((_, JsonValue::Array(nodes))) =
                fields.iter_mut().find(|(key, _)| key == "nodes")
            {
                if let JsonValue::Object(node) = &mut nodes[0] {
                    for (key, value) in node.iter_mut() {
                        if key == "x" {
                            *value = JsonValue::Number(1e20);
                        }
                    }
                }
            }
        }
        let text = to_json(&root).unwrap();
        let loaded = Graph::from_json(&text);
        assert!(
            loaded.is_err(),
            "out-of-range coordinates must be rejected, loaded x={:?}",
            loaded
                .ok()
                .and_then(|graph| graph.nodes.first().map(|node| node.x))
        );
    }

    #[test]
    fn lut_and_chroma_key_filters_round_trip_json_and_lcg() {
        // Filter kinds are exhaustive and stable in the wire format.
        assert_eq!(FilterKind::ALL.len(), 12);
        assert_eq!(FilterKind::LumaKey.name(), "luma-key");
        assert_eq!(FilterKind::Transform.label_es(), "TRANSFORMAR");
        assert_eq!(FilterKind::EncoderHevc.name(), "encoder-hevc");
        assert!(FilterKind::LumaKey.is_video());
        assert!(FilterKind::Gain.is_audio());
        assert_eq!(
            node_availability(NodeKind::Filter(FilterKind::EncoderHevc)),
            NodeAvailability::Contract
        );
        assert_eq!(
            nominal_availability(NodeKind::Filter(FilterKind::EncoderHevc)),
            NodeAvailability::Contract
        );
        assert_eq!(FilterKind::Lut.name(), "lut");
        assert_eq!(FilterKind::ChromaKey.name(), "chroma-key");
        assert_eq!(FilterKind::Lut.label_es(), "LUT");
        assert_eq!(FilterKind::ChromaKey.label_es(), "CHROMA KEY");
        assert_eq!(
            parse_node_kind("filter", "lut"),
            Some(NodeKind::Filter(FilterKind::Lut))
        );
        assert_eq!(
            parse_node_kind("filter", "chroma-key"),
            Some(NodeKind::Filter(FilterKind::ChromaKey))
        );
        assert_eq!(
            node_availability(NodeKind::Filter(FilterKind::Lut)),
            NodeAvailability::Live
        );
        assert_eq!(
            nominal_availability(NodeKind::Filter(FilterKind::ChromaKey)),
            NodeAvailability::Live
        );

        let mut graph = Graph::new();
        let synthetic = graph
            .add_node(
                NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
                0,
                0,
                None,
            )
            .unwrap();
        let lut = graph
            .add_node(NodeKind::Filter(FilterKind::Lut), 120, 0, None)
            .unwrap();
        let key = graph
            .add_node(NodeKind::Filter(FilterKind::ChromaKey), 240, 0, None)
            .unwrap();
        graph.connect(synthetic, 0, lut, 0).unwrap();
        graph.connect(lut, 0, key, 0).unwrap();
        graph.validate().unwrap();
        // Both filters keep the BGRA<->RGBA swizzle contract declared by the
        // graph: they expose the same typed ports as COLOR/TRAMA.
        assert_eq!(
            NodeKind::Filter(FilterKind::Lut).ports(),
            NodeKind::Filter(FilterKind::ColorDitherNoise).ports()
        );
        assert_eq!(
            NodeKind::Filter(FilterKind::ChromaKey).ports(),
            NodeKind::Filter(FilterKind::ColorDitherNoise).ports()
        );

        // Params survive JSON and `.lcg` without changing legacy shape.
        graph
            .set_node_param(lut, "lut_file", "studio.cube")
            .unwrap();
        graph.set_node_param(lut, "lut_intensity", "80").unwrap();
        graph.set_node_param(key, "key_color", "#00B140").unwrap();
        graph.set_node_param(key, "key_mask_view", "true").unwrap();
        let json = graph.to_json().unwrap();
        let from_json = Graph::from_json(&json).unwrap();
        assert_eq!(from_json.node_param(lut, "lut_file"), Some("studio.cube"));
        assert_eq!(from_json.node_param(lut, "lut_intensity"), Some("80"));
        assert_eq!(from_json.node_param(key, "key_color"), Some("#00B140"));
        assert_eq!(from_json.node_param(key, "key_mask_view"), Some("true"));
        assert_eq!(from_json.to_json().unwrap(), json);
        let lcg = graph.to_lcg().unwrap();
        let from_lcg = Graph::from_lcg(&lcg).unwrap();
        assert_eq!(from_lcg.node_param(key, "key_color"), Some("#00B140"));
        assert_eq!(
            from_lcg.node(key).map(|node| node.kind),
            Some(NodeKind::Filter(FilterKind::ChromaKey))
        );

        // Payload keys are stable for the new video layouts.
        for (payload, key) in [
            (PortPayload::VideoFrame(VideoLayout::Bgrx8), "video:bgrx8"),
            (PortPayload::VideoFrame(VideoLayout::Rgbx8), "video:rgbx8"),
            (PortPayload::VideoFrame(VideoLayout::P010), "video:p010"),
        ] {
            assert_eq!(payload_key(payload), key);
            assert_eq!(parse_payload_key(key), Some(payload));
        }
    }

    /// Freeze the conversion table, codec gate and identity rule before any
    /// Blood port of `declared_conversion` / `resolve_conversion`.
    #[test]
    fn conversion_table_and_codec_gate_are_frozen() {
        let payloads = [
            PortPayload::VideoFrame(VideoLayout::Rgba8),
            PortPayload::VideoFrame(VideoLayout::Bgra8),
            PortPayload::VideoFrame(VideoLayout::Bgrx8),
            PortPayload::VideoFrame(VideoLayout::Rgbx8),
            PortPayload::VideoFrame(VideoLayout::Nv12),
            PortPayload::VideoFrame(VideoLayout::Yuv420p),
            PortPayload::VideoFrame(VideoLayout::P010),
            PortPayload::AudioPcm(PcmLayout::S16Le),
            PortPayload::AudioPcm(PcmLayout::F32Le),
            PortPayload::AudioPcm(PcmLayout::MixBus),
            PortPayload::WidgetOverlay,
            PortPayload::ControlSignal,
        ];
        let mut declared = 0usize;
        for from in payloads {
            for to in payloads {
                match declared_conversion(from, to) {
                    Some(Conversion::Identity) => assert_eq!(from, to),
                    Some(_) => {
                        declared += 1;
                        assert_ne!(from, to);
                    }
                    None => assert_ne!(from, to),
                }
            }
        }
        assert_eq!(declared, DECLARED_CONVERSIONS.len());
        assert_eq!(DECLARED_CONVERSIONS.len(), 14);

        let bgra = PortSpec::new(
            "video",
            PortPayload::VideoFrame(VideoLayout::Bgra8),
            PortCodec::Any,
            true,
            None,
        );
        let nv12_h264 = PortSpec::new(
            "video",
            PortPayload::VideoFrame(VideoLayout::Nv12),
            PortCodec::Video(VideoCodec::H264),
            true,
            None,
        );
        let nv12_h265 = PortSpec::new(
            "video",
            PortPayload::VideoFrame(VideoLayout::Nv12),
            PortCodec::Video(VideoCodec::H265),
            true,
            None,
        );
        assert_eq!(
            resolve_conversion(&bgra, &nv12_h264),
            Ok(Conversion::BgraToNv12)
        );
        assert_eq!(
            resolve_conversion(&nv12_h264, &nv12_h265),
            Err(PortCompatError::Codec)
        );
        let audio = PortSpec::new(
            "audio",
            PortPayload::AudioPcm(PcmLayout::MixBus),
            PortCodec::Any,
            true,
            None,
        );
        assert!(matches!(
            resolve_conversion(&bgra, &audio),
            Err(PortCompatError::Kind { .. })
        ));
    }

    /// Freeze node-kind parsing, port signatures, availability and canvas
    /// geometry that Blood must reproduce exactly.
    #[test]
    fn node_catalog_ports_availability_and_geometry_are_frozen() {
        let kinds = [
            NodeKind::Capture(CaptureNodeKind::WaylandPortal),
            NodeKind::Capture(CaptureNodeKind::PipeWire),
            NodeKind::Capture(CaptureNodeKind::DrmKms),
            NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
            NodeKind::Capture(CaptureNodeKind::AlsaAudio),
            NodeKind::Filter(FilterKind::ColorDitherNoise),
            NodeKind::Filter(FilterKind::AudioMix),
            NodeKind::Filter(FilterKind::Lut),
            NodeKind::Filter(FilterKind::ChromaKey),
            NodeKind::Filter(FilterKind::LumaKey),
            NodeKind::Filter(FilterKind::Transform),
            NodeKind::Filter(FilterKind::Gain),
            NodeKind::Filter(FilterKind::NoiseGate),
            NodeKind::Filter(FilterKind::Limiter),
            NodeKind::Filter(FilterKind::EncoderH264),
            NodeKind::Filter(FilterKind::EncoderHevc),
            NodeKind::Filter(FilterKind::EncoderAac),
            NodeKind::Widget(WidgetNodeKind::Camera),
            NodeKind::Widget(WidgetNodeKind::Text),
            NodeKind::Widget(WidgetNodeKind::Image),
            NodeKind::Widget(WidgetNodeKind::Chat),
            NodeKind::Widget(WidgetNodeKind::Alert),
            NodeKind::Widget(WidgetNodeKind::Donation),
            NodeKind::Widget(WidgetNodeKind::Metrics),
            NodeKind::Widget(WidgetNodeKind::Stack),
            NodeKind::Widget(WidgetNodeKind::Effect),
            NodeKind::Output(OutputNodeKind::Mkv),
            NodeKind::Output(OutputNodeKind::Fmp4),
            NodeKind::Output(OutputNodeKind::Twitch),
            NodeKind::Output(OutputNodeKind::YouTube),
            NodeKind::Output(OutputNodeKind::TikTok),
            NodeKind::Output(OutputNodeKind::Rtmp),
            NodeKind::Output(OutputNodeKind::Rtmps),
            NodeKind::Output(OutputNodeKind::Srt),
            NodeKind::Output(OutputNodeKind::Whip),
        ];
        assert_eq!(kinds.len(), 35);
        for kind in kinds {
            assert_eq!(parse_node_kind(kind.type_name(), kind.name()), Some(kind));
            let (inputs, outputs) = kind.ports();
            assert!(inputs.len() <= 4);
            assert!(outputs.len() <= 2);
        }
        assert_eq!(parse_node_kind("filter", "unknown"), None);
        assert_eq!(parse_node_kind("widget", "lut"), None);

        assert_eq!(
            NodeKind::Capture(CaptureNodeKind::SyntheticVideo)
                .ports()
                .1[0]
                .payload,
            PortPayload::VideoFrame(VideoLayout::Rgba8)
        );
        assert_eq!(
            NodeKind::Capture(CaptureNodeKind::AlsaAudio).ports().1[0].payload,
            PortPayload::AudioPcm(PcmLayout::S16Le)
        );
        assert_eq!(
            NodeKind::Filter(FilterKind::AudioMix).ports().0[0].payload,
            PortPayload::AudioPcm(PcmLayout::MixBus)
        );
        assert!(NodeKind::Filter(FilterKind::AudioMix).ports().0[0].required);
        assert!(!NodeKind::Filter(FilterKind::AudioMix).ports().0[1].required);
        assert_eq!(NodeKind::Output(OutputNodeKind::Mkv).ports().0.len(), 4);
        assert!(GraphNode::new(1, NodeKind::Widget(WidgetNodeKind::Text), 0, 0, None).is_source());
        assert!(!NodeKind::Filter(FilterKind::Lut).ports().0.is_empty());
        assert!(!GraphNode::new(1, NodeKind::Filter(FilterKind::Lut), 0, 0, None).is_source());

        assert_eq!(
            nominal_availability(NodeKind::Output(OutputNodeKind::TikTok)),
            NodeAvailability::Contract
        );
        assert_eq!(
            nominal_availability(NodeKind::Output(OutputNodeKind::Srt)),
            NodeAvailability::Contract
        );
        assert_eq!(
            nominal_availability(NodeKind::Output(OutputNodeKind::Whip)),
            NodeAvailability::Contract
        );
        assert_eq!(
            nominal_availability(NodeKind::Output(OutputNodeKind::Rtmps)),
            if cfg!(target_os = "linux") {
                NodeAvailability::Live
            } else {
                NodeAvailability::Unavailable
            }
        );

        let node = GraphNode::new(
            1,
            NodeKind::Output(OutputNodeKind::Mkv),
            -12,
            9_999,
            None,
        );
        assert_eq!((node.x, node.y), (0, GRAPH_MAX_Y));
        assert_eq!(node.input_port_xy(0), Some((1, GRAPH_MAX_Y + 6)));
        assert_eq!(node.input_port_xy(3), Some((1, GRAPH_MAX_Y + 24)));
        assert_eq!(node.output_port_xy(0), None);
        let source = GraphNode::new(
            2,
            NodeKind::Capture(CaptureNodeKind::SyntheticVideo),
            10,
            20,
            None,
        );
        assert_eq!(source.output_port_xy(0), Some((10 + NODE_WIDTH - 3, 26)));
        assert_eq!(source.input_port_xy(0), None);

        assert!(param_key_value_ok("codec", "h264"));
        assert!(!param_key_value_ok("", "h264"));
        assert!(!param_key_value_ok(&"k".repeat(MAX_PARAM_KEY_LEN + 1), "v"));
        assert!(!param_key_value_ok(
            "codec",
            &"v".repeat(MAX_PARAM_VALUE_LEN + 1)
        ));
        assert_eq!(preset_id("16:9-twitch"), Some(0));
        assert_eq!(preset_id("dual-16x9-9x16"), Some(1));
        assert_eq!(preset_id("local-mkv-1min"), Some(2));
        assert_eq!(preset_id("nope"), None);
    }

    #[test]
    fn conversion_and_preset_lookup_match_frozen_codes() {
        // Same payload pairs the Blood table uses: rgba=1, bgra=2, nv12=5.
        assert_eq!(
            declared_conversion(
                PortPayload::VideoFrame(VideoLayout::Bgra8),
                PortPayload::VideoFrame(VideoLayout::Nv12)
            ),
            Some(Conversion::BgraToNv12)
        );
        assert_eq!(preset_id("local-mkv-1min"), Some(2));
        let start = std::time::Instant::now();
        let mut hits = 0u32;
        for _ in 0..200_000 {
            let from = std::hint::black_box(PortPayload::VideoFrame(VideoLayout::Bgra8));
            let to = std::hint::black_box(PortPayload::VideoFrame(VideoLayout::Nv12));
            if declared_conversion(from, to) == Some(Conversion::BgraToNv12) {
                hits += 1;
            }
        }
        let elapsed = start.elapsed();
        assert_eq!(hits, 200_000);
        eprintln!(
            "rust declared_conversion 200000 lookups in {:?} ({:.1} ns/op)",
            elapsed,
            elapsed.as_nanos() as f64 / 200_000.0
        );
    }
}

/// Shared with Blood once the coordinator wires the planning ABI: empty or
/// over-long keys/values are rejected without touching the graph.
fn param_key_value_ok(key: &str, value: &str) -> bool {
    !key.is_empty() && key.len() <= MAX_PARAM_KEY_LEN && value.len() <= MAX_PARAM_VALUE_LEN
}

fn preset_id(name: &str) -> Option<usize> {
    PRESETS.iter().position(|preset| *preset == name)
}
