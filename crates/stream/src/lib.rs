use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use liucast_codec::{Codec, EncodedPacket, PixelFormat, RawVideoFrame};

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
        let mut delay = self.initial_delay;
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
    bytes_sent: AtomicU64,
    packets_dropped: AtomicU64,
    queue_full_drops: AtomicU64,
    awaiting_keyframe_drops: AtomicU64,
    sink_failed_drops: AtomicU64,
    output_closed_drops: AtomicU64,
    synthetic_blocked_drops: AtomicU64,
    reconnects: AtomicU64,
    resyncs: AtomicU64,
    needs_keyframe: AtomicBool,
    awaiting_keyframe: AtomicBool,
    last_error: Mutex<Option<String>>,
    started: Instant,
}

impl SharedStats {
    fn new() -> Self {
        Self {
            connected: AtomicBool::new(false),
            packets_sent: AtomicU64::new(0),
            bytes_sent: AtomicU64::new(0),
            packets_dropped: AtomicU64::new(0),
            queue_full_drops: AtomicU64::new(0),
            awaiting_keyframe_drops: AtomicU64::new(0),
            sink_failed_drops: AtomicU64::new(0),
            output_closed_drops: AtomicU64::new(0),
            synthetic_blocked_drops: AtomicU64::new(0),
            reconnects: AtomicU64::new(0),
            resyncs: AtomicU64::new(0),
            needs_keyframe: AtomicBool::new(false),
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

    fn pop_blocking(&self) -> Option<WorkerCommand> {
        let mut state = self.state.lock().unwrap();
        loop {
            if let Some(command) = state.commands.pop_front() {
                return Some(command);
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
                    self.stats.needs_keyframe.store(true, Ordering::Release);
                }
                OutputSendResult {
                    output_id: self.id,
                    accepted: true,
                    reason: None,
                }
            }
            PushOutcome::Full => {
                self.stats.record_drop(DropReason::QueueFull);
                OutputSendResult {
                    output_id: self.id,
                    accepted: false,
                    reason: Some("output queue is full".into()),
                }
            }
            PushOutcome::Closed => {
                self.stats.record_drop(DropReason::OutputClosed);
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
            let worker = thread::spawn(move || {
                let _closer = CloseOnDrop(Arc::clone(&worker_queue));
                let mut sink = sink;
                let mut backoff_attempt = 0_u32;
                let mut awaiting_keyframe = false;
                while let Some(command) = worker_queue.pop_blocking() {
                    match command {
                        WorkerCommand::Packet(packet) => {
                            if worker_stats.needs_keyframe.swap(false, Ordering::AcqRel)
                                && !awaiting_keyframe
                            {
                                awaiting_keyframe = true;
                                worker_stats
                                    .awaiting_keyframe
                                    .store(true, Ordering::Release);
                                worker_stats.resyncs.fetch_add(1, Ordering::Relaxed);
                            }
                            if awaiting_keyframe && !is_valid_keyframe(&packet) {
                                worker_stats.record_drop(DropReason::AwaitingKeyframe);
                                continue;
                            }
                            let mut delivered = false;
                            let mut attempts = 0;
                            loop {
                                match sink.send(&packet) {
                                    Ok(()) => {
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
                                        worker_stats.connected.store(false, Ordering::Relaxed);
                                        worker_stats.set_error(error.message.clone());
                                        if !error.retryable || attempts >= policy.max_attempts {
                                            break;
                                        }
                                        let delay = policy.delay_for(backoff_attempt);
                                        backoff_attempt = backoff_attempt.saturating_add(1);
                                        attempts += 1;
                                        thread::sleep(delay);
                                        match sink.reconnect() {
                                            Ok(()) => {
                                                worker_stats
                                                    .reconnects
                                                    .fetch_add(1, Ordering::Relaxed);
                                                continue;
                                            }
                                            Err(reconnect_error) => {
                                                worker_stats.set_error(reconnect_error.message);
                                            }
                                        }
                                    }
                                }
                            }
                            if delivered {
                                if awaiting_keyframe {
                                    awaiting_keyframe = false;
                                    worker_stats
                                        .awaiting_keyframe
                                        .store(false, Ordering::Release);
                                }
                            } else {
                                worker_stats.record_drop(DropReason::SinkFailed);
                            }
                        }
                        WorkerCommand::Reconnect => {
                            let _ = sink.reconnect();
                            worker_stats.reconnects.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            });
            handles.push(OutputHandle {
                id: output_id,
                drop_policy: config.drop_policy,
                external,
                allow_synthetic: config.allow_synthetic,
                queue: Some(queue),
                stats,
                worker: Some(worker),
            });
        }
        Ok(Self { outputs: handles })
    }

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

// TODO(opt-hw): this scalar RGBA scaler is the reference path. Replace it with
// libyuv-style SIMD kernels or GPU shaders, including color conversion and
// zero-copy texture import, once profiling confirms it dominates.
pub fn scale_rgba(
    frame: &RawVideoFrame,
    target_width: u32,
    target_height: u32,
    mode: ScaleMode,
) -> Result<RawVideoFrame, StreamError> {
    if frame.width == 0 || frame.height == 0 || target_width == 0 || target_height == 0 {
        return Err(StreamError::Frame("dimensions must be non-zero".into()));
    }
    if frame.format != PixelFormat::Rgba8 && frame.format != PixelFormat::Bgra8 {
        return Err(StreamError::Frame(
            "reference scaler requires RGBA8 or BGRA8 input".into(),
        ));
    }
    if frame.stride < frame.width as usize * 4 {
        return Err(StreamError::Frame("source stride is too small".into()));
    }
    let source_width = frame.width as usize;
    let source_height = frame.height as usize;
    let target_width = target_width as usize;
    let target_height = target_height as usize;
    let (
        crop_x,
        crop_y,
        crop_width,
        crop_height,
        content_width,
        content_height,
        offset_x,
        offset_y,
    ) = match mode {
        ScaleMode::Stretch => (
            0,
            0,
            source_width,
            source_height,
            target_width,
            target_height,
            0,
            0,
        ),
        ScaleMode::Fill => {
            let source_aspect = source_width as f64 / source_height as f64;
            let target_aspect = target_width as f64 / target_height as f64;
            if source_aspect > target_aspect {
                let crop_width = (source_height as f64 * target_aspect).round() as usize;
                (
                    (source_width - crop_width) / 2,
                    0,
                    crop_width,
                    source_height,
                    target_width,
                    target_height,
                    0,
                    0,
                )
            } else {
                let crop_height = (source_width as f64 / target_aspect).round() as usize;
                (
                    0,
                    (source_height - crop_height) / 2,
                    source_width,
                    crop_height,
                    target_width,
                    target_height,
                    0,
                    0,
                )
            }
        }
        ScaleMode::Fit => {
            let scale = (target_width as f64 / source_width as f64)
                .min(target_height as f64 / source_height as f64);
            let content_width = (source_width as f64 * scale).round().max(1.0) as usize;
            let content_height = (source_height as f64 * scale).round().max(1.0) as usize;
            (
                0,
                0,
                source_width,
                source_height,
                content_width,
                content_height,
                (target_width - content_width) / 2,
                (target_height - content_height) / 2,
            )
        }
    };
    let mut output = vec![0_u8; target_width * target_height * 4];
    for y in 0..content_height {
        let source_y = crop_y + (y * crop_height / content_height).min(crop_height - 1);
        for x in 0..content_width {
            let source_x = crop_x + (x * crop_width / content_width).min(crop_width - 1);
            let source_offset = source_y * frame.stride + source_x * 4;
            let target_offset = ((y + offset_y) * target_width + (x + offset_x)) * 4;
            output[target_offset..target_offset + 4]
                .copy_from_slice(&frame.data[source_offset..source_offset + 4]);
        }
    }
    Ok(RawVideoFrame {
        width: target_width as u32,
        height: target_height as u32,
        format: frame.format,
        stride: target_width * 4,
        pts: frame.pts,
        dts: frame.dts,
        timebase_num: frame.timebase_num,
        timebase_den: frame.timebase_den,
        data: output,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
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
