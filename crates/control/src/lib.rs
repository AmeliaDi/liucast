use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use liucast_capture::CaptureRegistry;
use liucast_codec::{
    AudioCodec, AudioParameters, Codec, CodecConfig, EncodedPacket, FrameRate, RawAudioBuffer,
    RawVideoFrame, VideoCodec, VideoParameters,
};
use liucast_core::{Rect, Scene, SceneId, Source, SourceId};
use liucast_encoder::{
    EncoderBackendInfo, EncoderBackendKind, EncoderError, EncoderRegistry, EncoderSettings,
    OpenEncoder,
};
use liucast_graph::{
    BranchPlan, DropKind, Graph, GraphError, GraphMetrics, GraphRunner, NodeAvailability, NodeKind,
    OutputNodeKind,
};
use liucast_hw_probe::{HardwareRecommendation, OutputProfile};
use liucast_stream::{
    Canvas, MultiStream, OutputConfig, OutputSendResult, OutputStats, PacketSink, StreamError,
    TransportKind,
};
#[cfg(target_os = "linux")]
use liucast_transport::RtmpsSink;
use liucast_transport::{RtmpSink, RtmpSinkConfig, TransportError};

/// Filter node in the default `local-mkv-1min` graph: the color/dither/noise
/// stage that consumes each encoded video frame.
const GRAPH_VIDEO_FILTER_NODE: u64 = 3;
/// Audio capture node in the default graph.
const GRAPH_AUDIO_CAPTURE_NODE: u64 = 2;

/// Longest accepted scene name (deterministic validation shared with the UI).
pub const MAX_SCENE_NAME_LEN: usize = 40;

fn validated_scene_name(name: &str) -> Result<String, ControlError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(ControlError::InvalidConfig(
            "scene name must not be empty".into(),
        ));
    }
    if trimmed.chars().count() > MAX_SCENE_NAME_LEN {
        return Err(ControlError::InvalidConfig(format!(
            "scene name exceeds {MAX_SCENE_NAME_LEN} characters"
        )));
    }
    Ok(trimmed.to_string())
}

fn duplicate_scene_name(name: &str) -> String {
    let candidate = format!("{name} 2");
    if candidate.chars().count() <= MAX_SCENE_NAME_LEN {
        return candidate;
    }
    let mut cut: String = candidate.chars().take(MAX_SCENE_NAME_LEN).collect();
    cut = cut.trim_end().to_string();
    cut
}

#[derive(Clone, Debug)]
pub struct StudioProfile {
    pub name: String,
    pub scenes: Vec<Scene>,
    pub active_scene: SceneId,
    pub video: VideoParameters,
    pub audio: AudioParameters,
    pub outputs: Vec<OutputConfig>,
}

impl StudioProfile {
    pub fn new(name: impl Into<String>) -> Self {
        let scene = Scene::new(1, "Main");
        Self {
            name: name.into(),
            scenes: vec![scene],
            active_scene: 1,
            video: VideoParameters::new(VideoCodec::H264, 1920, 1080, FrameRate::fps(60)),
            audio: AudioParameters::new(AudioCodec::AacLc, 48_000, 2),
            outputs: Vec::new(),
        }
    }

    pub fn raw_reference(name: impl Into<String>) -> Self {
        let mut profile = Self::new(name);
        profile.video = VideoParameters::new(VideoCodec::RawRgba, 1920, 1080, FrameRate::fps(60));
        profile.audio = AudioParameters::new(AudioCodec::PcmS16Le, 48_000, 2);
        profile
    }

    pub fn add_scene(&mut self, scene: Scene) {
        self.scenes.push(scene);
    }

    pub fn active_scene(&self) -> Option<&Scene> {
        self.scenes
            .iter()
            .find(|scene| scene.id == self.active_scene)
    }

    pub fn active_scene_mut(&mut self) -> Option<&mut Scene> {
        self.scenes
            .iter_mut()
            .find(|scene| scene.id == self.active_scene)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncoderTelemetry {
    pub backend: EncoderBackendKind,
    pub codecs: Vec<Codec>,
    pub frames_encoded: u64,
    pub audio_buffers_encoded: u64,
    pub bytes_encoded: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TelemetrySnapshot {
    pub timestamp_ms: u64,
    pub outputs: Vec<OutputStats>,
    pub encoder: Option<EncoderTelemetry>,
    pub streaming: bool,
    pub graph: GraphMetrics,
}

#[derive(Debug)]
pub enum ControlError {
    InvalidConfig(String),
    NotFound(String),
    NotStreaming,
    Encoder(EncoderError),
    Codec(liucast_codec::CodecError),
    Stream(StreamError),
    Transport(TransportError),
    MissingCredential(u64),
    SyntheticBlocked(String),
    Graph(GraphError),
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(f, "invalid control configuration: {message}"),
            Self::NotFound(message) => write!(f, "not found: {message}"),
            Self::NotStreaming => write!(f, "no outputs are active"),
            Self::Encoder(error) => write!(f, "encoder error: {error}"),
            Self::Codec(error) => write!(f, "codec error: {error}"),
            Self::Stream(error) => write!(f, "stream error: {error}"),
            Self::Transport(error) => write!(f, "transport error: {error}"),
            Self::MissingCredential(id) => {
                write!(f, "output {id} has no stream key/credential configured")
            }
            Self::SyntheticBlocked(message) => {
                write!(f, "RAW/synthetic external output blocked: {message}")
            }
            Self::Graph(error) => write!(f, "graph error: {error}"),
        }
    }
}

impl std::error::Error for ControlError {}

impl From<GraphError> for ControlError {
    fn from(error: GraphError) -> Self {
        Self::Graph(error)
    }
}

impl From<EncoderError> for ControlError {
    fn from(error: EncoderError) -> Self {
        Self::Encoder(error)
    }
}

impl From<liucast_codec::CodecError> for ControlError {
    fn from(error: liucast_codec::CodecError) -> Self {
        Self::Codec(error)
    }
}

impl From<StreamError> for ControlError {
    fn from(error: StreamError) -> Self {
        Self::Stream(error)
    }
}

impl From<TransportError> for ControlError {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}

pub struct StudioController {
    profile: StudioProfile,
    encoder_registry: EncoderRegistry,
    capture_registry: CaptureRegistry,
    encoder: Option<OpenEncoder>,
    encoder_settings: Option<EncoderSettings>,
    active: Option<MultiStream>,
    stream_keys: BTreeMap<u64, String>,
    frames_encoded: u64,
    audio_buffers_encoded: u64,
    bytes_encoded: u64,
    allow_synthetic: bool,
    synthetic_source: bool,
    graph: Graph,
    graph_plan: BranchPlan,
    graph_runner: GraphRunner,
    /// Availability oracle used to compile graph plans. Production uses the
    /// real host probe (`node_availability`); offline previews and tests can
    /// inject a deterministic oracle so branch states never depend on
    /// whether the machine has a portal, ALSA device or DRM node.
    availability: fn(NodeKind) -> NodeAvailability,
    frame_seq: u64,
    /// Last seen cumulative drop counters per output id, so asynchronous
    /// worker drops (resync, sink failures) are attributed exactly once to
    /// the graph node on the next sync.
    last_output_drops: BTreeMap<u64, [u64; 5]>,
}

pub use liucast_graph::NodeThumbnail;

impl StudioController {
    pub fn new(profile: StudioProfile) -> Self {
        Self::with_availability(profile, liucast_graph::node_availability)
    }

    /// Snapshot-only controller: do not discover or open host media devices.
    pub fn offline(profile: StudioProfile) -> Self {
        Self::build(
            profile,
            EncoderRegistry::new(Vec::new()),
            CaptureRegistry::new(vec![Box::new(liucast_capture::SyntheticCaptureBackend)]),
            |kind| match kind {
                NodeKind::Capture(liucast_graph::CaptureNodeKind::SyntheticVideo) => {
                    NodeAvailability::Live
                }
                NodeKind::Capture(_) => NodeAvailability::Contract,
                _ => liucast_graph::node_availability(kind),
            },
        )
    }

    /// Same as [`StudioController::new`] but compiles graph plans through an
    /// injected availability oracle. Used by deterministic tests and offline
    /// previews; production callers keep [`StudioController::new`].
    pub fn with_availability(
        profile: StudioProfile,
        availability: fn(NodeKind) -> NodeAvailability,
    ) -> Self {
        Self::build(
            profile,
            EncoderRegistry::platform(),
            CaptureRegistry::platform(),
            availability,
        )
    }

    fn build(
        profile: StudioProfile,
        encoder_registry: EncoderRegistry,
        capture_registry: CaptureRegistry,
        availability: fn(NodeKind) -> NodeAvailability,
    ) -> Self {
        let synthetic_source = profile.video.codec == VideoCodec::RawRgba;
        let graph = Graph::preset_local_mkv_1min();
        let graph_plan = graph
            .compile_with_availability(availability)
            .unwrap_or_default();
        let graph_runner = GraphRunner::new(&graph_plan);
        Self {
            profile,
            encoder_registry,
            capture_registry,
            encoder: None,
            encoder_settings: None,
            active: None,
            stream_keys: BTreeMap::new(),
            frames_encoded: 0,
            audio_buffers_encoded: 0,
            bytes_encoded: 0,
            allow_synthetic: false,
            synthetic_source,
            graph,
            graph_plan,
            graph_runner,
            availability,
            frame_seq: 0,
            last_output_drops: BTreeMap::new(),
        }
    }

    pub fn node_availability(&self, kind: NodeKind) -> NodeAvailability {
        (self.availability)(kind)
    }

    /// Current typed node graph (preset `local-mkv-1min` by default).
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    pub fn graph_mut(&mut self) -> &mut Graph {
        &mut self.graph
    }

    /// Replaces the graph and recompiles its per-branch execution plan
    /// atomically. On any compile error the previous graph, plan and runner
    /// stay untouched; active outputs are never stopped by the swap.
    pub fn set_graph(&mut self, graph: Graph) -> Result<BranchPlan, ControlError> {
        self.hot_swap_graph(graph)
    }

    /// Atomic hot-swap: compiles the candidate plan first and only then
    /// publishes graph, plan and a carrying runner. Node metrics and the frame
    /// sequence survive the swap for every node id that remains in the plan;
    /// the streaming state, sinks and encoder are left intact so a filter,
    /// widget or wire change never interrupts an active recording.
    // TODO(opt-hw): publish the compiled plan with RCU/ArcSwap so the audio and
    // video workers read it without a writer lock and without cloning the plan
    // on every edit; reuse the slot storage in place instead of rebuilding it.
    pub fn hot_swap_graph(&mut self, graph: Graph) -> Result<BranchPlan, ControlError> {
        let plan = graph.compile_with_availability(self.availability)?;
        let runner = GraphRunner::new_carrying(&plan, &self.graph_runner);
        self.graph = graph;
        self.graph_plan = plan.clone();
        self.graph_runner = runner;
        Ok(plan)
    }

    /// Applies a single graph edit and hot-swaps it atomically: if the edit
    /// fails or the edited graph does not compile, the previous graph stays.
    pub fn apply_graph_edit<E>(&mut self, edit: E) -> Result<BranchPlan, ControlError>
    where
        E: FnOnce(&mut Graph) -> Result<(), GraphError>,
    {
        let mut candidate = self.graph.clone();
        edit(&mut candidate)?;
        self.hot_swap_graph(candidate)
    }

    /// Recompiles the branch plan from the current graph with a carrying
    /// runner (metrics and sequence are preserved across the recompile).
    pub fn recompile_graph(&mut self) -> Result<BranchPlan, ControlError> {
        let candidate = self.graph.clone();
        self.hot_swap_graph(candidate)
    }

    pub fn graph_plan(&self) -> &BranchPlan {
        &self.graph_plan
    }

    pub fn graph_metrics(&self) -> GraphMetrics {
        self.graph_runner.metrics()
    }

    /// Refreshes asynchronous output drop counters and returns graph metrics.
    pub fn graph_metrics_synced(&mut self) -> GraphMetrics {
        self.sync_output_metrics();
        self.graph_runner.metrics()
    }

    pub fn graph_runner(&self) -> &GraphRunner {
        &self.graph_runner
    }

    /// Stores the last preview bitmap produced by `node` (ui thumbnails).
    /// Out-of-plan nodes and stale sequences are ignored by the runner cache.
    pub fn record_node_thumbnail(&self, node: u64, thumbnail: NodeThumbnail) -> bool {
        self.graph_runner.record_thumbnail(node, thumbnail)
    }

    /// Cached per-node thumbnails in ascending node id order.
    pub fn graph_thumbnails(&self) -> Vec<(u64, NodeThumbnail)> {
        self.graph_runner.thumbnails()
    }

    /// `[B]` toggle: skips node evaluation, wires resolve to upstream producer.
    /// The flag is toggled on a candidate copy and hot-swapped atomically.
    pub fn toggle_node_bypass(&mut self, node: u64) -> Result<bool, ControlError> {
        let mut candidate = self.graph.clone();
        let flag = candidate.toggle_node_bypass(node)?;
        self.hot_swap_graph(candidate)?;
        Ok(flag)
    }

    /// `[M]` toggle: node leaves the active plan, unrelated lanes keep running.
    pub fn toggle_node_mute(&mut self, node: u64) -> Result<bool, ControlError> {
        let mut candidate = self.graph.clone();
        let flag = candidate.toggle_node_muted(node)?;
        self.hot_swap_graph(candidate)?;
        Ok(flag)
    }

    /// `[S]` toggle: keeps solo node plus ancestors/descendants active.
    pub fn toggle_node_solo(&mut self, node: u64) -> Result<bool, ControlError> {
        let mut candidate = self.graph.clone();
        let flag = candidate.toggle_node_solo(node)?;
        self.hot_swap_graph(candidate)?;
        Ok(flag)
    }

    /// Deterministic mapping from an output config id to the graph output node
    /// that represents it. The preset owns nodes 4 (MKV 16:9) and 6 (TikTok
    /// 9:16); extra outputs fall back to a stable kind-by-index rule.
    // TODO(opt-hw): store the graph node id on `OutputConfig` so the mapping is
    // explicit instead of positional.
    fn output_node_for(&self, output: &OutputConfig) -> Option<u64> {
        let kind = match output.transport {
            TransportKind::File => match output.canvas.width.cmp(&output.canvas.height) {
                std::cmp::Ordering::Greater => OutputNodeKind::Mkv,
                _ => OutputNodeKind::TikTok,
            },
            TransportKind::Rtmp => OutputNodeKind::Rtmp,
            TransportKind::Rtmps => OutputNodeKind::Rtmps,
            TransportKind::Srt => OutputNodeKind::Srt,
            TransportKind::Whip => OutputNodeKind::Whip,
        };
        let mut candidates: Vec<u64> = self
            .graph
            .nodes
            .iter()
            .filter(|node| node.kind == NodeKind::Output(kind))
            .map(|node| node.id)
            .collect();
        candidates.sort_unstable();
        if candidates.is_empty() {
            return None;
        }
        let index = self
            .profile
            .outputs
            .iter()
            .filter(|item| item.transport == output.transport)
            .position(|item| item.id == output.id)
            .unwrap_or(0);
        candidates
            .get(index)
            .copied()
            .or_else(|| candidates.first().copied())
    }

    fn note_output_drops(&mut self, output_id: u64, before: Option<&OutputStats>) {
        let _ = before;
        let Some(after) = self
            .active
            .as_ref()
            .and_then(|stream| stream.output_stats(output_id))
        else {
            return;
        };
        let Some(node) = self.output_node_for_id(output_id) else {
            return;
        };
        let previous = self
            .last_output_drops
            .get(&output_id)
            .copied()
            .unwrap_or([0; 5]);
        let current = [
            after.drop_reasons.queue_full,
            after.drop_reasons.awaiting_keyframe,
            after.drop_reasons.sink_failed,
            after.drop_reasons.output_closed,
            after.drop_reasons.synthetic_blocked,
        ];
        let kinds = [
            DropKind::QueueFull,
            DropKind::AwaitingKeyframe,
            DropKind::SinkFailed,
            DropKind::OutputClosed,
            DropKind::SyntheticBlocked,
        ];
        for index in 0..5 {
            let delta = current[index].saturating_sub(previous[index]);
            for _ in 0..delta {
                self.graph_runner.note_drop(node, kinds[index]);
            }
        }
        self.last_output_drops.insert(output_id, current);
    }

    /// Synchronizes asynchronous output drop counters from the stream workers
    /// into the graph node metrics. Safe to call at any time.
    pub fn sync_output_metrics(&mut self) {
        let ids: Vec<u64> = self
            .active
            .as_ref()
            .map(|stream| stream.stats().into_iter().map(|stats| stats.id).collect())
            .unwrap_or_default();
        for id in ids {
            self.note_output_drops(id, None);
        }
    }

    fn output_node_for_id(&self, output_id: u64) -> Option<u64> {
        let output = self
            .profile
            .outputs
            .iter()
            .find(|item| item.id == output_id)?;
        self.output_node_for(output)
    }

    /// Explicit test-only override for sending RAW/synthetic video to external
    /// destinations. Production callers must leave this disabled.
    pub fn set_allow_synthetic(&mut self, allow: bool) {
        self.allow_synthetic = allow;
    }

    /// Marks the active source as synthetic even when encoded to H.264.
    pub fn set_synthetic_source(&mut self, synthetic: bool) {
        self.synthetic_source = synthetic;
    }

    fn validate_output_safety(&self) -> Result<(), ControlError> {
        let external: Vec<u64> = self
            .profile
            .outputs
            .iter()
            .filter(|output| output.transport != TransportKind::File)
            .map(|output| output.id)
            .collect();
        if external.is_empty() || self.allow_synthetic {
            return Ok(());
        }
        if self.synthetic_source || self.profile.video.codec == VideoCodec::RawRgba {
            return Err(ControlError::SyntheticBlocked(format!(
                "outputs {external:?} use external transports with RAW/synthetic video; pass --allow-synthetic only for tests"
            )));
        }
        Ok(())
    }

    pub fn with_registries(
        profile: StudioProfile,
        encoder_registry: EncoderRegistry,
        capture_registry: CaptureRegistry,
    ) -> Self {
        Self::build(
            profile,
            encoder_registry,
            capture_registry,
            liucast_graph::node_availability,
        )
    }

    pub fn profile(&self) -> &StudioProfile {
        &self.profile
    }

    pub fn encoder_backends(&self) -> Vec<EncoderBackendInfo> {
        self.encoder_registry.backends()
    }

    pub fn capture_backends(&self) -> Vec<liucast_capture::CaptureBackendInfo> {
        self.capture_registry.backends()
    }

    pub fn add_scene(&mut self, scene: Scene) {
        self.profile.add_scene(scene);
    }

    /// Current frame sequence counter of the graph runner (monotonic, survives
    /// hot-swaps). Exposed so atomic edits can assert telemetry continuity.
    pub fn frame_seq(&self) -> u64 {
        self.frame_seq
    }

    /// Creates a new empty scene with the next free id. The active scene is
    /// left unchanged (callers decide when to switch).
    pub fn create_scene(&mut self, name: &str) -> Result<SceneId, ControlError> {
        let name = validated_scene_name(name)?;
        let id = self
            .profile
            .scenes
            .iter()
            .map(|scene| scene.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        self.profile.add_scene(Scene::new(id, name));
        Ok(id)
    }

    /// Duplicates a scene and every source it owns, assigning fresh source ids
    /// so the copy never aliases the original. Returns the new scene id.
    pub fn duplicate_scene(&mut self, id: SceneId) -> Result<SceneId, ControlError> {
        let source = self
            .profile
            .scenes
            .iter()
            .find(|scene| scene.id == id)
            .cloned()
            .ok_or_else(|| ControlError::NotFound(format!("scene {id}")))?;
        let new_id = self
            .profile
            .scenes
            .iter()
            .map(|scene| scene.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let name = duplicate_scene_name(&source.name);
        let mut copy = Scene::new(new_id, name);
        let mut next_source = source
            .sources
            .iter()
            .map(|item| item.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        for item in &source.sources {
            let mut cloned = item.clone();
            cloned.id = next_source;
            next_source = next_source.saturating_add(1);
            copy.add_source(cloned);
        }
        self.profile.add_scene(copy);
        Ok(new_id)
    }

    /// Renames an existing scene; empty or over-long names are rejected.
    pub fn rename_scene(&mut self, id: SceneId, name: &str) -> Result<(), ControlError> {
        let name = validated_scene_name(name)?;
        let scene = self
            .profile
            .scenes
            .iter_mut()
            .find(|scene| scene.id == id)
            .ok_or_else(|| ControlError::NotFound(format!("scene {id}")))?;
        scene.name = name;
        Ok(())
    }

    /// Upserts a node parameter through the atomic hot-swap path: the edit is
    /// applied to a candidate graph, compiled first, and only then published.
    /// `frame_seq`, node metrics and active outputs survive the edit; an
    /// unknown node or an invalid key/value leaves the graph untouched.
    pub fn set_node_param(
        &mut self,
        node: u64,
        key: &str,
        value: &str,
    ) -> Result<BranchPlan, ControlError> {
        self.apply_graph_edit(|graph| graph.set_node_param(node, key, value))
    }

    pub fn node_param(&self, node: u64, key: &str) -> Option<&str> {
        self.graph.node_param(node, key)
    }

    pub fn apply_hardware_recommendation(
        &mut self,
        recommendation: &HardwareRecommendation,
        replace_existing: bool,
    ) -> Result<usize, ControlError> {
        if replace_existing {
            self.profile.outputs.clear();
            self.stream_keys.clear();
        }
        let mut added = 0;
        for profile in &recommendation.profiles {
            self.add_output_from_profile(profile)?;
            added += 1;
        }
        Ok(added)
    }

    pub fn add_output_from_profile(&mut self, profile: &OutputProfile) -> Result<(), ControlError> {
        let id = self
            .profile
            .outputs
            .iter()
            .map(|output| output.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let mut output = OutputConfig::new(
            id,
            profile.id.clone(),
            Canvas::new(profile.width, profile.height, profile.fps),
        );
        output.video_codec = profile.video_codec;
        output.audio_codec = profile.audio_codec;
        output.video_bitrate_kbps = profile.video_bitrate_kbps;
        output.audio_bitrate_bps = profile.audio_bitrate_bps;
        self.add_output(output)
    }

    pub fn select_scene(&mut self, id: SceneId) -> Result<(), ControlError> {
        if !self.profile.scenes.iter().any(|scene| scene.id == id) {
            return Err(ControlError::NotFound(format!("scene {id}")));
        }
        self.profile.active_scene = id;
        Ok(())
    }

    pub fn add_source(&mut self, source: Source) -> Result<(), ControlError> {
        self.profile
            .active_scene_mut()
            .ok_or_else(|| ControlError::NotFound("active scene".into()))?
            .add_source(source);
        Ok(())
    }

    pub fn move_source(&mut self, id: SourceId, x: f64, y: f64) -> Result<(), ControlError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(ControlError::InvalidConfig(
                "source position must be finite".into(),
            ));
        }
        let source = self
            .profile
            .active_scene_mut()
            .and_then(|scene| scene.source_mut(id))
            .ok_or_else(|| ControlError::NotFound(format!("source {id}")))?;
        if source.locked {
            return Err(ControlError::InvalidConfig("source is locked".into()));
        }
        source.rect = Rect::new(x, y, source.rect.width, source.rect.height);
        Ok(())
    }

    pub fn resize_source(
        &mut self,
        id: SourceId,
        width: f64,
        height: f64,
    ) -> Result<(), ControlError> {
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return Err(ControlError::InvalidConfig(
                "source size must be positive and finite".into(),
            ));
        }
        let source = self
            .profile
            .active_scene_mut()
            .and_then(|scene| scene.source_mut(id))
            .ok_or_else(|| ControlError::NotFound(format!("source {id}")))?;
        if source.locked {
            return Err(ControlError::InvalidConfig("source is locked".into()));
        }
        source.rect = Rect::new(source.rect.x, source.rect.y, width, height);
        Ok(())
    }

    pub fn add_output(&mut self, output: OutputConfig) -> Result<(), ControlError> {
        if self.profile.outputs.iter().any(|item| item.id == output.id) {
            return Err(ControlError::InvalidConfig(format!(
                "duplicate output id {}",
                output.id
            )));
        }
        if output.canvas.width == 0 || output.canvas.height == 0 || output.canvas.fps == 0 {
            return Err(ControlError::InvalidConfig(
                "output canvas dimensions and fps must be non-zero".into(),
            ));
        }
        if output.queue_capacity == 0 {
            return Err(ControlError::InvalidConfig(
                "output queue capacity must be non-zero".into(),
            ));
        }
        self.profile.outputs.push(output);
        Ok(())
    }

    pub fn remove_output(&mut self, id: u64) -> Result<(), ControlError> {
        let before = self.profile.outputs.len();
        self.profile.outputs.retain(|output| output.id != id);
        if self.profile.outputs.len() == before {
            return Err(ControlError::NotFound(format!("output {id}")));
        }
        self.stream_keys.remove(&id);
        Ok(())
    }

    pub fn set_stream_key(&mut self, output_id: u64, key: impl Into<String>) {
        self.stream_keys.insert(output_id, key.into());
    }

    pub fn configure_encoder(
        &mut self,
        settings: EncoderSettings,
        preference: Option<EncoderBackendKind>,
    ) -> Result<EncoderBackendInfo, ControlError> {
        let opened = self.encoder_registry.open(&settings, preference)?;
        let info = opened.info.clone();
        self.profile.video = settings
            .video
            .clone()
            .unwrap_or_else(|| self.profile.video.clone());
        self.profile.audio = settings
            .audio
            .clone()
            .unwrap_or_else(|| self.profile.audio.clone());
        self.encoder_settings = Some(settings);
        self.encoder = Some(opened);
        self.frames_encoded = 0;
        self.audio_buffers_encoded = 0;
        self.bytes_encoded = 0;
        Ok(info)
    }

    pub fn encode_video(
        &mut self,
        frame: &RawVideoFrame,
    ) -> Result<Vec<EncodedPacket>, ControlError> {
        let encoder = self
            .encoder
            .as_mut()
            .ok_or_else(|| ControlError::InvalidConfig("encoder is not configured".into()))?;
        self.frame_seq = self.frame_seq.saturating_add(1);
        self.graph_runner.begin_frame(self.frame_seq);
        let started = std::time::Instant::now();
        let packets = encoder.session.encode_video(frame)?;
        self.graph_runner
            .note_evaluated(GRAPH_VIDEO_FILTER_NODE, started.elapsed().as_nanos() as u64);
        self.frames_encoded += 1;
        self.bytes_encoded += packets
            .iter()
            .map(|packet| packet.data.len() as u64)
            .sum::<u64>();
        Ok(packets)
    }

    pub fn encode_audio(
        &mut self,
        audio: &RawAudioBuffer,
    ) -> Result<Vec<EncodedPacket>, ControlError> {
        let encoder = self
            .encoder
            .as_mut()
            .ok_or_else(|| ControlError::InvalidConfig("encoder is not configured".into()))?;
        let started = std::time::Instant::now();
        let packets = encoder.session.encode_audio(audio)?;
        self.graph_runner.note_evaluated(
            GRAPH_AUDIO_CAPTURE_NODE,
            started.elapsed().as_nanos() as u64,
        );
        self.audio_buffers_encoded += 1;
        self.bytes_encoded += packets
            .iter()
            .map(|packet| packet.data.len() as u64)
            .sum::<u64>();
        Ok(packets)
    }

    pub fn start_with_sinks(
        &mut self,
        sinks: Vec<(u64, Box<dyn PacketSink>)>,
    ) -> Result<(), ControlError> {
        if self.active.is_some() {
            return Err(ControlError::InvalidConfig(
                "outputs are already active".into(),
            ));
        }
        self.validate_output_safety()?;
        if sinks.len() != self.profile.outputs.len() {
            return Err(ControlError::InvalidConfig(
                "one sink per configured output is required".into(),
            ));
        }
        let mut sink_map: BTreeMap<u64, Box<dyn PacketSink>> = sinks.into_iter().collect();
        let mut outputs = Vec::new();
        for output in &self.profile.outputs {
            let sink = sink_map.remove(&output.id).ok_or_else(|| {
                ControlError::InvalidConfig(format!("missing sink for output {}", output.id))
            })?;
            outputs.push((output.clone(), sink));
        }
        if !sink_map.is_empty() {
            return Err(ControlError::InvalidConfig(
                "sinks were provided for unknown outputs".into(),
            ));
        }
        self.active = Some(MultiStream::start(outputs)?);
        Ok(())
    }

    pub fn start_outputs(&mut self) -> Result<(), ControlError> {
        if self.active.is_some() {
            return Err(ControlError::InvalidConfig(
                "outputs are already active".into(),
            ));
        }
        if self.profile.outputs.is_empty() {
            return Err(ControlError::InvalidConfig(
                "at least one output is required".into(),
            ));
        }
        self.validate_output_safety()?;
        let mut sinks: Vec<(u64, Box<dyn PacketSink>)> = Vec::new();
        for output in &self.profile.outputs {
            match output.transport {
                TransportKind::Rtmp => {
                    let key = self
                        .stream_keys
                        .get(&output.id)
                        .cloned()
                        .ok_or(ControlError::MissingCredential(output.id))?;
                    let video = self.codec_config_for(output.video_codec)?;
                    let audio = self.codec_config_for(output.audio_codec)?;
                    let sink = RtmpSink::connect(RtmpSinkConfig {
                        server_url: output.destination.clone(),
                        stream_key: key,
                        timeout: Duration::from_secs(5),
                        video: Some(video),
                        audio: Some(audio),
                    })?;
                    sinks.push((output.id, Box::new(sink)));
                }
                TransportKind::Rtmps => {
                    let key = self
                        .stream_keys
                        .get(&output.id)
                        .cloned()
                        .ok_or(ControlError::MissingCredential(output.id))?;
                    // System trust roots are only wired for Linux/Windows; the
                    // protocol status table reports RTMPS as Unavailable on
                    // platforms without a root loader, so fail closed here too.
                    #[cfg(not(target_os = "linux"))]
                    {
                        let _ = key;
                        return Err(ControlError::Transport(TransportError::TlsUnavailable));
                    }
                    #[cfg(target_os = "linux")]
                    {
                        let video = self.codec_config_for(output.video_codec)?;
                        let audio = self.codec_config_for(output.audio_codec)?;
                        let sink = RtmpsSink::with_system_tls(RtmpSinkConfig {
                            server_url: output.destination.clone(),
                            stream_key: key,
                            timeout: Duration::from_secs(5),
                            video: Some(video),
                            audio: Some(audio),
                        });
                        sinks.push((output.id, Box::new(sink)));
                    }
                }
                TransportKind::Srt => {
                    return Err(ControlError::Transport(TransportError::ContractOnly(
                        "SRT output is contract-only".into(),
                    )))
                }
                TransportKind::Whip => {
                    return Err(ControlError::Transport(TransportError::ContractOnly(
                        "WHIP media output is contract-only".into(),
                    )))
                }
                TransportKind::File => {
                    return Err(ControlError::Transport(TransportError::Unsupported(
                        "file output is configured through the recorder",
                    )))
                }
            }
        }
        self.start_with_sinks(sinks)
    }

    pub fn stop_outputs(&mut self) -> Result<Vec<OutputStats>, ControlError> {
        self.active
            .take()
            .map(MultiStream::stop)
            .ok_or(ControlError::NotStreaming)
    }

    pub fn broadcast(
        &mut self,
        packet: &EncodedPacket,
    ) -> Result<Vec<OutputSendResult>, ControlError> {
        let results = self
            .active
            .as_mut()
            .map(|stream| stream.broadcast(packet))
            .ok_or(ControlError::NotStreaming)?;
        self.sync_output_metrics();
        Ok(results)
    }

    pub fn broadcast_packets(
        &mut self,
        packets: &[EncodedPacket],
    ) -> Result<Vec<OutputSendResult>, ControlError> {
        let stream = self.active.as_mut().ok_or(ControlError::NotStreaming)?;
        let mut results = Vec::new();
        for packet in packets {
            results.extend(stream.broadcast(packet));
        }
        self.sync_output_metrics();
        Ok(results)
    }

    pub fn telemetry(&self) -> TelemetrySnapshot {
        let encoder = self.encoder.as_ref().map(|opened| EncoderTelemetry {
            backend: opened.info.kind,
            codecs: self
                .encoder_settings
                .as_ref()
                .map(EncoderSettings::required_codecs)
                .unwrap_or_default(),
            frames_encoded: self.frames_encoded,
            audio_buffers_encoded: self.audio_buffers_encoded,
            bytes_encoded: self.bytes_encoded,
        });
        TelemetrySnapshot {
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            outputs: self
                .active
                .as_ref()
                .map(MultiStream::stats)
                .unwrap_or_default(),
            encoder,
            streaming: self.active.is_some(),
            graph: self.graph_runner.metrics(),
        }
    }

    pub fn is_streaming(&self) -> bool {
        self.active.is_some()
    }

    fn codec_config_for(&self, codec: Codec) -> Result<CodecConfig, ControlError> {
        match codec {
            Codec::Video(codec) => {
                let mut parameters = self.profile.video.clone();
                parameters.codec = codec;
                parameters.profile = liucast_codec::VideoProfile::for_codec(codec);
                Ok(CodecConfig::video(parameters)?)
            }
            Codec::Audio(codec) => {
                let mut parameters = self.profile.audio.clone();
                parameters.codec = codec;
                Ok(CodecConfig::audio(parameters)?)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_codec::PixelFormat;
    use liucast_core::SourceKind;
    use liucast_stream::{Canvas, PacketSink, SinkError};
    use std::sync::{Arc, Mutex};

    struct CollectSink {
        packets: Arc<Mutex<Vec<EncodedPacket>>>,
    }

    impl PacketSink for CollectSink {
        fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
            self.packets.lock().unwrap().push(packet.clone());
            Ok(())
        }
    }

    #[test]
    fn profile_manages_scenes_sources_and_outputs() {
        let mut controller = StudioController::new(StudioProfile::new("test"));
        controller.add_scene(Scene::new(2, "Vertical"));
        controller.select_scene(2).unwrap();
        controller
            .add_source(Source::new(10, "Camera", liucast_core::SourceKind::Camera))
            .unwrap();
        controller.move_source(10, 100.0, 50.0).unwrap();
        assert_eq!(
            controller
                .profile()
                .active_scene()
                .unwrap()
                .source(10)
                .unwrap()
                .rect,
            Rect::new(100.0, 50.0, 0.0, 0.0)
        );
        controller
            .add_output(OutputConfig::new(1, "16:9", Canvas::landscape_1080p60()))
            .unwrap();
        let mut vertical = OutputConfig::new(2, "9:16", Canvas::portrait_1080x1920_60());
        vertical.video_bitrate_kbps = 3_500;
        vertical.audio_bitrate_bps = 128_000;
        controller.add_output(vertical).unwrap();
        assert!(controller
            .add_output(OutputConfig::new(
                2,
                "duplicate",
                Canvas::landscape_1080p60()
            ))
            .is_err());
        assert_eq!(controller.profile().outputs.len(), 2);
    }

    #[test]
    fn hardware_recommendation_creates_dual_outputs() {
        let mut controller = StudioController::new(StudioProfile::new("test"));
        let recommendation = HardwareRecommendation {
            composition_gpu: None,
            encoder_gpu: None,
            encoder_backend: Some(EncoderBackendKind::Software),
            profiles: vec![
                OutputProfile::twitch_youtube_1080p60(),
                OutputProfile::tiktok_vertical_1080x1920_30(),
            ],
            smoke_verifications: vec![],
            rationale: vec!["test".into()],
            warnings: vec![],
        };
        assert_eq!(
            controller
                .apply_hardware_recommendation(&recommendation, true)
                .unwrap(),
            2
        );
        assert_eq!(controller.profile().outputs[0].canvas.width, 1920);
        assert_eq!(controller.profile().outputs[1].canvas.height, 1920);
        assert_eq!(controller.profile().outputs[1].canvas.fps, 30);
    }

    #[test]
    fn raw_encoder_and_two_outputs_run_end_to_end() {
        let mut profile = StudioProfile::raw_reference("test");
        profile.outputs = vec![
            OutputConfig::new(1, "Twitch 16:9", Canvas::landscape_1080p60()),
            OutputConfig::new(2, "TikTok 9:16", Canvas::portrait_1080x1920_60()),
        ];
        profile.outputs[0].canvas.fps = 60;
        profile.outputs[1].canvas.fps = 30;
        assert_eq!(profile.outputs[0].canvas.fps, 60);
        assert_eq!(profile.outputs[1].canvas.fps, 30);
        let mut controller = StudioController::new(profile);
        // The raw reference profile is synthetic; external outputs require the
        // explicit test-only override.
        controller.set_allow_synthetic(true);
        let settings = EncoderSettings::new(
            Some(controller.profile().video.clone()),
            Some(controller.profile().audio.clone()),
        );
        let info = controller
            .configure_encoder(settings, Some(EncoderBackendKind::Software))
            .unwrap();
        assert_eq!(info.kind, EncoderBackendKind::Software);

        let first = Arc::new(Mutex::new(Vec::new()));
        let second = Arc::new(Mutex::new(Vec::new()));
        controller
            .start_with_sinks(vec![
                (
                    1,
                    Box::new(CollectSink {
                        packets: Arc::clone(&first),
                    }),
                ),
                (
                    2,
                    Box::new(CollectSink {
                        packets: Arc::clone(&second),
                    }),
                ),
            ])
            .unwrap();
        let frame = RawVideoFrame {
            width: 1920,
            height: 1080,
            format: PixelFormat::Rgba8,
            stride: 1920 * 4,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 60,
            data: vec![3; 1920 * 1080 * 4],
        };
        let packets = controller.encode_video(&frame).unwrap();
        controller.broadcast_packets(&packets).unwrap();
        let audio = RawAudioBuffer {
            sample_rate: 48_000,
            channels: 2,
            format: liucast_codec::AudioSampleFormat::PcmS16Le,
            pts: 0,
            timebase_num: 1,
            timebase_den: 48_000,
            data: vec![0; 3840],
        };
        let packets = controller.encode_audio(&audio).unwrap();
        controller.broadcast_packets(&packets).unwrap();
        let telemetry = controller.telemetry();
        assert_eq!(telemetry.outputs.len(), 2);
        assert_eq!(telemetry.encoder.as_ref().unwrap().frames_encoded, 1);
        assert!(telemetry.streaming);
        let stats = controller.stop_outputs().unwrap();
        assert_eq!(stats.len(), 2);
        assert!(!controller.is_streaming());
        let _ = first;
        let _ = second;
    }

    #[test]
    fn compressed_encoder_requires_a_live_backend() {
        let mut controller = StudioController::new(StudioProfile::new("test"));
        let settings = EncoderSettings::new(
            Some(controller.profile().video.clone()),
            Some(controller.profile().audio.clone()),
        );
        assert!(controller.configure_encoder(settings, None).is_err());
    }

    #[test]
    fn start_outputs_requires_credentials_without_touching_network() {
        let mut profile = StudioProfile::new("test");
        profile.outputs = vec![OutputConfig::new(1, "RTMP", Canvas::landscape_1080p60())];
        let mut controller = StudioController::new(profile);
        assert!(matches!(
            controller.start_outputs(),
            Err(ControlError::MissingCredential(1))
        ));
    }

    #[test]
    fn rtmps_output_requires_a_keyring_credential_before_opening_tls() {
        let mut profile = StudioProfile::new("test");
        let mut output = OutputConfig::new(2, "RTMPS", Canvas::landscape_1080p60());
        output.transport = TransportKind::Rtmps;
        output.destination = "rtmps://127.0.0.1:1/live".into();
        profile.outputs = vec![output];
        let mut controller = StudioController::new(profile);
        // No key was injected: RTMPS must fail closed on the missing credential
        // instead of reporting a transport-level TLS error or dialing out.
        assert!(matches!(
            controller.start_outputs(),
            Err(ControlError::MissingCredential(2))
        ));
        assert!(!controller.is_streaming());
    }

    #[test]
    fn raw_or_synthetic_external_outputs_require_explicit_test_override() {
        let mut profile = StudioProfile::raw_reference("test");
        profile.outputs = vec![OutputConfig::new(
            1,
            "RTMP 16:9",
            Canvas::landscape_1080p60(),
        )];
        let mut controller = StudioController::new(profile);
        assert!(matches!(
            controller.start_with_sinks(vec![(
                1,
                Box::new(CollectSink {
                    packets: Arc::new(Mutex::new(Vec::new()))
                })
            )]),
            Err(ControlError::SyntheticBlocked(_))
        ));
        controller.set_allow_synthetic(true);
        controller
            .start_with_sinks(vec![(
                1,
                Box::new(CollectSink {
                    packets: Arc::new(Mutex::new(Vec::new())),
                }),
            )])
            .unwrap();
        controller.stop_outputs().unwrap();

        // H.264-encoded synthetic capture is still blocked unless explicitly marked.
        let mut profile = StudioProfile::new("h264-synthetic");
        profile.outputs = vec![OutputConfig::new(
            1,
            "RTMP 16:9",
            Canvas::landscape_1080p60(),
        )];
        let mut controller = StudioController::new(profile);
        controller.set_synthetic_source(true);
        assert!(matches!(
            controller.start_with_sinks(vec![(
                1,
                Box::new(CollectSink {
                    packets: Arc::new(Mutex::new(Vec::new())),
                }),
            )]),
            Err(ControlError::SyntheticBlocked(_))
        ));
        // File/local destinations are never treated as external.
        let mut profile = StudioProfile::raw_reference("local");
        let mut output = OutputConfig::new(1, "local", Canvas::landscape_1080p60());
        output.transport = TransportKind::File;
        profile.outputs = vec![output];
        let mut controller = StudioController::new(profile);
        controller
            .start_with_sinks(vec![(
                1,
                Box::new(CollectSink {
                    packets: Arc::new(Mutex::new(Vec::new())),
                }),
            )])
            .unwrap();
        controller.stop_outputs().unwrap();
    }
    fn wait_until(mut condition: impl FnMut() -> bool) {
        for _ in 0..200 {
            if condition() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(condition(), "condition not reached in time");
    }

    struct BlockingSink {
        entered: Arc<(Mutex<bool>, std::sync::Condvar)>,
        release: Arc<(Mutex<bool>, std::sync::Condvar)>,
        packets: Arc<Mutex<Vec<EncodedPacket>>>,
    }

    impl PacketSink for BlockingSink {
        fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
            let (lock, cv) = &*self.entered;
            let mut seen = lock.lock().unwrap();
            if !*seen {
                *seen = true;
                cv.notify_all();
            }
            drop(seen);
            let (lock, cv) = &*self.release;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = cv.wait(released).unwrap();
            }
            drop(released);
            self.packets.lock().unwrap().push(packet.clone());
            Ok(())
        }
    }

    fn test_packet(track_id: u64, pts: i64, keyframe: bool) -> EncodedPacket {
        EncodedPacket::new(Codec::Video(VideoCodec::H264), pts, vec![1; 64])
            .with_track(track_id)
            .with_timebase(1, 90_000)
            .with_keyframe(keyframe)
    }

    #[test]
    fn controller_owns_the_graph_preset_and_exposes_branch_metrics() {
        let controller = StudioController::with_availability(
            StudioProfile::new("graph"),
            liucast_graph::nominal_availability,
        );
        assert_eq!(controller.graph().nodes.len(), 6);
        assert_eq!(controller.graph_plan().branches.len(), 2);
        let metrics = controller.graph_metrics();
        assert_eq!(metrics.branches.len(), 2);
        let mkv = metrics
            .branches
            .iter()
            .find(|branch| branch.node == 4)
            .expect("MKV branch");
        assert!(mkv.active);
        let tiktok = metrics
            .branches
            .iter()
            .find(|branch| branch.node == 6)
            .expect("TikTok branch");
        // Nominal host: TikTok stays Contract (not Live) and degrades out.
        assert!(!tiktok.active);
        let telemetry = controller.telemetry();
        assert_eq!(telemetry.graph.branches.len(), 2);
        assert!(telemetry.graph.nodes.iter().any(|node| node.node == 3));
    }

    #[test]
    fn toggling_control_flags_recompiles_without_breaking_the_recording_branch() {
        let mut controller = StudioController::with_availability(
            StudioProfile::new("graph"),
            liucast_graph::nominal_availability,
        );
        // Mute the TikTok output: MKV lane stays active.
        assert!(controller.toggle_node_mute(6).unwrap());
        assert!(controller.graph().node(6).unwrap().muted);
        let mkv = controller
            .graph_metrics()
            .branches
            .into_iter()
            .find(|branch| branch.node == 4)
            .unwrap();
        assert!(mkv.active);
        let tiktok = controller
            .graph_metrics()
            .branches
            .into_iter()
            .find(|branch| branch.node == 6)
            .unwrap();
        assert!(!tiktok.active);
        assert_eq!(tiktok.reason, Some(liucast_graph::DegradeReason::Muted(6)));
        // Un-mute restores the branch.
        assert!(!controller.toggle_node_mute(6).unwrap());
        // Bypass the color filter: no node is degraded, filter is skipped.
        assert!(controller.toggle_node_bypass(3).unwrap());
        let plan = controller.graph_plan();
        let branch4 = plan
            .branches
            .iter()
            .find(|branch| branch.output_node == Some(4))
            .unwrap();
        let filter = branch4.steps.iter().find(|step| step.node == 3).unwrap();
        assert!(filter.bypassed);
        let out = branch4.steps.iter().find(|step| step.node == 4).unwrap();
        assert_eq!(out.inputs[0].from, Some((1, 0)));
        assert_eq!(
            out.inputs[0].conversion,
            liucast_graph::Conversion::BgraToNv12
        );
        // Solo keeps MKV + ancestors active and drops the TikTok output.
        assert!(controller.toggle_node_solo(4).unwrap());
        assert!(controller.graph_plan().active_order.contains(&4));
        assert!(!controller.graph_plan().active_order.contains(&6));
        assert!(!controller.toggle_node_solo(4).unwrap());
        assert!(matches!(
            controller.toggle_node_mute(99),
            Err(ControlError::Graph(GraphError::UnknownNode(99)))
        ));
    }

    #[test]
    fn encode_and_drop_oldest_deltas_show_up_in_graph_metrics() {
        let mut profile = StudioProfile::raw_reference("graph-drops");
        let mut slow = OutputConfig::new(1, "MKV 16:9", Canvas::landscape_1080p60());
        slow.transport = TransportKind::File;
        slow.queue_capacity = 1;
        slow.drop_policy = liucast_stream::DropPolicy::DropOldest;
        let mut fast = OutputConfig::new(2, "TikTok 9:16", Canvas::portrait_1080x1920_60());
        fast.queue_capacity = 64;
        profile.outputs = vec![slow, fast];
        let mut controller = StudioController::new(profile);
        controller.set_allow_synthetic(true);
        let settings = EncoderSettings::new(
            Some(controller.profile().video.clone()),
            Some(controller.profile().audio.clone()),
        );
        controller
            .configure_encoder(settings, Some(EncoderBackendKind::Software))
            .unwrap();

        let entered = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let slow_packets = Arc::new(Mutex::new(Vec::new()));
        let fast_packets = Arc::new(Mutex::new(Vec::new()));
        controller
            .start_with_sinks(vec![
                (
                    1,
                    Box::new(BlockingSink {
                        entered: Arc::clone(&entered),
                        release: Arc::clone(&release),
                        packets: Arc::clone(&slow_packets),
                    }),
                ),
                (
                    2,
                    Box::new(CollectSink {
                        packets: Arc::clone(&fast_packets),
                    }),
                ),
            ])
            .unwrap();

        // First keyframe blocks the slow sink; remaining frames overflow the
        // capacity-1 queue with DropOldest evictions.
        let _ = controller.broadcast(&test_packet(1, 0, true));
        {
            let (lock, cv) = &*entered;
            let mut seen = lock.lock().unwrap();
            while !*seen {
                seen = cv.wait(seen).unwrap();
            }
        }
        for pts in 1..=6 {
            let _ = controller.broadcast(&test_packet(1, pts, pts == 5));
        }
        let graph = controller.graph_metrics();
        // The MKV (file) output maps to node 4 based on landscape canvas.
        let node4 = graph.nodes.iter().find(|node| node.node == 4);
        let queue_full = node4.map(|node| node.drop_counters.queue_full).unwrap_or(0);
        assert!(
            queue_full > 0,
            "DropOldest evictions must be attributed to the MKV node: {graph:?}"
        );
        // Fast output never blocked and received every broadcast.
        wait_until(|| fast_packets.lock().unwrap().len() == 7);

        // Release the slow sink and wait for it to drain; the worker drops the
        // queued non-keyframe and enters resync (awaiting_keyframe counter).
        let (lock, cv) = &*release;
        *lock.lock().unwrap() = true;
        cv.notify_all();
        wait_until(|| {
            controller
                .telemetry()
                .outputs
                .iter()
                .find(|stats| stats.id == 1)
                .map(|stats| stats.drop_reasons.awaiting_keyframe >= 1)
                .unwrap_or(false)
        });
        // Resume at a keyframe so the output leaves resync; the broadcast
        // captures the pending awaiting_keyframe delta into the graph.
        let _ = controller.broadcast(&test_packet(1, 100, true));
        wait_until(|| {
            controller
                .telemetry()
                .outputs
                .iter()
                .find(|stats| stats.id == 1)
                .map(|stats| !stats.awaiting_keyframe && stats.queued == 0)
                .unwrap_or(false)
        });
        // Sync asynchronous worker drops (resync) into the graph and inspect
        // the node metrics.
        let node4 = controller
            .graph_metrics_synced()
            .nodes
            .into_iter()
            .find(|node| node.node == 4)
            .expect("MKV node metrics");
        assert!(node4.drop_counters.queue_full > 0);
        assert!(
            node4.drop_counters.awaiting_keyframe > 0,
            "resync drops must be attributed: {node4:?}"
        );

        // Encoding a frame marks the filter node evaluated with timing.
        let frame = RawVideoFrame {
            width: 64,
            height: 64,
            format: PixelFormat::Rgba8,
            stride: 64 * 4,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 60,
            data: vec![3; 64 * 64 * 4],
        };
        let _ = controller.encode_video(&frame).unwrap();
        let node3 = controller
            .graph_metrics()
            .nodes
            .into_iter()
            .find(|node| node.node == 3)
            .unwrap();
        assert_eq!(node3.evals, 1);
        assert!(node3.total_eval_ns > 0);
        controller.stop_outputs().unwrap();
    }

    struct FailingSink {
        attempts: Arc<Mutex<u32>>,
    }

    impl PacketSink for FailingSink {
        fn send(&mut self, _packet: &EncodedPacket) -> Result<(), SinkError> {
            *self.attempts.lock().unwrap() += 1;
            Err(SinkError::fatal("sink down"))
        }
    }

    fn chaos_controller(name: &str, portrait_sink: Box<dyn PacketSink>) -> StudioController {
        let mut profile = StudioProfile::raw_reference(name);
        let mut landscape = OutputConfig::new(1, "MKV 16:9", Canvas::landscape_1080p60());
        landscape.transport = TransportKind::File;
        let mut portrait = OutputConfig::new(2, "MKV 9:16", Canvas::portrait_1080x1920_60());
        portrait.transport = TransportKind::File;
        portrait.queue_capacity = 8;
        profile.outputs = vec![landscape, portrait];
        let mut controller = StudioController::new(profile);
        controller.set_allow_synthetic(true);
        let settings = EncoderSettings::new(
            Some(controller.profile().video.clone()),
            Some(controller.profile().audio.clone()),
        );
        controller
            .configure_encoder(settings, Some(EncoderBackendKind::Software))
            .unwrap();
        let landscape_packets = Arc::new(Mutex::new(Vec::new()));
        controller
            .start_with_sinks(vec![
                (
                    1,
                    Box::new(CollectSink {
                        packets: landscape_packets,
                    }),
                ),
                (2, portrait_sink),
            ])
            .unwrap();
        controller
    }

    fn rgba_frame(width: u32, height: u32) -> RawVideoFrame {
        let stride = width as usize * 4;
        RawVideoFrame {
            width,
            height,
            format: PixelFormat::Rgba8,
            stride,
            pts: 0,
            dts: 0,
            timebase_num: 1,
            timebase_den: 60,
            data: vec![7; stride * height as usize],
        }
    }

    #[test]
    fn hot_swap_graph_is_atomic_and_keeps_streaming_and_metrics() {
        let packets = Arc::new(Mutex::new(Vec::new()));
        let mut controller = chaos_controller(
            "hot-swap",
            Box::new(CollectSink {
                packets: Arc::clone(&packets),
            }),
        );
        let frame = rgba_frame(64, 64);
        let encoded = controller.encode_video(&frame).unwrap();
        controller.broadcast_packets(&encoded).unwrap();
        let node3_before = controller
            .graph_metrics()
            .nodes
            .into_iter()
            .find(|node| node.node == 3)
            .unwrap();
        assert_eq!(node3_before.evals, 1);
        assert!(controller.is_streaming());

        // 1) Valid hot-swap: disconnect the optional widget control wire.
        let mut edited = controller.graph().clone();
        assert!(edited.disconnect(5, 1, 4, 3));
        let plan = controller.hot_swap_graph(edited.clone()).unwrap();
        assert_eq!(controller.graph(), &edited);
        assert_eq!(controller.graph_plan(), &plan);
        assert!(controller.is_streaming());
        // Node metrics survived the swap (same node id, same runner).
        let node3_after = controller
            .graph_metrics()
            .nodes
            .into_iter()
            .find(|node| node.node == 3)
            .unwrap();
        assert_eq!(node3_after.evals, 1);
        assert!(node3_after.total_eval_ns > 0);
        assert!(controller.broadcast(&test_packet(1, 10, false)).is_ok());

        // 2) Invalid hot-swap: removing the required video wire must fail
        // without touching the graph, the plan or the active outputs.
        let mut broken = controller.graph().clone();
        assert!(broken.disconnect(1, 0, 3, 0));
        let error = controller.hot_swap_graph(broken).unwrap_err();
        assert!(matches!(
            error,
            ControlError::Graph(GraphError::MissingRequiredInput { node: 3, port: 0 })
        ));
        assert_eq!(controller.graph(), &edited);
        assert_eq!(controller.graph_plan(), &plan);
        assert!(controller.is_streaming());
        assert!(controller.broadcast(&test_packet(1, 11, false)).is_ok());
        // Encoding keeps advancing the same runner sequence after failed swaps.
        let encoded = controller.encode_video(&frame).unwrap();
        controller.broadcast_packets(&encoded).unwrap();
        let node3 = controller
            .graph_metrics()
            .nodes
            .into_iter()
            .find(|node| node.node == 3)
            .unwrap();
        assert_eq!(node3.evals, 2);

        // 3) Single-edit helper: move a node and keep the stream alive.
        controller
            .apply_graph_edit(|graph| graph.move_node(3, 10, 10))
            .unwrap();
        assert_eq!(controller.graph().node(3).unwrap().x, 10);
        assert!(controller.is_streaming());

        // 4) Failed edit closure leaves the graph untouched.
        let error = controller
            .apply_graph_edit(|graph| graph.set_node_bypass(99, true))
            .unwrap_err();
        assert!(matches!(
            error,
            ControlError::Graph(GraphError::UnknownNode(99))
        ));
        assert_eq!(controller.graph().node(3).unwrap().x, 10);

        let stats = controller.stop_outputs().unwrap();
        assert_eq!(stats.len(), 2);
        assert!(!packets.lock().unwrap().is_empty());
    }

    #[test]
    fn hot_swap_rejects_cycles_without_touching_state() {
        let mut controller = chaos_controller(
            "cycles",
            Box::new(CollectSink {
                packets: Arc::new(Mutex::new(Vec::new())),
            }),
        );
        let before = controller.graph().clone();
        let plan_before = controller.graph_plan().clone();

        // Two audio mixers wired in a closed ring: a clean forward cycle.
        let mut cyclic = Graph::new();
        let mic = cyclic
            .add_node(
                NodeKind::Capture(liucast_graph::CaptureNodeKind::AlsaAudio),
                0,
                0,
                None,
            )
            .unwrap();
        let first = cyclic
            .add_node(
                NodeKind::Filter(liucast_graph::FilterKind::AudioMix),
                120,
                0,
                None,
            )
            .unwrap();
        let second = cyclic
            .add_node(
                NodeKind::Filter(liucast_graph::FilterKind::AudioMix),
                240,
                0,
                None,
            )
            .unwrap();
        cyclic.connect(mic, 0, first, 0).unwrap();
        cyclic.connect(first, 0, second, 0).unwrap();
        // Bypass the connect() guard to craft the invalid cycle on purpose.
        cyclic
            .edges
            .push(liucast_graph::GraphEdge::forward(second, 0, first, 1));
        assert_eq!(cyclic.validate(), Err(GraphError::Cycle));

        let error = controller.hot_swap_graph(cyclic).unwrap_err();
        assert!(matches!(error, ControlError::Graph(GraphError::Cycle)));
        assert_eq!(controller.graph(), &before);
        assert_eq!(controller.graph_plan(), &plan_before);
        assert!(controller.is_streaming());
        // A valid toggle still works after the rejected swap.
        assert!(controller.toggle_node_bypass(3).unwrap());
        assert!(controller.is_streaming());
        controller.stop_outputs().unwrap();
    }

    #[test]
    fn resolution_change_and_sink_failure_keep_the_other_lane_recording() {
        let attempts = Arc::new(Mutex::new(0));
        let mut controller = chaos_controller(
            "chaos-sink",
            Box::new(FailingSink {
                attempts: Arc::clone(&attempts),
            }),
        );
        // Input resolution changes mid-recording (64x64 -> 1280x720) and keeps
        // encoding without reconfiguring the controller.
        assert!(controller.encode_video(&rgba_frame(64, 64)).is_ok());
        assert!(controller.encode_video(&rgba_frame(1280, 720)).is_ok());
        assert_eq!(controller.telemetry().encoder.unwrap().frames_encoded, 2);
        // The 9:16 sink fails hard; the 16:9 lane and the controller survive.
        assert!(controller.broadcast(&test_packet(1, 0, true)).is_ok());
        assert!(controller.broadcast(&test_packet(1, 1, false)).is_ok());
        wait_until(|| {
            controller
                .telemetry()
                .outputs
                .iter()
                .find(|stats| stats.id == 2)
                .is_some_and(|stats| stats.drop_reasons.sink_failed >= 1)
        });
        assert!(*attempts.lock().unwrap() >= 1);
        assert!(controller.is_streaming());
        let portrait = controller
            .graph_metrics_synced()
            .nodes
            .into_iter()
            .find(|node| node.node == 6)
            .expect("portrait output node metrics");
        assert!(
            portrait.drop_counters.sink_failed >= 1,
            "sink failures must be attributed to the 9:16 node: {portrait:?}"
        );
        // Wait for the earlier packets before asserting delivery after the failure.
        wait_until(|| {
            controller
                .telemetry()
                .outputs
                .iter()
                .any(|stats| stats.id == 1 && stats.packets_sent == 2)
        });
        assert!(controller.broadcast(&test_packet(1, 2, false)).is_ok());
        wait_until(|| {
            controller
                .telemetry()
                .outputs
                .iter()
                .any(|stats| stats.id == 1 && stats.packets_sent == 3)
        });
        controller.stop_outputs().unwrap();
    }

    #[test]
    fn node_thumbnails_round_trip_through_the_controller() {
        let controller = StudioController::new(StudioProfile::new("test"));
        assert!(controller.graph_thumbnails().is_empty());
        // Node 1 (capture) exists in the default plan.
        let thumb = NodeThumbnail::new(1, 12, 10, vec![0x0012_3456; 120]).unwrap();
        assert!(controller.record_node_thumbnail(1, thumb.clone()));
        assert_eq!(controller.graph_thumbnails(), vec![(1, thumb)]);
        // Stale sequence is rejected through the controller as well.
        let stale = NodeThumbnail::new(0, 12, 10, vec![0; 120]).unwrap();
        assert!(!controller.record_node_thumbnail(1, stale));
        // Unknown node id is ignored.
        let unknown = NodeThumbnail::new(9, 12, 10, vec![0; 120]).unwrap();
        assert!(!controller.record_node_thumbnail(999, unknown));
        assert_eq!(controller.graph_thumbnails().len(), 1);
    }

    #[test]
    fn scene_crud_creates_duplicates_and_renames_with_fresh_ids() {
        let mut controller = StudioController::new(StudioProfile::new("scenes"));
        let main = controller.profile().active_scene;
        assert_eq!(main, 1);
        assert_eq!(controller.profile().scenes.len(), 1);

        // create: next free id, active scene untouched, rejects blank/long.
        let created = controller.create_scene("  juegos  ").unwrap();
        assert_eq!(created, 2);
        assert_eq!(controller.profile().active_scene, main);
        assert_eq!(
            controller
                .profile()
                .scenes
                .iter()
                .find(|scene| scene.id == created)
                .unwrap()
                .name,
            "juegos"
        );
        assert!(matches!(
            controller.create_scene("   "),
            Err(ControlError::InvalidConfig(_))
        ));
        let too_long = "x".repeat(MAX_SCENE_NAME_LEN + 1);
        assert!(matches!(
            controller.create_scene(&too_long),
            Err(ControlError::InvalidConfig(_))
        ));

        // duplicate: sources cloned with fresh ids, original untouched.
        controller.select_scene(created).unwrap();
        let mut source = Source::new(1, "cam", SourceKind::Camera);
        source.volume = 0.5;
        controller.add_source(source).unwrap();
        controller
            .add_source(Source::new(2, "mic", SourceKind::AudioInput))
            .unwrap();
        let copy_id = controller.duplicate_scene(created).unwrap();
        assert_eq!(copy_id, 3);
        let copy = controller
            .profile()
            .scenes
            .iter()
            .find(|scene| scene.id == copy_id)
            .unwrap();
        let original = controller
            .profile()
            .scenes
            .iter()
            .find(|scene| scene.id == created)
            .unwrap();
        assert_eq!(copy.name, "juegos 2");
        assert_eq!(copy.sources.len(), 2);
        assert_eq!(copy.sources[0].name, "cam");
        assert_eq!(copy.sources[0].volume, 0.5);
        assert_eq!(copy.sources[0].id, 3);
        assert_eq!(copy.sources[1].id, 4);
        assert_eq!(original.sources[0].id, 1);
        assert_eq!(original.sources[1].id, 2);
        assert!(matches!(
            controller.duplicate_scene(99),
            Err(ControlError::NotFound(_))
        ));

        // rename: validates name and unknown id.
        controller.rename_scene(copy_id, " charla ").unwrap();
        assert_eq!(
            controller
                .profile()
                .scenes
                .iter()
                .find(|scene| scene.id == copy_id)
                .unwrap()
                .name,
            "charla"
        );
        assert!(matches!(
            controller.rename_scene(copy_id, ""),
            Err(ControlError::InvalidConfig(_))
        ));
        assert!(matches!(
            controller.rename_scene(99, "x"),
            Err(ControlError::NotFound(_))
        ));
        // Duplicating a scene whose name already reaches the limit truncates.
        controller
            .rename_scene(copy_id, &"z".repeat(MAX_SCENE_NAME_LEN))
            .unwrap();
        let long_copy = controller.duplicate_scene(copy_id).unwrap();
        let long_name = &controller
            .profile()
            .scenes
            .iter()
            .find(|scene| scene.id == long_copy)
            .unwrap()
            .name;
        assert_eq!(long_name.chars().count(), MAX_SCENE_NAME_LEN);
    }

    #[test]
    fn set_node_param_is_atomic_and_preserves_streaming_sequence_and_metrics() {
        let packets = Arc::new(Mutex::new(Vec::new()));
        let mut controller = chaos_controller(
            "node-param",
            Box::new(CollectSink {
                packets: Arc::clone(&packets),
            }),
        );
        let frame = rgba_frame(64, 64);
        let encoded = controller.encode_video(&frame).unwrap();
        controller.broadcast_packets(&encoded).unwrap();
        let seq_before = controller.frame_seq();
        assert_eq!(seq_before, 1);
        let evals_before = controller
            .graph_metrics()
            .nodes
            .into_iter()
            .find(|node| node.node == 3)
            .unwrap()
            .evals;
        assert_eq!(evals_before, 1);
        assert!(controller.is_streaming());

        // Valid edit: published on the graph through the hot-swap path.
        controller.set_node_param(4, "codec", "h264").unwrap();
        assert_eq!(controller.node_param(4, "codec"), Some("h264"));
        assert_eq!(controller.frame_seq(), seq_before);
        assert!(controller.is_streaming());
        let evals_after = controller
            .graph_metrics()
            .nodes
            .into_iter()
            .find(|node| node.node == 3)
            .unwrap()
            .evals;
        assert_eq!(evals_after, evals_before);
        // In-place update keeps a single entry.
        controller.set_node_param(4, "codec", "hevc").unwrap();
        controller
            .set_node_param(4, "bitrate_kbps", "6000")
            .unwrap();
        assert_eq!(controller.node_param(4, "codec"), Some("hevc"));
        assert_eq!(
            controller.graph().node(4).unwrap().params.len(),
            2,
            "upsert should not append duplicates"
        );

        // Invalid edits: unknown node and bad key leave graph and stream intact.
        let before = controller.graph().clone();
        assert!(matches!(
            controller.set_node_param(999, "codec", "h264"),
            Err(ControlError::Graph(GraphError::UnknownNode(999)))
        ));
        assert!(matches!(
            controller.set_node_param(4, "", "x"),
            Err(ControlError::Graph(GraphError::Json(_)))
        ));
        assert_eq!(controller.graph(), &before);
        assert!(controller.is_streaming());

        // Encoding continues on the same runner after the edits.
        let encoded = controller.encode_video(&frame).unwrap();
        controller.broadcast_packets(&encoded).unwrap();
        assert_eq!(controller.frame_seq(), seq_before + 1);
        let evals_final = controller
            .graph_metrics()
            .nodes
            .into_iter()
            .find(|node| node.node == 3)
            .unwrap()
            .evals;
        assert_eq!(evals_final, evals_before + 1);

        // Editing a node param on a broken graph fails atomically: nothing changes.
        let mut broken = controller.graph().clone();
        assert!(broken.disconnect(1, 0, 3, 0));
        // Simulate a locally invalid graph pending rewire: mirror into the
        // controller graph directly so the candidate edit fails compilation.
        controller.graph_mut().clone_from(&broken);
        let broken_before = controller.graph().clone();
        assert!(matches!(
            controller.set_node_param(4, "codec", "av1"),
            Err(ControlError::Graph(GraphError::MissingRequiredInput { .. }))
        ));
        assert_eq!(controller.graph(), &broken_before);
        assert!(controller.is_streaming());
        controller.stop_outputs().unwrap();
    }
}
