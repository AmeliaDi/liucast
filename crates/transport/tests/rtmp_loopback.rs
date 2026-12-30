use liucast_codec::{
    AudioCodec, AudioParameters, BitstreamFormat, Codec, CodecConfig, EncodedPacket, FrameRate,
    VideoCodec, VideoParameters,
};
use liucast_encoding::ByteWriter;
use liucast_net::{NetError, Transport};
use liucast_rtmp::amf::{decode_amf, encode_amf};
use liucast_rtmp::{
    AmfValue, RtmpChunkDecoder, RtmpChunkWriter, RtmpMessage, MSG_AUDIO, MSG_COMMAND_AMF0,
    MSG_SET_CHUNK_SIZE, MSG_VIDEO,
};
use liucast_stream::PacketSink;
use liucast_transport::{RtmpSink, RtmpSinkConfig, RtmpsSink};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

struct ServerTransport(TcpStream);

impl Transport for ServerTransport {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, NetError> {
        self.0
            .read(buffer)
            .map_err(|error| NetError::Io(error.to_string()))
    }

    fn write_all(&mut self, buffer: &[u8]) -> Result<(), NetError> {
        self.0
            .write_all(buffer)
            .map_err(|error| NetError::Io(error.to_string()))
    }

    fn flush(&mut self) -> Result<(), NetError> {
        self.0
            .flush()
            .map_err(|error| NetError::Io(error.to_string()))
    }
}

fn accept_local(listener: TcpListener) -> TcpStream {
    listener.set_nonblocking(true).unwrap();
    let start = Instant::now();
    loop {
        match listener.accept() {
            Ok((stream, peer)) => {
                assert!(peer.ip().is_loopback());
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                return stream;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    start.elapsed() < Duration::from_secs(3),
                    "local accept timed out"
                );
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("local accept failed: {error}"),
        }
    }
}

fn respond(transport: &mut ServerTransport, stream_id: u32, values: &[AmfValue]) {
    let mut payload = ByteWriter::new();
    encode_amf(values, &mut payload).unwrap();
    let bytes = RtmpChunkWriter::new(128)
        .encode_message(
            3,
            &RtmpMessage {
                type_id: MSG_COMMAND_AMF0,
                stream_id,
                timestamp: 0,
                payload: payload.into_vec(),
            },
        )
        .unwrap();
    transport.write_all(&bytes).unwrap();
}

fn ingest(listener: TcpListener) -> Vec<RtmpMessage> {
    let mut socket = accept_local(listener);
    let mut c0c1 = [0; 1537];
    socket.read_exact(&mut c0c1).unwrap();
    assert_eq!(c0c1[0], 3);
    let mut s1 = [0; 1536];
    s1[0..4].copy_from_slice(&7_u32.to_be_bytes());
    s1[8..].fill(0x45);
    socket.write_all(&[3]).unwrap();
    socket.write_all(&s1).unwrap();
    socket.write_all(&c0c1[1..]).unwrap();
    let mut c2 = [0; 1536];
    socket.read_exact(&mut c2).unwrap();
    assert!(c2 == s1, "C2 must echo the complete S1, excluding S0");
    let mut transport = ServerTransport(socket);
    let mut decoder = RtmpChunkDecoder::new();
    let connect = decoder.read_message(&mut transport).unwrap();
    let values = decode_amf(&connect.payload).unwrap();
    assert_eq!(values[0], AmfValue::String("connect".into()));
    assert_eq!(values[1], AmfValue::Number(1.0));
    assert_eq!(connect.stream_id, 0);
    assert_eq!(values[2].get("app"), Some(&AmfValue::String("live".into())));
    respond(
        &mut transport,
        0,
        &[
            AmfValue::String("_result".into()),
            AmfValue::Number(1.0),
            AmfValue::Null,
            AmfValue::Object(vec![(
                "code".into(),
                AmfValue::String("NetConnection.Connect.Success".into()),
            )]),
        ],
    );
    let create = decoder.read_message(&mut transport).unwrap();
    assert_eq!(
        decode_amf(&create.payload).unwrap(),
        vec![
            AmfValue::String("createStream".into()),
            AmfValue::Number(2.0),
            AmfValue::Null,
        ]
    );
    assert_eq!(create.stream_id, 0);
    respond(
        &mut transport,
        0,
        &[
            AmfValue::String("_result".into()),
            AmfValue::Number(2.0),
            AmfValue::Null,
            AmfValue::Number(7.0),
        ],
    );
    let publish = decoder.read_message(&mut transport).unwrap();
    assert_eq!(publish.stream_id, 7);
    assert_eq!(
        decode_amf(&publish.payload).unwrap(),
        vec![
            AmfValue::String("publish".into()),
            AmfValue::Number(0.0),
            AmfValue::Null,
            AmfValue::String("fixture-local-only".into()),
            AmfValue::String("live".into()),
        ]
    );
    respond(
        &mut transport,
        7,
        &[
            AmfValue::String("onStatus".into()),
            AmfValue::Number(0.0),
            AmfValue::Null,
            AmfValue::Object(vec![
                ("level".into(), AmfValue::String("status".into())),
                (
                    "code".into(),
                    AmfValue::String("NetStream.Publish.Start".into()),
                ),
            ]),
        ],
    );
    let chunk_size = decoder.read_message(&mut transport).unwrap();
    assert_eq!(chunk_size.type_id, MSG_SET_CHUNK_SIZE);
    assert_eq!(chunk_size.payload, 4096_u32.to_be_bytes());
    (0..4)
        .map(|_| decoder.read_message(&mut transport).unwrap())
        .collect()
}

#[test]
fn loopback_ingest_receives_negotiated_h264_aac_headers_and_packets() {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || ingest(listener));
    let video = CodecConfig::video(VideoParameters::new(
        VideoCodec::H264,
        16,
        16,
        FrameRate::fps(30),
    ))
    .unwrap();
    let audio = CodecConfig::audio(AudioParameters::new(AudioCodec::AacLc, 48_000, 2)).unwrap();
    let config = RtmpSinkConfig {
        server_url: format!("rtmp://{address}/live"),
        stream_key: "fixture-local-only".into(),
        timeout: Duration::from_secs(3),
        video: Some(video.clone()),
        audio: Some(audio.clone()),
    };
    let video_packet = EncodedPacket::new(
        Codec::Video(VideoCodec::H264),
        40,
        vec![0, 0, 0, 1, 0x65, 0x88, 0x84],
    )
    .with_dts(20)
    .with_format(BitstreamFormat::AnnexB)
    .with_keyframe(true);
    let audio_packet =
        EncodedPacket::new(Codec::Audio(AudioCodec::AacLc), 21, vec![0x21, 0x10, 0x04])
            .with_format(BitstreamFormat::AacRaw);
    let result = (|| -> Result<u64, String> {
        let mut sink = RtmpSink::connect(config).map_err(|error| error.to_string())?;
        sink.send(&video_packet).map_err(|error| error.message)?;
        sink.send(&audio_packet).map_err(|error| error.message)?;
        Ok(sink.bytes_sent())
    })();
    let received = server.join().expect("local ingest thread");
    assert_eq!(
        result.unwrap(),
        (video_packet.data.len() + audio_packet.data.len()) as u64
    );
    assert!(received.iter().all(|message| message.stream_id == 7));
    assert_eq!(received[0].type_id, MSG_VIDEO);
    assert_eq!(&received[0].payload[..5], &[0x17, 0, 0, 0, 0]);
    assert_eq!(&received[0].payload[5..], video.codec_private);
    assert_eq!(received[1].type_id, MSG_AUDIO);
    assert_eq!(&received[1].payload[..2], &[0xaf, 0]);
    assert_eq!(&received[1].payload[2..], audio.codec_private);
    assert_eq!(received[2].timestamp, 20, "AVC tag timestamp must be DTS");
    assert_eq!(
        received[2].payload,
        vec![0x17, 1, 0, 0, 20, 0, 0, 0, 3, 0x65, 0x88, 0x84]
    );
    assert_eq!(received[3].timestamp, 21);
    assert_eq!(received[3].payload, vec![0xaf, 1, 0x21, 0x10, 0x04]);
}

#[test]
fn system_rtmps_rejects_local_plaintext_before_rtmp_or_key_disclosure() {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let mut socket = accept_local(listener);
        let mut header = [0; 5];
        socket.read_exact(&mut header).unwrap();
        assert_eq!(
            header[0], 22,
            "first bytes must be a TLS handshake record, not RTMP C0"
        );
        let length = usize::from(u16::from_be_bytes([header[3], header[4]]));
        assert!(length < 16384);
        let mut body = vec![0; length];
        socket.read_exact(&mut body).unwrap();
        assert_eq!(body[0], 1, "ClientHello");
        assert!(!body
            .windows(b"fixture-local-only".len())
            .any(|window| window == b"fixture-local-only"));
        socket
            .write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n")
            .unwrap();
        let mut extra = [0; 4096];
        match socket.read(&mut extra) {
            Ok(0) => {}
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
            Ok(_) => panic!("unexpected data after TLS failure"),
            Err(error) => panic!("local TLS close failed: {error}"),
        }
    });
    let mut sink = RtmpsSink::with_system_tls(RtmpSinkConfig {
        server_url: format!("rtmps://{address}/live"),
        stream_key: "fixture-local-only".into(),
        timeout: Duration::from_secs(3),
        video: None,
        audio: None,
    });
    let result = sink.send(
        &EncodedPacket::new(Codec::Audio(AudioCodec::AacLc), 0, vec![1])
            .with_format(BitstreamFormat::AacRaw),
    );
    server.join().expect("local TLS rejection thread");
    assert!(result.is_err());
}
