use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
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
    DropNewest,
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
        }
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
    pub reconnects: u64,
    pub bitrate_bps: u64,
    pub last_error: Option<String>,
}

struct SharedStats {
    connected: AtomicBool,
    queued: AtomicU64,
    packets_sent: AtomicU64,
    bytes_sent: AtomicU64,
    packets_dropped: AtomicU64,
    reconnects: AtomicU64,
    last_error: Mutex<Option<String>>,
    started: Instant,
}

impl SharedStats {
    fn new() -> Self {
        Self {
            connected: AtomicBool::new(false),
            queued: AtomicU64::new(0),
            packets_sent: AtomicU64::new(0),
            bytes_sent: AtomicU64::new(0),
            packets_dropped: AtomicU64::new(0),
            reconnects: AtomicU64::new(0),
            last_error: Mutex::new(None),
            started: Instant::now(),
        }
    }

    fn snapshot(&self, id: u64) -> OutputStats {
        let bytes = self.bytes_sent.load(Ordering::Relaxed);
        let elapsed = self.started.elapsed().as_secs_f64().max(0.001);
        OutputStats {
            id,
            connected: self.connected.load(Ordering::Relaxed),
            queued: self.queued.load(Ordering::Relaxed),
            packets_sent: self.packets_sent.load(Ordering::Relaxed),
            bytes_sent: bytes,
            packets_dropped: self.packets_dropped.load(Ordering::Relaxed),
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
    Shutdown,
}

struct OutputHandle {
    id: u64,
    sender: Option<SyncSender<WorkerCommand>>,
    stats: Arc<SharedStats>,
    worker: Option<JoinHandle<()>>,
}

impl OutputHandle {
    fn send(&self, packet: EncodedPacket) -> OutputSendResult {
        let Some(sender) = &self.sender else {
            return OutputSendResult {
                output_id: self.id,
                accepted: false,
                reason: Some("output is closed".into()),
            };
        };
        self.stats.queued.fetch_add(1, Ordering::Relaxed);
        match sender.try_send(WorkerCommand::Packet(packet)) {
            Ok(()) => OutputSendResult {
                output_id: self.id,
                accepted: true,
                reason: None,
            },
            Err(TrySendError::Full(_)) => {
                self.stats.queued.fetch_sub(1, Ordering::Relaxed);
                self.stats.packets_dropped.fetch_add(1, Ordering::Relaxed);
                OutputSendResult {
                    output_id: self.id,
                    accepted: false,
                    reason: Some("output queue is full".into()),
                }
            }
            Err(TrySendError::Disconnected(_)) => {
                self.stats.queued.fetch_sub(1, Ordering::Relaxed);
                self.stats.packets_dropped.fetch_add(1, Ordering::Relaxed);
                OutputSendResult {
                    output_id: self.id,
                    accepted: false,
                    reason: Some("output worker is disconnected".into()),
                }
            }
        }
    }

    fn shutdown(&mut self) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.try_send(WorkerCommand::Shutdown);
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
            let (sender, receiver) = sync_channel(config.queue_capacity);
            let stats = Arc::new(SharedStats::new());
            let worker_stats = Arc::clone(&stats);
            let output_id = config.id;
            let policy = config.reconnect.clone();
            let worker = thread::spawn(move || {
                let mut sink = sink;
                let mut backoff_attempt = 0_u32;
                while let Ok(command) = receiver.recv() {
                    match command {
                        WorkerCommand::Packet(packet) => {
                            worker_stats.queued.fetch_sub(1, Ordering::Relaxed);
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
                            if !delivered {
                                worker_stats.packets_dropped.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        WorkerCommand::Reconnect => {
                            let _ = sink.reconnect();
                            worker_stats.reconnects.fetch_add(1, Ordering::Relaxed);
                        }
                        WorkerCommand::Shutdown => break,
                    }
                }
            });
            handles.push(OutputHandle {
                id: output_id,
                sender: Some(sender),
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
            .map(|output| output.stats.snapshot(output.id))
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
            .map(|output| output.stats.snapshot(id))
    }

    pub fn reconnect(&mut self, id: u64) -> Result<(), StreamError> {
        let output = self
            .outputs
            .iter()
            .find(|output| output.id == id)
            .ok_or(StreamError::UnknownOutput(id))?;
        let sender = output
            .sender
            .as_ref()
            .ok_or(StreamError::UnknownOutput(id))?;
        sender
            .try_send(WorkerCommand::Reconnect)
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
    }

    impl PacketSink for BlockingSink {
        fn send(&mut self, _packet: &EncodedPacket) -> Result<(), SinkError> {
            let (lock, cv) = &*self.entered;
            *lock.lock().unwrap() = true;
            cv.notify_all();
            let (release_lock, release_cv) = &*self.release;
            let mut released = release_lock.lock().unwrap();
            while !*released {
                released = release_cv.wait(released).unwrap();
            }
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
        assert!(stream.output_stats(1).unwrap().packets_dropped > 0);
        assert_eq!(fast_packets.lock().unwrap().len(), 20);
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

    fn wait_for(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !condition() {
            assert!(Instant::now() < deadline, "condition timed out");
            thread::sleep(Duration::from_millis(5));
        }
    }
}
