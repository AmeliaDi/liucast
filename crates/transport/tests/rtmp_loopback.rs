use liucast_codec::{
    AudioCodec, AudioParameters, BitstreamFormat, Codec, CodecConfig, EncodedPacket, FrameRate,
    VideoCodec, VideoParameters,
};
use liucast_encoding::ByteWriter;
use liucast_net::tls::test_support::{accept_tls, loopback_identity, Fault, LoopbackTlsConnector};
use liucast_net::{NetError, TlsConnector, Transport};
use liucast_rtmp::amf::{decode_amf, encode_amf};
use liucast_rtmp::chunk::{MSG_ACKNOWLEDGEMENT, MSG_USER_CONTROL, MSG_WINDOW_ACKNOWLEDGEMENT_SIZE};
use liucast_rtmp::{
    AmfValue, RtmpChunkDecoder, RtmpChunkWriter, RtmpMessage, MSG_AUDIO, MSG_COMMAND_AMF0,
    MSG_DATA_AMF0, MSG_SET_CHUNK_SIZE, MSG_VIDEO,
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

fn respond<T: Transport>(transport: &mut T, stream_id: u32, values: &[AmfValue]) {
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

fn read_exact<T: Transport>(transport: &mut T, mut buffer: &mut [u8]) {
    while !buffer.is_empty() {
        let count = transport.read(buffer).unwrap();
        assert!(count > 0, "local ingest closed before message completion");
        buffer = &mut buffer[count..];
    }
}

fn control_message(type_id: u8, payload: Vec<u8>) -> Vec<u8> {
    RtmpChunkWriter::new(128)
        .encode_message(
            2,
            &RtmpMessage {
                type_id,
                stream_id: 0,
                timestamp: 0,
                payload,
            },
        )
        .unwrap()
}

fn assert_ack<T: Transport>(transport: &mut T, decoder: &mut RtmpChunkDecoder, sequence: u32) {
    let message = decoder.read_message(transport).unwrap();
    assert_eq!(message.type_id, MSG_ACKNOWLEDGEMENT);
    assert_eq!(message.stream_id, 0);
    assert_eq!(message.timestamp, 0);
    assert_eq!(
        message.payload,
        sequence.to_be_bytes(),
        "ACK must count chunk headers and payload, not TLS or handshake bytes"
    );
}

fn exchange_controls<T: Transport>(transport: &mut T, decoder: &mut RtmpChunkDecoder) {
    transport
        .write_all(&control_message(
            MSG_WINDOW_ACKNOWLEDGEMENT_SIZE,
            16_u32.to_be_bytes().to_vec(),
        ))
        .unwrap();
    assert_ack(transport, decoder, 16);
    let mut payload = ByteWriter::new();
    encode_amf(&[AmfValue::String("x".repeat(303))], &mut payload).unwrap();
    let bytes = control_message(MSG_DATA_AMF0, payload.into_vec());
    assert_eq!(bytes.len(), 320);
    let mut sequence = 16;
    // Do not send the rest of this message until each 16-byte window is ACKed.
    for chunk in bytes.chunks(16) {
        transport.write_all(chunk).unwrap();
        sequence += chunk.len() as u32;
        assert_ack(transport, decoder, sequence);
    }
    assert_eq!(sequence, 336);
    transport
        .write_all(&control_message(MSG_USER_CONTROL, vec![0, 6, 0, 0, 0, 123]))
        .unwrap();
    assert_ack(transport, decoder, 354);
    let pong = decoder.read_message(transport).unwrap();
    assert_eq!(pong.type_id, MSG_USER_CONTROL);
    assert_eq!(pong.stream_id, 0);
    assert_eq!(pong.payload, [0, 7, 0, 0, 0, 123]);
    transport
        .write_all(&control_message(
            MSG_WINDOW_ACKNOWLEDGEMENT_SIZE,
            32768_u32.to_be_bytes().to_vec(),
        ))
        .unwrap();
    assert_ack(transport, decoder, 370);
}

fn ingest<T: Transport>(
    transport: &mut T,
    reject_publish: bool,
    controls: bool,
) -> Vec<RtmpMessage> {
    let mut c0c1 = [0; 1537];
    read_exact(transport, &mut c0c1);
    assert_eq!(c0c1[0], 3);
    let mut s1 = [0; 1536];
    s1[0..4].copy_from_slice(&7_u32.to_be_bytes());
    s1[8..].fill(0x45);
    transport.write_all(&[3]).unwrap();
    transport.write_all(&s1).unwrap();
    transport.write_all(&c0c1[1..]).unwrap();
    let mut c2 = [0; 1536];
    read_exact(transport, &mut c2);
    assert!(c2 == s1, "C2 must echo the complete S1, excluding S0");
    let mut decoder = RtmpChunkDecoder::new();
    let connect = decoder.read_message(transport).unwrap();
    let values = decode_amf(&connect.payload).unwrap();
    assert_eq!(values[0], AmfValue::String("connect".into()));
    assert_eq!(values[1], AmfValue::Number(1.0));
    assert_eq!(connect.stream_id, 0);
    assert_eq!(values[2].get("app"), Some(&AmfValue::String("live".into())));
    if controls {
        exchange_controls(transport, &mut decoder);
    }
    respond(
        transport,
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
    let create = decoder.read_message(transport).unwrap();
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
        transport,
        0,
        &[
            AmfValue::String("_result".into()),
            AmfValue::Number(2.0),
            AmfValue::Null,
            AmfValue::Number(7.0),
        ],
    );
    let publish = decoder.read_message(transport).unwrap();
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
        transport,
        7,
        &[
            AmfValue::String("onStatus".into()),
            AmfValue::Number(0.0),
            AmfValue::Null,
            AmfValue::Object(vec![
                (
                    "level".into(),
                    AmfValue::String(if reject_publish { "error" } else { "status" }.into()),
                ),
                (
                    "code".into(),
                    AmfValue::String(
                        if reject_publish {
                            "NetStream.Publish.BadName"
                        } else {
                            "NetStream.Publish.Start"
                        }
                        .into(),
                    ),
                ),
            ]),
        ],
    );
    if reject_publish {
        assert_eq!(
            transport.read(&mut [0; 1024]).unwrap(),
            0,
            "rejected publish must not send chunk configuration or A/V headers"
        );
        return Vec::new();
    }
    let chunk_size = decoder.read_message(transport).unwrap();
    assert_eq!(chunk_size.type_id, MSG_SET_CHUNK_SIZE);
    assert_eq!(chunk_size.payload, 4096_u32.to_be_bytes());
    (0..4)
        .map(|_| decoder.read_message(transport).unwrap())
        .collect()
}

fn av_fixture(server_url: String) -> (RtmpSinkConfig, EncodedPacket, EncodedPacket) {
    let video = CodecConfig::video(VideoParameters::new(
        VideoCodec::H264,
        16,
        16,
        FrameRate::fps(30),
    ))
    .unwrap();
    let audio = CodecConfig::audio(AudioParameters::new(AudioCodec::AacLc, 48_000, 2)).unwrap();
    let config = RtmpSinkConfig {
        server_url,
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
    (config, video_packet, audio_packet)
}

fn assert_av(received: &[RtmpMessage], config: &RtmpSinkConfig) {
    let video = config.video.as_ref().unwrap();
    let audio = config.audio.as_ref().unwrap();
    assert_eq!(received.len(), 4);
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
fn loopback_ingest_receives_negotiated_h264_aac_headers_and_packets() {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let server =
        thread::spawn(move || ingest(&mut ServerTransport(accept_local(listener)), false, false));
    let (config, video_packet, audio_packet) = av_fixture(format!("rtmp://{address}/live"));
    let expected_config = config.clone();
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
    assert_av(&received, &expected_config);
}

fn trusted_rtmps_ingest(controls: bool) {
    let identity = loopback_identity(11);
    let roots = vec![identity.root.clone()];
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let mut transport = accept_tls(listener, identity, Fault::None).unwrap();
        let received = ingest(&mut transport, false, controls);
        transport.assert_encrypted(b"fixture-local-only");
        received
    });
    let (config, video_packet, audio_packet) = av_fixture(format!("rtmps://{address}/live"));
    let mut sink = RtmpsSink::new(
        config.clone(),
        Box::new(LoopbackTlsConnector::new(address.port(), roots)),
    );
    let result = sink
        .send(&video_packet)
        .and_then(|()| sink.send(&audio_packet));
    drop(sink);
    let received = server.join().expect("trusted TLS ingest thread");
    result.expect("authenticated RTMPS sends fixture packets");
    assert_av(&received, &config);
}

#[test]
fn trusted_rtmps_ingest_receives_h264_aac_over_authenticated_tls() {
    trusted_rtmps_ingest(false);
}

#[test]
fn rtmps_ingest_waits_for_mid_message_ack_and_pong_before_accepting_publish() {
    trusted_rtmps_ingest(true);
}

#[test]
fn untrusted_rtmps_ca_rejects_before_rtmp_or_key_disclosure() {
    let identity = loopback_identity(11);
    let roots = vec![loopback_identity(12).root];
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || accept_tls(listener, identity, Fault::None));
    let (config, video_packet, _) = av_fixture(format!("rtmps://{address}/live"));
    let mut sink = RtmpsSink::new(
        config,
        Box::new(LoopbackTlsConnector::new(address.port(), roots)),
    );
    let result = sink.send(&video_packet);
    drop(sink);
    assert!(
        server.join().expect("untrusted TLS ingest thread").is_err(),
        "client must not send Finished or reach RTMP"
    );
    let error = result.expect_err("untrusted CA must reject send");
    assert!(error.message.contains("certificate validation failed"));
    assert!(!error.message.contains("fixture-local-only"));
}

#[test]
fn rtmps_publish_rejection_sends_no_av_headers_or_packets() {
    let identity = loopback_identity(11);
    let roots = vec![identity.root.clone()];
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let mut transport = accept_tls(listener, identity, Fault::None).unwrap();
        let received = ingest(&mut transport, true, false);
        transport.assert_encrypted(b"fixture-local-only");
        received
    });
    let (config, video_packet, _) = av_fixture(format!("rtmps://{address}/live"));
    let mut sink = RtmpsSink::new(
        config,
        Box::new(LoopbackTlsConnector::new(address.port(), roots)),
    );
    let result = sink.send(&video_packet);
    drop(sink);
    assert!(server
        .join()
        .expect("rejected TLS publish thread")
        .is_empty());
    let error = result.expect_err("rejected publish must reject send");
    assert!(error.message.contains("RTMP publication rejected"));
    assert!(!error.message.contains("fixture-local-only"));
}

#[test]
fn fixture_connector_rejects_non_loopback_and_unbound_port_before_connecting() {
    let connector = LoopbackTlsConnector::new(1, Vec::new());
    for (host, port) in [("192.0.2.1", 1), ("localhost", 1), ("127.0.0.1", 2)] {
        assert!(matches!(
            connector.connect_tls(host, port, Duration::from_secs(3)),
            Err(NetError::Unsupported(_))
        ));
    }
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
