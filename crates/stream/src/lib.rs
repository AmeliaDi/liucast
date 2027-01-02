use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use liucast_codec::{Codec, EncodedPacket, RawVideoFrame};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ScaleMode {
    /// Preserve aspect ratio and crop the overflow.
    Fill,
    /// Preserve aspect ratio and pad with black.
    Fit,
    /// Stretch to the exact target dimensions.
    Stretch,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub scale_mode: ScaleMode,
}

impl Canvas {
    pub fn new(width: u32, height: u32, fps: u32) -> Self {
        Self {
            width,
            height,
            fps: fps.max(1),
            scale_mode: ScaleMode::Fill,
        }
    }

    pub fn landscape_1080p60() -> Self {
        Self::new(1920, 1080, 60)
    }

    pub fn portrait_1080x1920_60() -> Self {
        Self::new(1080, 1920, 60)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum DropPolicy {
    /// New packets are rejected when the output queue is full.
    DropNewest,
    /// The oldest queued packets are evicted to make room for new ones. The
    /// output must resynchronize on the next valid video keyframe/IDR before
    /// it resumes delivering packets.
    DropOldest,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReconnectPolicy {
    pub max_attempts: u32,
    pub initial_delay: Duration,
    pub max_delay: Duration,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            initial_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(5),
        }
    }
}

impl ReconnectPolicy {
    pub fn delay_for(&self, attempt: u32) -> Duration {
        let mut delay = self.initial_delay.min(self.max_delay);
        if delay.is_zero() {
            return delay;
        }
        for _ in 0..attempt {
            delay = delay.saturating_mul(2);
            if delay >= self.max_delay {
                return self.max_delay;
            }
        }
        delay.min(self.max_delay)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum TransportKind {
    Rtmp,
    Rtmps,
    Srt,
    Whip,
    File,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputConfig {
    pub id: u64,
    pub name: String,
    pub destination: String,
    pub transport: TransportKind,
    pub credential_id: String,
    pub canvas: Canvas,
    pub video_codec: Codec,
    pub audio_codec: Codec,
    pub video_bitrate_kbps: u32,
    pub audio_bitrate_bps: u32,
    pub queue_capacity: usize,
    pub drop_policy: DropPolicy,
    pub reconnect: ReconnectPolicy,
    /// Test-only override. External destinations reject RAW/synthetic video by
    /// default; set this only for local integration tests with fake sinks.
    pub allow_synthetic: bool,
}

impl OutputConfig {
    pub fn new(id: u64, name: impl Into<String>, canvas: Canvas) -> Self {
        Self {
            id,
            name: name.into(),
            destination: String::new(),
            transport: TransportKind::Rtmp,
            credential_id: String::new(),
            canvas,
            video_codec: Codec::Video(liucast_codec::VideoCodec::H264),
            audio_codec: Codec::Audio(liucast_codec::AudioCodec::AacLc),
            video_bitrate_kbps: 6_000,
            audio_bitrate_bps: 160_000,
            queue_capacity: 8,
            drop_policy: DropPolicy::DropNewest,
            reconnect: ReconnectPolicy::default(),
            allow_synthetic: false,
        }
    }
}

/// Why an output dropped a packet.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum DropReason {
    /// The output queue was full.
    QueueFull,
    /// The output was resynchronizing after congestion and the packet was not
    /// a valid video keyframe/IDR.
    AwaitingKeyframe,
    /// The sink rejected the packet after exhausting reconnect attempts.
    SinkFailed,
    /// The output handle or worker was already closed.
    OutputClosed,
    /// RAW/synthetic video was sent to an external output without the
    /// test-only `allow_synthetic` override.
    SyntheticBlocked,
}

/// Per-output drop counters broken down by [`DropReason`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DropCounters {
    pub queue_full: u64,
    pub awaiting_keyframe: u64,
    pub sink_failed: u64,
    pub output_closed: u64,
    pub synthetic_blocked: u64,
}

impl DropCounters {
    pub fn count(&self, reason: DropReason) -> u64 {
        match reason {
            DropReason::QueueFull => self.queue_full,
            DropReason::AwaitingKeyframe => self.awaiting_keyframe,
            DropReason::SinkFailed => self.sink_failed,
            DropReason::OutputClosed => self.output_closed,
            DropReason::SyntheticBlocked => self.synthetic_blocked,
        }
    }

    pub fn total(&self) -> u64 {
        self.queue_full
            + self.awaiting_keyframe
            + self.sink_failed
            + self.output_closed
            + self.synthetic_blocked
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OutputStats {
    pub id: u64,
    pub connected: bool,
    pub queued: u64,
    pub packets_sent: u64,
    pub audio_packets_sent: u64,
    pub video_packets_sent: u64,
    /// At least one connection sent both audio and video successfully.
    pub sent_av_on_same_connection: bool,
    pub bytes_sent: u64,
    pub packets_dropped: u64,
    pub drop_reasons: DropCounters,
    pub awaiting_keyframe: bool,
    pub resyncs: u64,
    pub reconnects: u64,
    pub bitrate_bps: u64,
    pub last_error: Option<String>,
}

struct SharedStats {
    connected: AtomicBool,
    packets_sent: AtomicU64,
    audio_packets_sent: AtomicU64,
    video_packets_sent: AtomicU64,
    sent_av_on_same_connection: AtomicBool,
    bytes_sent: AtomicU64,
    packets_dropped: AtomicU64,
    queue_full_drops: AtomicU64,
    awaiting_keyframe_drops: AtomicU64,
    sink_failed_drops: AtomicU64,
    output_closed_drops: AtomicU64,
    synthetic_blocked_drops: AtomicU64,
    reconnects: AtomicU64,
    resyncs: AtomicU64,
    awaiting_keyframe: AtomicBool,
    last_error: Mutex<Option<String>>,
    started: Instant,
}

impl SharedStats {
    fn new() -> Self {
        Self {
            connected: AtomicBool::new(false),
            packets_sent: AtomicU64::new(0),
            audio_packets_sent: AtomicU64::new(0),
            video_packets_sent: AtomicU64::new(0),
            sent_av_on_same_connection: AtomicBool::new(false),
            bytes_sent: AtomicU64::new(0),
            packets_dropped: AtomicU64::new(0),
            queue_full_drops: AtomicU64::new(0),
            awaiting_keyframe_drops: AtomicU64::new(0),
            sink_failed_drops: AtomicU64::new(0),
            output_closed_drops: AtomicU64::new(0),
            synthetic_blocked_drops: AtomicU64::new(0),
            reconnects: AtomicU64::new(0),
            resyncs: AtomicU64::new(0),
            awaiting_keyframe: AtomicBool::new(false),
            last_error: Mutex::new(None),
            started: Instant::now(),
        }
    }

    fn record_drop(&self, reason: DropReason) {
        self.packets_dropped.fetch_add(1, Ordering::Relaxed);
        let counter = match reason {
            DropReason::QueueFull => &self.queue_full_drops,
            DropReason::AwaitingKeyframe => &self.awaiting_keyframe_drops,
            DropReason::SinkFailed => &self.sink_failed_drops,
            DropReason::OutputClosed => &self.output_closed_drops,
            DropReason::SyntheticBlocked => &self.synthetic_blocked_drops,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    fn snapshot(&self, id: u64, queued: u64) -> OutputStats {
        let bytes = self.bytes_sent.load(Ordering::Relaxed);
        let elapsed = self.started.elapsed().as_secs_f64().max(0.001);
        OutputStats {
            id,
            connected: self.connected.load(Ordering::Relaxed),
            queued,
            packets_sent: self.packets_sent.load(Ordering::Relaxed),
            audio_packets_sent: self.audio_packets_sent.load(Ordering::Relaxed),
            video_packets_sent: self.video_packets_sent.load(Ordering::Relaxed),
            sent_av_on_same_connection: self.sent_av_on_same_connection.load(Ordering::Relaxed),
            bytes_sent: bytes,
            packets_dropped: self.packets_dropped.load(Ordering::Relaxed),
            drop_reasons: DropCounters {
                queue_full: self.queue_full_drops.load(Ordering::Relaxed),
                awaiting_keyframe: self.awaiting_keyframe_drops.load(Ordering::Relaxed),
                sink_failed: self.sink_failed_drops.load(Ordering::Relaxed),
                output_closed: self.output_closed_drops.load(Ordering::Relaxed),
                synthetic_blocked: self.synthetic_blocked_drops.load(Ordering::Relaxed),
            },
            awaiting_keyframe: self.awaiting_keyframe.load(Ordering::Acquire),
            resyncs: self.resyncs.load(Ordering::Relaxed),
            reconnects: self.reconnects.load(Ordering::Relaxed),
            bitrate_bps: (bytes as f64 * 8.0 / elapsed) as u64,
            last_error: self.last_error.lock().ok().and_then(|error| error.clone()),
        }
    }

    fn set_error(&self, error: String) {
        if let Ok(mut slot) = self.last_error.lock() {
            *slot = Some(error);
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SinkError {
    pub message: String,
    pub retryable: bool,
}

impl SinkError {
    pub fn retryable(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: true,
        }
    }

    pub fn fatal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
        }
    }
}

impl fmt::Display for SinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

pub trait PacketSink: Send {
    fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError>;
    fn reconnect(&mut self) -> Result<(), SinkError> {
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputSendResult {
    pub output_id: u64,
    pub accepted: bool,
    pub reason: Option<String>,
}

enum WorkerCommand {
    Packet(EncodedPacket),
    Reconnect,
}

struct QueueState {
    commands: VecDeque<WorkerCommand>,
    closed: bool,
    discontinuity: bool,
}

/// Bounded per-output command queue. Unlike `mpsc::sync_channel`, the
/// producer can evict the oldest queued packet to make room for a newer one
/// (`DropPolicy::DropOldest`).
struct OutputQueue {
    state: Mutex<QueueState>,
    ready: Condvar,
    capacity: usize,
}

enum PushOutcome {
    Accepted { evicted_packets: u64 },
    Full,
    Closed,
}

impl OutputQueue {
    fn new(capacity: usize) -> Self {
        Self {
            state: Mutex::new(QueueState {
                commands: VecDeque::new(),
                closed: false,
                discontinuity: false,
            }),
            ready: Condvar::new(),
            capacity,
        }
    }

    fn push_packet(&self, packet: EncodedPacket, policy: DropPolicy) -> PushOutcome {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return PushOutcome::Closed;
        }
        let mut evicted_packets = 0_u64;
        match policy {
            DropPolicy::DropNewest => {
                if state.commands.len() >= self.capacity {
                    return PushOutcome::Full;
                }
            }
            DropPolicy::DropOldest => {
                while state.commands.len() >= self.capacity {
                    let Some(evicted) = state.commands.pop_front() else {
                        break;
                    };
                    if matches!(evicted, WorkerCommand::Packet(_)) {
                        evicted_packets += 1;
                    }
                }
            }
        }
        // Publish the eviction and gap atomically with respect to dequeue.
        state.discontinuity |= evicted_packets != 0;
        state.commands.push_back(WorkerCommand::Packet(packet));
        self.ready.notify_one();
        PushOutcome::Accepted { evicted_packets }
    }

    fn push_reconnect(&self) -> Result<(), ()> {
        let mut state = self.state.lock().unwrap();
        if state.closed || state.commands.len() >= self.capacity {
            return Err(());
        }
        state.commands.push_back(WorkerCommand::Reconnect);
        self.ready.notify_one();
        Ok(())
    }

    fn pop_blocking(&self) -> Option<(WorkerCommand, bool)> {
        let mut state = self.state.lock().unwrap();
        loop {
            if let Some(command) = state.commands.pop_front() {
                let gap = matches!(command, WorkerCommand::Packet(_))
                    && std::mem::take(&mut state.discontinuity);
                return Some((command, gap));
            }
            if state.closed {
                return None;
            }
            state = self.ready.wait(state).unwrap();
        }
    }

    fn close(&self) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        self.ready.notify_all();
    }

    fn queued(&self) -> u64 {
        self.state.lock().unwrap().commands.len() as u64
    }
}

/// Closes the queue when the worker exits, including on panic, so producers
/// observe a closed output instead of filling a queue nobody drains.
struct CloseOnDrop(Arc<OutputQueue>);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// A keyframe is only usable for resynchronization if it carries data, is a
/// video packet with consistent timestamps.
fn is_valid_keyframe(packet: &EncodedPacket) -> bool {
    packet.codec.is_video()
        && packet.keyframe
        && !packet.data.is_empty()
        && packet.validate().is_ok()
}

struct OutputHandle {
    id: u64,
    drop_policy: DropPolicy,
    external: bool,
    allow_synthetic: bool,
    queue: Option<Arc<OutputQueue>>,
    stats: Arc<SharedStats>,
    worker: Option<JoinHandle<()>>,
}

impl OutputHandle {
    fn queued(&self) -> u64 {
        self.queue.as_ref().map(|queue| queue.queued()).unwrap_or(0)
    }

    fn send(&self, packet: EncodedPacket) -> OutputSendResult {
        if self.external
            && !self.allow_synthetic
            && packet.codec == Codec::Video(liucast_codec::VideoCodec::RawRgba)
        {
            self.stats.record_drop(DropReason::SyntheticBlocked);
            return OutputSendResult {
                output_id: self.id,
                accepted: false,
                reason: Some(
                    "RAW/synthetic video is blocked for external outputs; use --allow-synthetic only for tests"
                        .into(),
                ),
            };
        }
        let Some(queue) = &self.queue else {
            self.stats.record_drop(DropReason::OutputClosed);
            return OutputSendResult {
                output_id: self.id,
                accepted: false,
                reason: Some("output is closed".into()),
            };
        };
        match queue.push_packet(packet, self.drop_policy) {
            PushOutcome::Accepted { evicted_packets } => {
                for _ in 0..evicted_packets {
                    self.stats.record_drop(DropReason::QueueFull);
                }
                if evicted_packets > 0 {
                    liucast_log::debug!(
                        "stream",
                        "output {} queue full (policy={:?}): evicted {evicted_packets} oldest packet(s), requesting resync on next keyframe (queue_full_total={})",
                        self.id,
                        self.drop_policy,
                        self.stats.queue_full_drops.load(Ordering::Relaxed)
                    );
                }
                OutputSendResult {
                    output_id: self.id,
                    accepted: true,
                    reason: None,
                }
            }
            PushOutcome::Full => {
                self.stats.record_drop(DropReason::QueueFull);
                liucast_log::debug!(
                    "stream",
                    "output {} queue full (policy={:?}): dropped new packet (queue_full_total={})",
                    self.id,
                    self.drop_policy,
                    self.stats.queue_full_drops.load(Ordering::Relaxed)
                );
                OutputSendResult {
                    output_id: self.id,
                    accepted: false,
                    reason: Some("output queue is full".into()),
                }
            }
            PushOutcome::Closed => {
                self.stats.record_drop(DropReason::OutputClosed);
                liucast_log::debug!(
                    "stream",
                    "output {} rejected packet: worker disconnected",
                    self.id
                );
                OutputSendResult {
                    output_id: self.id,
                    accepted: false,
                    reason: Some("output worker is disconnected".into()),
                }
            }
        }
    }

    fn shutdown(&mut self) {
        if let Some(queue) = self.queue.take() {
            queue.close();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub struct MultiStream {
    outputs: Vec<OutputHandle>,
}

impl MultiStream {
    pub fn start(outputs: Vec<(OutputConfig, Box<dyn PacketSink>)>) -> Result<Self, StreamError> {
        if outputs.is_empty() {
            return Err(StreamError::InvalidConfig(
                "at least one output is required".into(),
            ));
        }
        let mut handles = Vec::new();
        for (config, sink) in outputs {
            handles.push(spawn_output(config, sink)?);
        }
        Ok(Self { outputs: handles })
    }

    /// Adds one live output to an already running stream. Used when `[EMITIR]`
    /// starts while a local recording is already publishing packets.
    pub fn add_output(
        &mut self,
        config: OutputConfig,
        sink: Box<dyn PacketSink>,
    ) -> Result<(), StreamError> {
        if self.outputs.iter().any(|output| output.id == config.id) {
            return Err(StreamError::InvalidConfig(format!(
                "output {} is already active",
                config.id
            )));
        }
        self.outputs.push(spawn_output(config, sink)?);
        Ok(())
    }

    /// Stops one output without tearing down the rest of the stream.
    pub fn stop_output(&mut self, id: u64) -> Result<OutputStats, StreamError> {
        let index = self
            .outputs
            .iter()
            .position(|output| output.id == id)
            .ok_or(StreamError::UnknownOutput(id))?;
        let mut output = self.outputs.remove(index);
        output.shutdown();
        Ok(output.stats.snapshot(id, output.queued()))
    }
}

fn spawn_output(
    config: OutputConfig,
    sink: Box<dyn PacketSink>,
) -> Result<OutputHandle, StreamError> {
    if config.queue_capacity == 0 {
        return Err(StreamError::InvalidConfig(
            "output queue capacity must be non-zero".into(),
        ));
    }
    let external = config.transport != TransportKind::File;
    if external
        && config.video_codec == Codec::Video(liucast_codec::VideoCodec::RawRgba)
        && !config.allow_synthetic
    {
        return Err(StreamError::InvalidConfig(format!(
                    "output {} would send RAW/synthetic video to an external destination; pass --allow-synthetic only for tests",
                    config.id
                )));
    }
    let queue = Arc::new(OutputQueue::new(config.queue_capacity));
    let stats = Arc::new(SharedStats::new());
    let worker_queue = Arc::clone(&queue);
    let worker_stats = Arc::clone(&stats);
    let output_id = config.id;
    let policy = config.reconnect.clone();
    let output_name = config.name.clone();
    let transport = config.transport;
    let drop_policy = config.drop_policy;
    let queue_capacity = config.queue_capacity;
    let video_codec = config.video_codec;
    let audio_codec = config.audio_codec;
    liucast_log::info!(
                "stream",
                "spawning output worker id={} name={:?} transport={:?} canvas={}x{}@{} video_codec={:?} audio_codec={:?} queue_capacity={} drop_policy={:?} external={} reconnect(max_attempts={}, initial_ms={}, max_ms={})",
                output_id,
                output_name,
                transport,
                config.canvas.width,
                config.canvas.height,
                config.canvas.fps,
                video_codec,
                audio_codec,
                queue_capacity,
                drop_policy,
                external,
                policy.max_attempts,
                policy.initial_delay.as_millis(),
                policy.max_delay.as_millis()
            );
    let worker = thread::Builder::new()
                .name(format!("liucast-stream-{output_id}"))
                .spawn(move || {
                let _closer = CloseOnDrop(Arc::clone(&worker_queue));
                let mut sink = sink;
                let mut backoff_attempt = 0_u32;
                let mut awaiting_keyframe = false;
                let mut needs_reconnect = false;
                let mut automatic_reconnect_blocked = false;
                let mut connection_media = 0_u8;
                let mark_resync = |awaiting: &mut bool| {
                    if !*awaiting {
                        *awaiting = true;
                        worker_stats.awaiting_keyframe.store(true, Ordering::Release);
                        worker_stats.resyncs.fetch_add(1, Ordering::Relaxed);
                        liucast_log::info!("stream", "output {output_id} resync: discarding until next valid video keyframe");
                    }
                };
                liucast_log::debug!("stream", "worker started output={output_id}");
                while let Some((command, gap)) = worker_queue.pop_blocking() {
                    match command {
                        WorkerCommand::Packet(packet) => {
                            if gap {
                                mark_resync(&mut awaiting_keyframe);
                            }
                            if awaiting_keyframe && !is_valid_keyframe(&packet) {
                                worker_stats.record_drop(DropReason::AwaitingKeyframe);
                                let dropped =
                                    worker_stats.awaiting_keyframe_drops.load(Ordering::Relaxed);
                                if dropped <= 3 || dropped.is_multiple_of(100) {
                                    liucast_log::debug!(
                                        "stream",
                                        "output {output_id} drop reason=AwaitingKeyframe codec={:?} keyframe={} (awaiting_keyframe_total={dropped})",
                                        packet.codec,
                                        packet.keyframe
                                    );
                                }
                                continue;
                            }
                            let mut delivered = false;
                            let mut attempts = 0;
                            loop {
                                if needs_reconnect {
                                    if automatic_reconnect_blocked || attempts >= policy.max_attempts { break; }
                                    let delay = policy.delay_for(backoff_attempt);
                                    backoff_attempt = backoff_attempt.saturating_add(1);
                                    attempts += 1;
                                    thread::sleep(delay);
                                    match sink.reconnect() {
                                        Ok(()) => {
                                            needs_reconnect = false;
                                            connection_media = 0;
                                            worker_stats.reconnects.fetch_add(1, Ordering::Relaxed);
                                        }
                                        Err(error) => {
                                            liucast_log::warn!("stream", "output {output_id} reconnect failed: {}", error.message);
                                            worker_stats.set_error(error.message);
                                            if !error.retryable {
                                                automatic_reconnect_blocked = true;
                                                break;
                                            }
                                            continue;
                                        }
                                    }
                                }
                                match sink.send(&packet) {
                                    Ok(()) => {
                                        if packet.codec.is_audio() {
                                            worker_stats.audio_packets_sent.fetch_add(1, Ordering::Relaxed);
                                            connection_media |= 1;
                                        } else if packet.codec.is_video() {
                                            worker_stats.video_packets_sent.fetch_add(1, Ordering::Relaxed);
                                            connection_media |= 2;
                                        }
                                        if connection_media == 3 && !worker_stats.sent_av_on_same_connection.load(Ordering::Relaxed) {
                                            worker_stats.sent_av_on_same_connection.store(true, Ordering::Relaxed);
                                        }
                                        worker_stats.packets_sent.fetch_add(1, Ordering::Relaxed);
                                        worker_stats
                                            .bytes_sent
                                            .fetch_add(packet.data.len() as u64, Ordering::Relaxed);
                                        worker_stats.connected.store(true, Ordering::Relaxed);
                                        backoff_attempt = 0;
                                        delivered = true;
                                        break;
                                    }
                                    Err(error) => {
                                        let was_connected = worker_stats
                                            .connected
                                            .swap(false, Ordering::Relaxed);
                                        worker_stats.set_error(error.message.clone());
                                        if was_connected || attempts == 0 {
                                            liucast_log::warn!(
                                                "stream",
                                                "output {output_id} sink error (retryable={}, attempt={attempts}): {}",
                                                error.retryable,
                                                error.message
                                            );
                                        }
                                        if !error.retryable { break; }
                                        needs_reconnect = true;
                                        if external {
                                            mark_resync(&mut awaiting_keyframe);
                                            if !is_valid_keyframe(&packet) { break; }
                                        }
                                    }
                                }
                            }
                            if delivered {
                                if awaiting_keyframe {
                                    // A gap may have formed behind the keyframe being
                                    // retried. It belongs to the same recovery epoch;
                                    // do not deliver queued deltas across that gap.
                                    let gap_pending = worker_queue.state.lock().unwrap().discontinuity;
                                    awaiting_keyframe = gap_pending;
                                    worker_stats.awaiting_keyframe.store(gap_pending, Ordering::Release);
                                    liucast_log::info!(
                                        "stream",
                                        "output {output_id} keyframe delivered, awaiting_keyframe={gap_pending}"
                                    );
                                }
                            } else {
                                worker_stats.record_drop(DropReason::SinkFailed);
                                liucast_log::warn!(
                                    "stream",
                                    "output {output_id} drop reason=SinkFailed codec={:?} keyframe={} (sink_failed_total={})",
                                    packet.codec,
                                    packet.keyframe,
                                    worker_stats.sink_failed_drops.load(Ordering::Relaxed)
                                );
                            }
                        }
                        WorkerCommand::Reconnect => {
                            connection_media = 0;
                            if external {
                                mark_resync(&mut awaiting_keyframe);
                                worker_stats.connected.store(false, Ordering::Relaxed);
                            }
                            match sink.reconnect() {
                                Ok(()) => {
                                    needs_reconnect = false;
                                    automatic_reconnect_blocked = false;
                                    let reconnects = worker_stats
                                        .reconnects
                                        .fetch_add(1, Ordering::Relaxed)
                                        + 1;
                                    liucast_log::info!(
                                        "stream",
                                        "output {output_id} manual reconnect ok (reconnects={reconnects})"
                                    );
                                }
                                Err(error) => {
                                    if external {
                                        needs_reconnect = true;
                                        automatic_reconnect_blocked = !error.retryable;
                                    }
                                    liucast_log::warn!(
                                        "stream",
                                        "output {output_id} manual reconnect failed: {}",
                                        error.message
                                    );
                                    worker_stats.set_error(error.message);
                                }
                            }
                        }
                    }
                }
                liucast_log::debug!("stream", "worker exiting output={output_id}");
            })
            .map_err(|error| {
                StreamError::InvalidConfig(format!("cannot spawn output worker: {error}"))
            })?;
    Ok(OutputHandle {
        id: output_id,
        drop_policy: config.drop_policy,
        external,
        allow_synthetic: config.allow_synthetic,
        queue: Some(queue),
        stats,
        worker: Some(worker),
    })
}

impl MultiStream {
    // TODO(opt-hw): each output receives a cloned packet. Replace the clone-per-
    // output fanout with shared Arc payloads and lock-free bounded ring buffers.
    pub fn broadcast(&mut self, packet: &EncodedPacket) -> Vec<OutputSendResult> {
        self.outputs
            .iter()
            .map(|output| output.send(packet.clone()))
            .collect()
    }

    pub fn stats(&self) -> Vec<OutputStats> {
        self.outputs
            .iter()
            .map(|output| output.stats.snapshot(output.id, output.queued()))
            .collect()
    }

    pub fn stop(mut self) -> Vec<OutputStats> {
        for output in &mut self.outputs {
            liucast_log::debug!("stream", "stopping output {}", output.id);
            output.shutdown();
        }
        self.stats()
    }

    pub fn output_stats(&self, id: u64) -> Option<OutputStats> {
        self.outputs
            .iter()
            .find(|output| output.id == id)
            .map(|output| output.stats.snapshot(id, output.queued()))
    }

    pub fn reconnect(&mut self, id: u64) -> Result<(), StreamError> {
        liucast_log::debug!("stream", "reconnect requested for output {id}");
        let output = self
            .outputs
            .iter()
            .find(|output| output.id == id)
            .ok_or(StreamError::UnknownOutput(id))?;
        let queue = output
            .queue
            .as_ref()
            .ok_or(StreamError::UnknownOutput(id))?;
        queue
            .push_reconnect()
            .map_err(|_| StreamError::UnknownOutput(id))
    }
}

impl Drop for MultiStream {
    fn drop(&mut self) {
        for output in &mut self.outputs {
            output.shutdown();
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StreamError {
    InvalidConfig(String),
    UnknownOutput(u64),
    Frame(String),
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(f, "invalid stream configuration: {message}"),
            Self::UnknownOutput(id) => write!(f, "unknown output {id}"),
            Self::Frame(message) => write!(f, "frame conversion error: {message}"),
        }
    }
}

impl std::error::Error for StreamError {}

// TODO(opt-hw): scaling now runs through `liucast-video` (bilinear SIMD in
// next phase, see its `TODO(opt-hw)` notes). Once profiling confirms it
// dominates, replace the separable CPU path with GPU shaders / DMA-BUF
// zero-copy texture import so the composed frame never returns to system
// memory.
pub fn scale_rgba(
    frame: &RawVideoFrame,
    target_width: u32,
    target_height: u32,
    mode: ScaleMode,
) -> Result<RawVideoFrame, StreamError> {
    let fit = match mode {
        ScaleMode::Fill => liucast_video::FitMode::Fill,
        ScaleMode::Fit => liucast_video::FitMode::Fit,
        ScaleMode::Stretch => liucast_video::FitMode::Stretch,
    };
    liucast_video::scale_frame(
        frame,
        target_width,
        target_height,
        fit,
        liucast_video::ScaleFilter::Bilinear,
    )
    .map_err(|error| StreamError::Frame(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_codec::PixelFormat;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Condvar;

    struct CollectSink {
        packets: Arc<Mutex<Vec<EncodedPacket>>>,
    }

    impl PacketSink for CollectSink {
        fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
            self.packets.lock().unwrap().push(packet.clone());
            Ok(())
        }
    }

    struct BlockingSink {
        entered: Arc<(Mutex<bool>, Condvar)>,
        release: Arc<(Mutex<bool>, Condvar)>,
        packets: Arc<Mutex<Vec<EncodedPacket>>>,
    }

    impl PacketSink for BlockingSink {
        fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
            let (lock, cv) = &*self.entered;
            *lock.lock().unwrap() = true;
            cv.notify_all();
            let (release_lock, release_cv) = &*self.release;
            let mut released = release_lock.lock().unwrap();
            while !*released {
                released = release_cv.wait(released).unwrap();
            }
            drop(released);
            self.packets.lock().unwrap().push(packet.clone());
            Ok(())
        }
    }

    struct FlakySink {
        failures: Arc<AtomicUsize>,
        reconnects: Arc<AtomicUsize>,
        sent: Arc<AtomicUsize>,
    }

    impl PacketSink for FlakySink {
        fn send(&mut self, _packet: &EncodedPacket) -> Result<(), SinkError> {
            if self
                .failures
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |value| {
                    value.checked_sub(1)
                })
                .is_ok()
            {
                return Err(SinkError::retryable("injected disconnect"));
            }
            self.sent.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn reconnect(&mut self) -> Result<(), SinkError> {
            self.reconnects.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    fn packet(track_id: u64, pts: i64) -> EncodedPacket {
        EncodedPacket::new(
            Codec::Video(liucast_codec::VideoCodec::H264),
            pts,
            vec![1; 128],
        )
        .with_track(track_id)
        .with_timebase(1, 90_000)
        .with_keyframe(true)
    }

    fn frame(track_id: u64, pts: i64, keyframe: bool) -> EncodedPacket {
        packet(track_id, pts).with_keyframe(keyframe)
    }

    fn audio_packet(track_id: u64, pts: i64) -> EncodedPacket {
        EncodedPacket::new(
            Codec::Audio(liucast_codec::AudioCodec::AacLc),
            pts,
            vec![2; 64],
        )
        .with_track(track_id)
        .with_timebase(1, 48_000)
        .with_keyframe(true)
    }

    #[test]
    fn double_canvas_scaling_supports_landscape_and_portrait() {
        let source = RawVideoFrame {
            width: 1920,
            height: 1080,
            format: PixelFormat::Rgba8,
            stride: 1920 * 4,
            pts: 10,
            dts: 10,
            timebase_num: 1,
            timebase_den: 60,
            data: vec![9; 1920 * 1080 * 4],
        };
        let portrait = scale_rgba(&source, 1080, 1920, ScaleMode::Fill).unwrap();
        assert_eq!((portrait.width, portrait.height), (1080, 1920));
        assert_eq!(portrait.stride, 1080 * 4);
        assert_eq!(portrait.data.len(), 1080 * 1920 * 4);
        assert_eq!(portrait.pts, source.pts);
        let fit = scale_rgba(&source, 1080, 1920, ScaleMode::Fit).unwrap();
        assert_eq!((fit.width, fit.height), (1080, 1920));
    }

    #[test]
    fn add_and_stop_output_keeps_the_original_sink_receiving() {
        let first = Arc::new(Mutex::new(Vec::new()));
        let second = Arc::new(Mutex::new(Vec::new()));
        let mut stream = MultiStream::start(vec![(
            OutputConfig::new(1, "file", Canvas::landscape_1080p60()),
            Box::new(CollectSink {
                packets: Arc::clone(&first),
            }),
        )])
        .unwrap();
        let mut extra = OutputConfig::new(2, "rtmps", Canvas::landscape_1080p60());
        extra.transport = TransportKind::Rtmps;
        extra.drop_policy = DropPolicy::DropOldest;
        stream
            .add_output(
                extra,
                Box::new(CollectSink {
                    packets: Arc::clone(&second),
                }),
            )
            .unwrap();
        stream.broadcast(&frame(1, 0, true));
        thread::sleep(Duration::from_millis(30));
        assert_eq!(first.lock().unwrap().len(), 1);
        assert_eq!(second.lock().unwrap().len(), 1);
        stream.stop_output(2).unwrap();
        stream.broadcast(&frame(1, 33, false));
        thread::sleep(Duration::from_millis(30));
        assert_eq!(first.lock().unwrap().len(), 2);
        assert_eq!(second.lock().unwrap().len(), 1);
        stream.stop();
    }

    #[test]
    fn two_outputs_have_independent_canvases_and_both_receive_packets() {
        let first_packets = Arc::new(Mutex::new(Vec::new()));
        let second_packets = Arc::new(Mutex::new(Vec::new()));
        let mut outputs = vec![
            (
                OutputConfig::new(1, "Twitch 16:9", Canvas::landscape_1080p60()),
                Box::new(CollectSink {
                    packets: Arc::clone(&first_packets),
                }) as Box<dyn PacketSink>,
            ),
            (
                OutputConfig::new(2, "TikTok 9:16", Canvas::portrait_1080x1920_60()),
                Box::new(CollectSink {
                    packets: Arc::clone(&second_packets),
                }) as Box<dyn PacketSink>,
            ),
        ];
        outputs[0].0.video_bitrate_kbps = 6_000;
        outputs[0].0.audio_bitrate_bps = 160_000;
        outputs[1].0.canvas.fps = 30;
        outputs[1].0.video_bitrate_kbps = 3_500;
        outputs[1].0.audio_bitrate_bps = 128_000;
        assert_eq!(outputs[0].0.canvas.fps, 60);
        assert_eq!(outputs[1].0.canvas.fps, 30);
        let mut stream = MultiStream::start(outputs).unwrap();
        for pts in 0..5 {
            let results = stream.broadcast(&packet(1, pts));
            assert!(results.iter().all(|result| result.accepted));
        }
        wait_for(|| stream.stats().iter().all(|stats| stats.packets_sent == 5));
        assert_eq!(first_packets.lock().unwrap().len(), 5);
        assert_eq!(second_packets.lock().unwrap().len(), 5);
        let stats = stream.stats();
        assert_eq!(stats[0].id, 1);
        assert_eq!(stats[1].id, 2);
    }

    #[test]
    fn slow_output_does_not_block_the_other_output() {
        let entered = Arc::new((Mutex::new(false), Condvar::new()));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let slow_packets = Arc::new(Mutex::new(Vec::new()));
        let fast_packets = Arc::new(Mutex::new(Vec::new()));
        let mut slow_config = OutputConfig::new(1, "slow", Canvas::landscape_1080p60());
        slow_config.queue_capacity = 1;
        let mut fast_config = OutputConfig::new(2, "fast", Canvas::portrait_1080x1920_60());
        fast_config.queue_capacity = 64;
        let mut stream = MultiStream::start(vec![
            (
                slow_config,
                Box::new(BlockingSink {
                    entered: Arc::clone(&entered),
                    release: Arc::clone(&release),
                    packets: Arc::clone(&slow_packets),
                }),
            ),
            (
                fast_config,
                Box::new(CollectSink {
                    packets: Arc::clone(&fast_packets),
                }),
            ),
        ])
        .unwrap();
        let _ = stream.broadcast(&packet(1, 0));
        let (lock, cv) = &*entered;
        let mut seen = lock.lock().unwrap();
        while !*seen {
            seen = cv.wait(seen).unwrap();
        }
        drop(seen);
        for pts in 1..20 {
            let _ = stream.broadcast(&packet(1, pts));
        }
        thread::sleep(Duration::from_millis(100));
        let (release_lock, release_cv) = &*release;
        *release_lock.lock().unwrap() = true;
        release_cv.notify_all();
        wait_for(|| fast_packets.lock().unwrap().len() == 20);
        let slow_stats = stream.output_stats(1).unwrap();
        assert!(slow_stats.packets_dropped > 0);
        assert_eq!(
            slow_stats.drop_reasons.queue_full,
            slow_stats.packets_dropped
        );
        assert_eq!(slow_stats.drop_reasons.awaiting_keyframe, 0);
        assert_eq!(slow_stats.drop_reasons.total(), slow_stats.packets_dropped);
        assert_eq!(fast_packets.lock().unwrap().len(), 20);
    }

    #[test]
    fn eviction_gap_belongs_to_the_next_queued_packet_not_an_inflight_one() {
        let queue = OutputQueue::new(2);
        let push = |pts, key| queue.push_packet(frame(1, pts, key), DropPolicy::DropOldest);
        assert!(matches!(
            push(0, true),
            PushOutcome::Accepted { evicted_packets: 0 }
        ));
        let inflight = queue.pop_blocking().unwrap();
        queue.push_reconnect().unwrap();
        push(1, false);
        push(2, true); // displaces the reconnect command, not media
        push(3, false); // displaces frame 1; frame 2 is the recovery keyframe
        assert!(matches!(inflight, (WorkerCommand::Packet(packet), false) if packet.pts == 0));
        assert!(
            matches!(queue.pop_blocking(), Some((WorkerCommand::Packet(packet), true)) if packet.pts == 2 && is_valid_keyframe(&packet))
        );
        assert!(
            matches!(queue.pop_blocking(), Some((WorkerCommand::Packet(packet), false)) if packet.pts == 3)
        );
    }

    #[test]
    fn drop_oldest_evicts_old_frames_and_resumes_only_at_keyframe() {
        let entered = Arc::new((Mutex::new(false), Condvar::new()));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let slow_packets = Arc::new(Mutex::new(Vec::new()));
        let fast_packets = Arc::new(Mutex::new(Vec::new()));
        let mut slow_config = OutputConfig::new(1, "slow 16:9", Canvas::landscape_1080p60());
        slow_config.queue_capacity = 1;
        slow_config.drop_policy = DropPolicy::DropOldest;
        let mut fast_config = OutputConfig::new(2, "fast 9:16", Canvas::portrait_1080x1920_60());
        fast_config.canvas.fps = 30;
        fast_config.queue_capacity = 64;
        let mut stream = MultiStream::start(vec![
            (
                slow_config,
                Box::new(BlockingSink {
                    entered: Arc::clone(&entered),
                    release: Arc::clone(&release),
                    packets: Arc::clone(&slow_packets),
                }),
            ),
            (
                fast_config,
                Box::new(CollectSink {
                    packets: Arc::clone(&fast_packets),
                }),
            ),
        ])
        .unwrap();

        // Keyframe 0 blocks inside the slow sink while the fast output runs.
        assert!(stream.broadcast(&frame(1, 0, true))[0].accepted);
        {
            let (lock, cv) = &*entered;
            let mut seen = lock.lock().unwrap();
            while !*seen {
                seen = cv.wait(seen).unwrap();
            }
        }
        // Overflow the capacity-1 slow queue: every push evicts the oldest
        // packet, including the keyframe at pts=7, an audio frame and pts=8.
        for pts in 1..=6 {
            assert!(stream.broadcast(&frame(1, pts, false))[0].accepted);
        }
        assert!(stream.broadcast(&frame(1, 7, true))[0].accepted);
        assert!(stream.broadcast(&audio_packet(2, 7_500))[0].accepted);
        assert!(stream.broadcast(&frame(1, 8, false))[0].accepted);

        // The fast output never blocks: all 10 broadcasts arrived already.
        wait_for(|| fast_packets.lock().unwrap().len() == 10);
        let slow_stats = stream.output_stats(1).unwrap();
        assert_eq!(slow_stats.drop_reasons.queue_full, 8);
        assert_eq!(slow_stats.packets_dropped, 8);
        assert_eq!(slow_stats.drop_reasons.total(), 8);

        // Release the slow sink: queued pts=8 is not a keyframe, so it is
        // dropped and the worker waits for a valid keyframe.
        let (release_lock, release_cv) = &*release;
        *release_lock.lock().unwrap() = true;
        release_cv.notify_all();
        wait_for(|| {
            let stats = stream.output_stats(1).unwrap();
            stats.awaiting_keyframe
                && stats.resyncs == 1
                && stats.queued == 0
                && stats.drop_reasons.awaiting_keyframe == 1
        });
        assert_eq!(slow_packets.lock().unwrap().len(), 1);

        // Resync on keyframe 20, then deliver the rest of the new GOP.
        wait_for(|| stream.output_stats(1).unwrap().queued == 0);
        assert!(stream.broadcast(&frame(1, 20, true))[0].accepted);
        wait_for(|| {
            let stats = stream.output_stats(1).unwrap();
            stats.packets_sent == 2 && !stats.awaiting_keyframe
        });
        for (index, next) in [
            frame(1, 21, false),
            frame(1, 22, false),
            audio_packet(2, 21_000),
            frame(1, 23, false),
        ]
        .into_iter()
        .enumerate()
        {
            wait_for(|| stream.output_stats(1).unwrap().queued == 0);
            assert!(stream.broadcast(&next)[0].accepted);
            let expected_sent = 3 + index as u64;
            wait_for(|| stream.output_stats(1).unwrap().packets_sent == expected_sent);
        }

        // The slow output resumed exactly on the keyframe and never delivered
        // any of the evicted or skipped packets.
        let delivered = slow_packets.lock().unwrap();
        let delivered_pts: Vec<i64> = delivered.iter().map(|packet| packet.pts).collect();
        assert_eq!(delivered_pts, vec![0, 20, 21, 22, 21_000, 23]);
        assert!(delivered[1].keyframe);
        assert!(delivered[1].codec.is_video());
        drop(delivered);

        let slow_stats = stream.output_stats(1).unwrap();
        assert_eq!(slow_stats.drop_reasons.queue_full, 8);
        assert_eq!(slow_stats.drop_reasons.awaiting_keyframe, 1);
        assert_eq!(slow_stats.drop_reasons.total(), slow_stats.packets_dropped);
        assert_eq!(
            slow_stats.drop_reasons.count(DropReason::AwaitingKeyframe),
            1
        );
        assert_eq!(slow_stats.resyncs, 1);
        assert!(!slow_stats.awaiting_keyframe);
        assert_eq!(slow_stats.packets_sent, 6);

        wait_for(|| stream.output_stats(2).unwrap().packets_sent == 15);
        let fast_stats = stream.output_stats(2).unwrap();
        assert_eq!(fast_stats.packets_dropped, 0);
        assert_eq!(fast_stats.drop_reasons.total(), 0);
        assert_eq!(fast_stats.packets_sent, 15);
    }

    #[test]
    fn drop_oldest_delivers_every_frame_without_congestion() {
        let packets = Arc::new(Mutex::new(Vec::new()));
        let mut config = OutputConfig::new(1, "smooth", Canvas::landscape_1080p60());
        config.drop_policy = DropPolicy::DropOldest;
        config.queue_capacity = 8;
        let mut stream = MultiStream::start(vec![(
            config,
            Box::new(CollectSink {
                packets: Arc::clone(&packets),
            }),
        )])
        .unwrap();
        for pts in 0..12 {
            wait_for(|| stream.output_stats(1).unwrap().queued == 0);
            assert!(stream.broadcast(&frame(1, pts, pts == 0))[0].accepted);
        }
        wait_for(|| stream.output_stats(1).unwrap().packets_sent == 12);
        let sent_pts: Vec<i64> = packets.lock().unwrap().iter().map(|p| p.pts).collect();
        assert_eq!(sent_pts, (0..12).collect::<Vec<_>>());
        let stats = stream.output_stats(1).unwrap();
        assert_eq!(stats.packets_dropped, 0);
        assert_eq!(stats.resyncs, 0);
        assert!(!stats.awaiting_keyframe);
    }

    #[test]
    fn fatal_sink_failure_records_drop_reason() {
        struct FatalSink;

        impl PacketSink for FatalSink {
            fn send(&mut self, _packet: &EncodedPacket) -> Result<(), SinkError> {
                Err(SinkError::fatal("sink rejected"))
            }
        }

        let mut config = OutputConfig::new(1, "fatal", Canvas::landscape_1080p60());
        config.reconnect.max_attempts = 0;
        let mut stream = MultiStream::start(vec![(config, Box::new(FatalSink))]).unwrap();
        assert!(stream.broadcast(&frame(1, 0, true))[0].accepted);
        wait_for(|| stream.output_stats(1).unwrap().packets_dropped == 1);
        let stats = stream.output_stats(1).unwrap();
        assert_eq!(stats.drop_reasons.sink_failed, 1);
        assert_eq!(stats.drop_reasons.total(), 1);
        assert_eq!(stats.last_error.as_deref(), Some("sink rejected"));
    }

    #[test]
    fn dead_worker_counts_closed_drops() {
        struct PanicSink;

        impl PacketSink for PanicSink {
            fn send(&mut self, _packet: &EncodedPacket) -> Result<(), SinkError> {
                panic!("sink panic");
            }
        }

        let mut config = OutputConfig::new(1, "dead", Canvas::landscape_1080p60());
        config.queue_capacity = 2;
        let mut stream = MultiStream::start(vec![(config, Box::new(PanicSink))]).unwrap();
        let _ = stream.broadcast(&frame(1, 0, true));
        wait_for(|| {
            stream.broadcast(&frame(1, 1, false))[0].reason.as_deref()
                == Some("output worker is disconnected")
        });
        let stats = stream.output_stats(1).unwrap();
        assert!(stats.drop_reasons.output_closed >= 1);
        assert_eq!(stats.packets_dropped, stats.drop_reasons.total());
    }

    #[test]
    fn retryable_failure_reconnects_and_resends_packet() {
        let failures = Arc::new(AtomicUsize::new(1));
        let reconnects = Arc::new(AtomicUsize::new(0));
        let sent = Arc::new(AtomicUsize::new(0));
        let mut config = OutputConfig::new(1, "flaky", Canvas::landscape_1080p60());
        config.reconnect = ReconnectPolicy {
            max_attempts: 2,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(2),
        };
        let mut stream = MultiStream::start(vec![(
            config,
            Box::new(FlakySink {
                failures: Arc::clone(&failures),
                reconnects: Arc::clone(&reconnects),
                sent: Arc::clone(&sent),
            }),
        )])
        .unwrap();
        let _ = stream.broadcast(&packet(1, 0));
        wait_for(|| sent.load(Ordering::SeqCst) == 1);
        assert_eq!(reconnects.load(Ordering::SeqCst), 1);
        assert_eq!(stream.output_stats(1).unwrap().reconnects, 1);
    }

    #[test]
    fn network_loss_skips_audio_and_delta_until_reconnect_at_keyframe() {
        struct Network {
            attempts: Arc<Mutex<Vec<i64>>>,
            reconnects: Arc<AtomicUsize>,
        }
        impl PacketSink for Network {
            fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
                self.attempts.lock().unwrap().push(packet.pts);
                if packet.pts == 10 {
                    Err(SinkError::retryable("link down"))
                } else {
                    Ok(())
                }
            }
            fn reconnect(&mut self) -> Result<(), SinkError> {
                if self.reconnects.fetch_add(1, Ordering::SeqCst) == 0 {
                    Err(SinkError::retryable("still offline"))
                } else {
                    Ok(())
                }
            }
        }
        let attempts = Arc::new(Mutex::new(Vec::new()));
        let reconnects = Arc::new(AtomicUsize::new(0));
        let mut config = OutputConfig::new(1, "network", Canvas::landscape_1080p60());
        config.drop_policy = DropPolicy::DropOldest;
        config.reconnect.max_attempts = 1;
        config.reconnect.initial_delay = Duration::from_millis(1);
        config.reconnect.max_delay = Duration::from_millis(2);
        let mut stream = MultiStream::start(vec![(
            config,
            Box::new(Network {
                attempts: attempts.clone(),
                reconnects: reconnects.clone(),
            }),
        )])
        .unwrap();
        for packet in [
            frame(1, 0, true),
            frame(1, 10, false),
            audio_packet(2, 11),
            frame(1, 12, false),
            frame(1, 20, true),
            frame(1, 30, true),
            frame(1, 31, false),
        ] {
            assert!(stream.broadcast(&packet)[0].accepted);
        }
        wait_for(|| stream.output_stats(1).unwrap().packets_sent == 3);
        let stats = stream.output_stats(1).unwrap();
        assert_eq!(*attempts.lock().unwrap(), [0, 10, 30, 31]);
        assert_eq!(reconnects.load(Ordering::SeqCst), 2);
        assert_eq!(stats.drop_reasons.awaiting_keyframe, 2);
        assert_eq!(stats.drop_reasons.sink_failed, 2);
        assert_eq!(stats.resyncs, 1);
        assert!(!stats.awaiting_keyframe);
    }

    #[test]
    fn delivery_evidence_does_not_combine_media_across_connections() {
        struct Link;
        impl PacketSink for Link {
            fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
                if packet.pts == 10 {
                    Err(SinkError::retryable("link down"))
                } else {
                    Ok(())
                }
            }
            fn reconnect(&mut self) -> Result<(), SinkError> {
                Ok(())
            }
        }
        let mut config = OutputConfig::new(1, "network", Canvas::landscape_1080p60());
        config.reconnect.initial_delay = Duration::ZERO;
        let mut stream = MultiStream::start(vec![(config, Box::new(Link))]).unwrap();
        for packet in [audio_packet(2, 0), frame(1, 10, false), frame(1, 20, true)] {
            assert!(stream.broadcast(&packet)[0].accepted);
        }
        wait_for(|| stream.output_stats(1).unwrap().packets_sent == 2);
        let stats = stream.output_stats(1).unwrap();
        assert_eq!(
            (
                stats.audio_packets_sent,
                stats.video_packets_sent,
                stats.reconnects
            ),
            (1, 1, 1)
        );
        assert!(!stats.sent_av_on_same_connection);
        assert!(stream.broadcast(&audio_packet(2, 21))[0].accepted);
        assert!(stream.stop()[0].sent_av_on_same_connection);
    }

    #[test]
    fn fatal_reconnect_blocks_automatic_attempts_until_manual_recovery() {
        struct Network(Arc<AtomicUsize>);
        impl PacketSink for Network {
            fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
                if packet.pts == 10 {
                    Err(SinkError::retryable("link down"))
                } else {
                    Ok(())
                }
            }
            fn reconnect(&mut self) -> Result<(), SinkError> {
                if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                    Err(SinkError::fatal("configuration rejected"))
                } else {
                    Ok(())
                }
            }
        }
        let reconnects = Arc::new(AtomicUsize::new(0));
        let mut config = OutputConfig::new(1, "network", Canvas::landscape_1080p60());
        config.reconnect.initial_delay = Duration::ZERO;
        let mut stream =
            MultiStream::start(vec![(config, Box::new(Network(reconnects.clone())))]).unwrap();
        for pts in [0, 10, 20] {
            assert!(stream.broadcast(&frame(1, pts, true))[0].accepted);
        }
        wait_for(|| stream.output_stats(1).unwrap().drop_reasons.sink_failed == 2);
        assert_eq!(reconnects.load(Ordering::SeqCst), 1);
        stream.reconnect(1).unwrap();
        assert!(stream.broadcast(&frame(1, 21, false))[0].accepted);
        assert!(stream.broadcast(&frame(1, 30, true))[0].accepted);
        wait_for(|| stream.output_stats(1).unwrap().packets_sent == 2);
        assert_eq!(reconnects.load(Ordering::SeqCst), 2);
        assert_eq!(
            stream
                .output_stats(1)
                .unwrap()
                .drop_reasons
                .awaiting_keyframe,
            1
        );
    }

    #[test]
    fn synthetic_raw_video_is_blocked_for_external_outputs_by_default() {
        let mut config = OutputConfig::new(1, "external", Canvas::landscape_1080p60());
        config.video_codec = Codec::Video(liucast_codec::VideoCodec::RawRgba);
        let error = match MultiStream::start(vec![(
            config.clone(),
            Box::new(CollectSink {
                packets: Arc::new(Mutex::new(Vec::new())),
            }),
        )]) {
            Ok(_) => panic!("RAW external output should be blocked"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("RAW/synthetic"));

        // Explicit test override allows fake external sinks.
        config.allow_synthetic = true;
        let packets = Arc::new(Mutex::new(Vec::new()));
        let mut stream = MultiStream::start(vec![(
            config,
            Box::new(CollectSink {
                packets: Arc::clone(&packets),
            }),
        )])
        .unwrap();
        let raw = EncodedPacket::new(
            Codec::Video(liucast_codec::VideoCodec::RawRgba),
            0,
            vec![7; 16],
        )
        .with_track(1)
        .with_keyframe(true);
        assert!(stream.broadcast(&raw)[0].accepted);
        wait_for(|| packets.lock().unwrap().len() == 1);
        let stats = stream.stop();
        assert_eq!(stats[0].drop_reasons.synthetic_blocked, 0);

        // Even a misconfigured H.264 output blocks RAW packets at runtime.
        let mut misconfigured = OutputConfig::new(2, "external-h264", Canvas::landscape_1080p60());
        misconfigured.video_codec = Codec::Video(liucast_codec::VideoCodec::H264);
        let mut stream = MultiStream::start(vec![(
            misconfigured,
            Box::new(CollectSink {
                packets: Arc::new(Mutex::new(Vec::new())),
            }),
        )])
        .unwrap();
        let result = &stream.broadcast(&raw)[0];
        assert!(!result.accepted);
        assert!(result
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("allow-synthetic"));
        let stats = stream.stop();
        assert_eq!(stats[0].drop_reasons.synthetic_blocked, 1);
        assert_eq!(stats[0].drop_reasons.total(), 1);

        // File destinations remain local and accept RAW without the flag.
        let mut local = OutputConfig::new(3, "local", Canvas::landscape_1080p60());
        local.transport = TransportKind::File;
        local.video_codec = Codec::Video(liucast_codec::VideoCodec::RawRgba);
        let files = Arc::new(Mutex::new(Vec::new()));
        let mut stream = MultiStream::start(vec![(
            local,
            Box::new(CollectSink {
                packets: Arc::clone(&files),
            }),
        )])
        .unwrap();
        assert!(stream.broadcast(&raw)[0].accepted);
        wait_for(|| files.lock().unwrap().len() == 1);
        let stats = stream.stop();
        assert_eq!(stats[0].drop_reasons.total(), 0);
    }

    fn wait_for(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !condition() {
            assert!(Instant::now() < deadline, "condition timed out");
            thread::sleep(Duration::from_millis(5));
        }
    }
}
