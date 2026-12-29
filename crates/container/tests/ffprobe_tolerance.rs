//! Tolerance tests for `liucast-container` output validated with the host's
//! `ffprobe` when available. The tests are skipped cleanly (without failing)
//! on machines where `ffprobe` is not installed.
//!
//! The synthetic elementary streams are not real decodable frames, so ffprobe
//! reports decoder warnings on stderr; only the container-level result
//! (exit status, detected streams and format) is asserted.

use std::path::Path;
use std::process::{Command, Stdio};

use liucast_codec::{
    AudioCodec, AudioParameters, BitstreamFormat, Codec, CodecConfig, EncodedPacket, FrameRate,
    VideoCodec, VideoParameters,
};
use liucast_container::fmp4::{parse_fmp4, Fmp4Muxer, Fmp4Track};
use liucast_container::{mkv_tracks, Muxer, TrackSpec};
use liucast_mkv::{parse_mkv, MkvMuxer};

struct ProbeOutput {
    success: bool,
    stdout: String,
    stderr: String,
}

fn ffprobe_available() -> bool {
    Command::new("ffprobe")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn ffprobe(path: &Path) -> ProbeOutput {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=format_name",
            "-show_entries",
            "stream=codec_type,codec_name",
            "-of",
            "default=nw=1",
        ])
        .arg(path)
        .output()
        .expect("ffprobe should run");
    ProbeOutput {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn temp_path(suffix: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "liucast-container-{}-{nanos}.{suffix}",
        std::process::id()
    ))
}

/// Records 30 video frames (keyframes at 0, 10 and 20) with 3 AAC frames per
/// video frame, producing three keyframe-aligned fragments after the init
/// segment.
fn sample_fmp4() -> Vec<u8> {
    let video_config = CodecConfig::video(VideoParameters::new(
        VideoCodec::H264,
        1280,
        720,
        FrameRate::fps(30),
    ))
    .expect("H.264 config");
    let audio_config =
        CodecConfig::audio(AudioParameters::new(AudioCodec::AacLc, 48_000, 2)).expect("AAC config");
    let tracks = vec![
        Fmp4Track::new(TrackSpec::new(1, video_config).named("video")).expect("video track"),
        Fmp4Track::new(TrackSpec::new(2, audio_config).named("audio")).expect("audio track"),
    ];
    let mut muxer = Fmp4Muxer::new(Vec::new(), tracks).expect("fMP4 muxer");
    let mut audio_index = 0_i64;
    for frame in 0..30_i64 {
        let keyframe = frame % 10 == 0;
        let payload = if keyframe {
            vec![0, 0, 0, 2, 0x65, 0x88]
        } else {
            vec![0, 0, 0, 2, 0x41, 0x9a]
        };
        let packet = EncodedPacket::new(Codec::Video(VideoCodec::H264), frame * 3_000, payload)
            .with_track(1)
            .with_timebase(1, 90_000)
            .with_duration(3_000)
            .with_keyframe(keyframe)
            .with_format(BitstreamFormat::Avcc);
        muxer.write_packet(&packet).expect("video packet");
        for _ in 0..3 {
            let audio = EncodedPacket::new(
                Codec::Audio(AudioCodec::AacLc),
                audio_index * 1_024,
                vec![0x21, 0x10, 0x04, 0x60],
            )
            .with_track(2)
            .with_timebase(1, 48_000)
            .with_duration(1_024)
            .with_keyframe(true)
            .with_format(BitstreamFormat::AacRaw);
            muxer.write_packet(&audio).expect("audio packet");
            audio_index += 1;
        }
    }
    muxer.finish().expect("finish fMP4")
}

fn sample_mkv() -> Vec<u8> {
    let video_config = CodecConfig::video(VideoParameters::new(
        VideoCodec::H264,
        1280,
        720,
        FrameRate::fps(30),
    ))
    .expect("H.264 config");
    let audio_config =
        CodecConfig::audio(AudioParameters::new(AudioCodec::AacLc, 48_000, 2)).expect("AAC config");
    let specs = vec![
        TrackSpec::new(1, video_config).named("video"),
        TrackSpec::new(2, audio_config).named("audio"),
    ];
    let tracks = mkv_tracks(&specs).expect("MKV tracks");
    let mut muxer = MkvMuxer::new(Vec::new(), tracks).expect("MKV muxer");
    for frame in 0..30_u64 {
        let timestamp = frame * 33;
        let mut annexb = vec![0, 0, 0, 1];
        if frame % 10 == 0 {
            annexb.extend_from_slice(&[0x67, 0x42, 0x00, 0x1e, 0xda, 0x02, 0x80, 0xf6, 0x80]);
            annexb.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80]);
            annexb.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88, 0x84, 0x21, 0xa0]);
        } else {
            annexb.extend_from_slice(&[0x41, 0x9a, 0x22, 0x11, 0x4c]);
        }
        let video = EncodedPacket::new(Codec::Video(VideoCodec::H264), timestamp as i64, annexb)
            .with_track(1)
            .with_timebase(1, 1_000)
            .with_duration(33)
            .with_keyframe(frame % 10 == 0)
            .with_format(BitstreamFormat::AnnexB);
        Muxer::write_packet(&mut muxer, &video).expect("MKV video packet");
        let audio = EncodedPacket::new(
            Codec::Audio(AudioCodec::AacLc),
            timestamp as i64,
            vec![0x21, 0x10, 0x04, 0x60],
        )
        .with_track(2)
        .with_timebase(1, 1_000)
        .with_duration(33)
        .with_keyframe(true)
        .with_format(BitstreamFormat::AacRaw);
        Muxer::write_packet(&mut muxer, &audio).expect("MKV audio packet");
    }
    Muxer::finish(muxer).expect("finish MKV")
}

fn assert_has_streams(probe: &ProbeOutput, label: &str) {
    assert!(
        probe.success,
        "{label}: ffprobe failed\nstdout:\n{}\nstderr:\n{}",
        probe.stdout, probe.stderr
    );
    assert!(
        probe.stdout.contains("codec_name=h264"),
        "{label}: missing H.264 stream\n{}",
        probe.stdout
    );
    assert!(
        probe.stdout.contains("codec_name=aac"),
        "{label}: missing AAC stream\n{}",
        probe.stdout
    );
}

#[test]
fn mkv_withstands_truncation_under_ffprobe_and_own_parser() {
    if !ffprobe_available() {
        eprintln!("ffprobe not installed; skipping MKV ffprobe tolerance test");
        return;
    }
    let full = sample_mkv();
    let parsed_full = parse_mkv(&full).expect("full MKV parses");
    assert_eq!(parsed_full.blocks.len(), 60);

    let path = temp_path("mkv");
    std::fs::write(&path, &full).expect("write full MKV");
    let full_probe = ffprobe(&path);
    assert_has_streams(&full_probe, "full MKV");
    assert!(
        full_probe.stdout.contains("format_name=matroska"),
        "unexpected MKV format:\n{}",
        full_probe.stdout
    );

    // Simulated abrupt cut in the middle of the last cluster: the last
    // written block is incomplete and must be dropped, while every earlier
    // block stays readable by both our parser and ffprobe.
    let cut = full.len() - 20;
    let truncated = &full[..cut];
    let parsed_cut = parse_mkv(truncated).expect("truncated MKV still parses");
    assert!(parsed_cut.blocks.len() < parsed_full.blocks.len());
    assert!(parsed_cut.blocks.len() >= parsed_full.blocks.len() - 1);
    assert!(parsed_cut.tracks.len() == 2);

    std::fs::write(&path, truncated).expect("write truncated MKV");
    let cut_probe = ffprobe(&path);
    assert_has_streams(&cut_probe, "truncated MKV");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn fmp4_fragments_and_truncation_survive_ffprobe() {
    if !ffprobe_available() {
        eprintln!("ffprobe not installed; skipping fMP4 ffprobe tolerance test");
        return;
    }
    let full = sample_fmp4();
    let summary = parse_fmp4(&full).expect("full fMP4 parses");
    assert!(!summary.truncated);
    assert_eq!(summary.fragments.len(), 3);

    let path = temp_path("mp4");
    std::fs::write(&path, &full).expect("write full fMP4");
    let full_probe = ffprobe(&path);
    assert_has_streams(&full_probe, "full fMP4");
    assert!(
        full_probe.stdout.contains("format_name=mov,mp4"),
        "unexpected fMP4 format:\n{}",
        full_probe.stdout
    );

    // Clean cut at the start of the second fragment: the init segment plus
    // one complete fragment is a valid fMP4 file.
    let first_fragment_end = summary.fragments[1].moof_offset;
    let boundary = &full[..first_fragment_end];
    let boundary_summary = parse_fmp4(boundary).expect("boundary fMP4 parses");
    assert!(!boundary_summary.truncated);
    assert_eq!(boundary_summary.fragments.len(), 1);
    std::fs::write(&path, boundary).expect("write boundary fMP4");
    let boundary_probe = ffprobe(&path);
    assert_has_streams(&boundary_probe, "boundary-truncated fMP4");

    // Abrupt cut inside the last fragment: the two earlier fragments must
    // remain readable.
    let tail_cut = &full[..full.len() - 13];
    let tail_summary = parse_fmp4(tail_cut).expect("tail-cut fMP4 parses");
    assert!(tail_summary.truncated);
    assert_eq!(tail_summary.fragments.len(), 2);
    std::fs::write(&path, tail_cut).expect("write tail-cut fMP4");
    let tail_probe = ffprobe(&path);
    assert_has_streams(&tail_probe, "tail-truncated fMP4");
    let _ = std::fs::remove_file(&path);
}
