use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use liucast_codec::{
    AudioCodec, BitstreamFormat, Codec, CodecConfig, EncodedPacket, FrameRate, VideoCodec,
    VideoParameters,
};
use liucast_container::TrackSpec;
use liucast_media::{EncodedRecordingConfig, PacketRecorder, RecordingContainer};
use liucast_mkv::parse_mkv;
use liucast_stream::{
    Canvas, DropPolicy, MultiStream, OutputConfig, PacketSink, ReconnectPolicy, SinkError,
    TransportKind,
};

struct CollectSink {
    packets: Arc<Mutex<Vec<EncodedPacket>>>,
}

impl PacketSink for CollectSink {
    fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
        self.packets
            .lock()
            .map_err(|_| SinkError::fatal("collect mutex poisoned"))?
            .push(packet.clone());
        Ok(())
    }
}

struct RecordingSink {
    recorder: Arc<Mutex<PacketRecorder>>,
}

impl PacketSink for RecordingSink {
    fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
        self.recorder
            .lock()
            .map_err(|_| SinkError::fatal("recorder mutex poisoned"))?
            .write_packet(packet)
            .map_err(|error| SinkError::fatal(error.to_string()))
    }
}

struct DropState {
    online: AtomicBool,
    reconnect_attempts: AtomicUsize,
    attempt_times: Mutex<Vec<Instant>>,
    received: Mutex<Vec<EncodedPacket>>,
}

impl DropState {
    fn new() -> Self {
        Self {
            online: AtomicBool::new(false),
            reconnect_attempts: AtomicUsize::new(0),
            attempt_times: Mutex::new(Vec::new()),
            received: Mutex::new(Vec::new()),
        }
    }
}

struct DroppingDestinationSink {
    state: Arc<DropState>,
}

impl PacketSink for DroppingDestinationSink {
    fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
        if !self.state.online.load(Ordering::Acquire) {
            return Err(SinkError::retryable("simulated 9:16 destination drop"));
        }
        self.state
            .received
            .lock()
            .map_err(|_| SinkError::fatal("drop sink mutex poisoned"))?
            .push(packet.clone());
        Ok(())
    }

    fn reconnect(&mut self) -> Result<(), SinkError> {
        // Record the timestamp before publishing the attempt counter so a
        // reader that observes `reconnect_attempts >= 3` can never see fewer
        // than three timestamps.
        let attempt_at = Instant::now();
        self.state
            .attempt_times
            .lock()
            .map_err(|_| SinkError::fatal("drop sink mutex poisoned"))?
            .push(attempt_at);
        self.state.reconnect_attempts.fetch_add(1, Ordering::AcqRel);
        if self.state.online.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(SinkError::retryable("9:16 destination still offline"))
        }
    }
}

fn external_config(
    id: u64,
    name: &str,
    canvas: Canvas,
    queue_capacity: usize,
    reconnect: ReconnectPolicy,
) -> OutputConfig {
    let mut config = OutputConfig::new(id, name, canvas);
    config.destination = format!("rtmp://simulated.invalid/{name}");
    config.transport = TransportKind::Rtmp;
    config.video_codec = Codec::Video(VideoCodec::H264);
    config.audio_codec = Codec::Audio(AudioCodec::PcmS16Le);
    config.queue_capacity = queue_capacity;
    config.drop_policy = DropPolicy::DropOldest;
    config.reconnect = reconnect;
    config
}

fn video_packet(pts_ms: i64, keyframe: bool) -> EncodedPacket {
    let data = if keyframe {
        vec![0, 0, 0, 1, 0x65, 0x88, 0x84, 0x21]
    } else {
        vec![0, 0, 0, 1, 0x41, 0x9a, 0x22]
    };
    EncodedPacket::new(Codec::Video(VideoCodec::H264), pts_ms, data)
        .with_track(1)
        .with_timebase(1, 1_000)
        .with_format(BitstreamFormat::AnnexB)
        .with_keyframe(keyframe)
}

fn wait_for(mut condition: impl FnMut() -> bool, label: &str) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {label}");
        thread::sleep(Duration::from_millis(2));
    }
}

fn temp_mkv_path() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "liucast-reconnect-mkv-{}-{nanos}.mkv",
        std::process::id()
    ))
}

#[test]
fn destination_drop_reconnects_with_backoff_while_other_outputs_and_mkv_stay_active() {
    let output_path = temp_mkv_path();
    let video_config = CodecConfig::video(VideoParameters::new(
        VideoCodec::H264,
        1920,
        1080,
        FrameRate::fps(60),
    ))
    .unwrap();
    let track_config = video_config.clone();
    let mut recorder = PacketRecorder::new(EncodedRecordingConfig {
        output_path: output_path.clone(),
        container: RecordingContainer::Mkv,
        tracks: vec![TrackSpec::new(1, track_config).named("video")],
    });
    recorder.start().unwrap();
    let recorder = Arc::new(Mutex::new(recorder));

    let wide_packets = Arc::new(Mutex::new(Vec::new()));
    let state_916 = Arc::new(DropState::new());
    let reconnect_policy = ReconnectPolicy {
        max_attempts: 50,
        initial_delay: Duration::from_millis(20),
        max_delay: Duration::from_millis(80),
    };
    let wide = external_config(
        1,
        "16:9",
        Canvas::landscape_1080p60(),
        64,
        ReconnectPolicy::default(),
    );
    let vertical = external_config(
        2,
        "9:16",
        Canvas::portrait_1080x1920_60(),
        2,
        reconnect_policy,
    );
    let mut local = OutputConfig::new(3, "local-mkv", Canvas::landscape_1080p60());
    local.destination = output_path.display().to_string();
    local.transport = TransportKind::File;
    local.video_codec = Codec::Video(VideoCodec::H264);
    local.queue_capacity = 128;
    local.drop_policy = DropPolicy::DropOldest;

    let mut stream = MultiStream::start(vec![
        (
            wide,
            Box::new(CollectSink {
                packets: Arc::clone(&wide_packets),
            }),
        ),
        (
            vertical,
            Box::new(DroppingDestinationSink {
                state: Arc::clone(&state_916),
            }),
        ),
        (
            local,
            Box::new(RecordingSink {
                recorder: Arc::clone(&recorder),
            }),
        ),
    ])
    .unwrap();

    // The 9:16 destination is offline from the start. Its first keyframe is
    // dequeued and retried with exponential backoff while the other outputs run.
    assert!(stream
        .broadcast(&video_packet(0, true))
        .iter()
        .all(|result| result.accepted));
    wait_for(
        || state_916.reconnect_attempts.load(Ordering::Acquire) >= 2,
        "initial reconnect attempts",
    );

    // Overflow the capacity-2 DropOldest queue while the destination is down.
    let mut expected_pts: Vec<i64> = vec![0];
    for index in 1..=10_i64 {
        let pts = index * 33;
        expected_pts.push(pts);
        assert!(stream
            .broadcast(&video_packet(pts, false))
            .iter()
            .all(|result| result.accepted));
    }
    wait_for(
        || {
            stream.output_stats(1).is_some_and(|s| s.packets_sent == 11)
                && stream.output_stats(3).is_some_and(|s| s.packets_sent == 11)
        },
        "16:9 and MKV to keep flowing during 9:16 outage",
    );

    // Backoff must be exponential between reconnects (20ms, 40ms, 80ms cap).
    wait_for(
        || {
            state_916.reconnect_attempts.load(Ordering::Acquire) >= 3
                && state_916
                    .attempt_times
                    .lock()
                    .map(|times| times.len() >= 3)
                    .unwrap_or(false)
        },
        "third backoff attempt",
    );
    let attempt_times = state_916.attempt_times.lock().unwrap().clone();
    assert!(attempt_times.len() >= 3);
    let first_gap = attempt_times[1].duration_since(attempt_times[0]);
    let second_gap = attempt_times[2].duration_since(attempt_times[1]);
    assert!(
        first_gap >= Duration::from_millis(15),
        "first backoff gap too short: {first_gap:?}"
    );
    assert!(
        second_gap >= Duration::from_millis(30),
        "second backoff gap did not grow: {second_gap:?}"
    );

    // Bring the 9:16 destination back. The in-flight keyframe succeeds, then the
    // output must resynchronize and drop queued non-keyframes until a keyframe.
    state_916.online.store(true, Ordering::Release);
    wait_for(
        || {
            stream.output_stats(2).is_some_and(|stats| {
                stats.packets_sent == 1
                    && stats.resyncs == 1
                    && stats.awaiting_keyframe
                    && stats.queued == 0
                    && stats.drop_reasons.awaiting_keyframe >= 2
            })
        },
        "9:16 resync waiting for keyframe",
    );

    let resync_packets = [
        video_packet(500, true),
        video_packet(533, false),
        video_packet(566, false),
    ];
    for (index, packet) in resync_packets.iter().enumerate() {
        expected_pts.push(packet.pts);
        assert!(stream
            .broadcast(packet)
            .iter()
            .all(|result| result.accepted));
        let expected_sent = 2 + index as u64;
        wait_for(
            || {
                stream.output_stats(2).is_some_and(|stats| {
                    stats.packets_sent == expected_sent && !stats.awaiting_keyframe
                })
            },
            "9:16 paced delivery after keyframe resync",
        );
    }
    wait_for(
        || {
            stream.output_stats(2).is_some_and(|stats| {
                stats.packets_sent == 4 && !stats.awaiting_keyframe && stats.queued == 0
            }) && stream.output_stats(1).is_some_and(|s| s.packets_sent == 14)
                && stream.output_stats(3).is_some_and(|s| s.packets_sent == 14)
        },
        "all outputs after 9:16 keyframe resync",
    );

    let wide_pts: Vec<i64> = wide_packets
        .lock()
        .unwrap()
        .iter()
        .map(|packet| packet.pts)
        .collect();
    assert_eq!(wide_pts, expected_pts, "16:9 must receive every frame");
    let wide_stats = stream.output_stats(1).unwrap();
    assert_eq!(wide_stats.drop_reasons.total(), 0);
    assert!(wide_stats.connected);

    let dropped_stats = stream.output_stats(2).unwrap();
    assert_eq!(dropped_stats.drop_reasons.queue_full, 8);
    assert_eq!(dropped_stats.drop_reasons.awaiting_keyframe, 2);
    assert_eq!(dropped_stats.drop_reasons.sink_failed, 0);
    assert_eq!(dropped_stats.drop_reasons.output_closed, 0);
    assert_eq!(dropped_stats.drop_reasons.total(), 10);
    assert_eq!(dropped_stats.resyncs, 1);
    assert!(dropped_stats.reconnects >= 1);

    let vertical_received = state_916.received.lock().unwrap().clone();
    let vertical_pts: Vec<i64> = vertical_received.iter().map(|packet| packet.pts).collect();
    assert_eq!(vertical_pts, vec![0, 500, 533, 566]);
    assert!(vertical_received[1].keyframe);
    assert!(!vertical_received[2].keyframe);
    assert!(!vertical_received[3].keyframe);

    let local_stats = stream.output_stats(3).unwrap();
    assert_eq!(local_stats.packets_sent, 14);
    assert_eq!(local_stats.drop_reasons.total(), 0);

    let stopped = stream.stop();
    assert_eq!(stopped.len(), 3);
    let summary = recorder.lock().unwrap().finish().unwrap();
    assert!(summary.bytes_written > 0);

    let bytes = std::fs::read(&output_path).unwrap();
    let parsed = parse_mkv(&bytes).unwrap();
    assert_eq!(parsed.tracks.len(), 1);
    assert_eq!(parsed.tracks[0].codec_id, "V_MPEG4/ISO/AVC");
    assert_eq!(parsed.tracks[0].codec_private, video_config.codec_private);
    assert_eq!(parsed.blocks.len(), 14);
    let mkv_pts: Vec<u64> = parsed
        .blocks
        .iter()
        .map(|block| block.timestamp_ms)
        .collect();
    let expected_ms: Vec<u64> = expected_pts.iter().map(|pts| *pts as u64).collect();
    assert_eq!(mkv_pts, expected_ms);
    assert!(parsed.blocks[0].keyframe);
    assert!(parsed.blocks[11].keyframe);
    assert!(!parsed.blocks[12].keyframe);
    // Every muxed video block is 4-byte length-prefixed NAL data.
    assert_eq!(&parsed.blocks[0].data[0..4], &[0, 0, 0, 4]);

    let _ = std::fs::remove_file(&output_path);
}
