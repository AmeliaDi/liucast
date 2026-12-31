use std::num::NonZeroU32;
use std::time::Duration;

use liucast_encoding::ByteWriter;
use liucast_net::{SystemTls, TcpTransport, TlsTransport, Transport};

use crate::amf::{decode_amf, encode_amf, AmfValue};
use crate::chunk::{
    self, RtmpChunkDecoder, RtmpMessage, MSG_AUDIO, MSG_COMMAND_AMF0, MSG_SET_CHUNK_SIZE,
    MSG_USER_CONTROL, MSG_VIDEO, MSG_WINDOW_ACKNOWLEDGEMENT_SIZE,
};
use crate::control::ControlTransport;
use crate::url::{RtmpError, RtmpUrl};

pub struct RtmpClient<T: Transport> {
    transport: ControlTransport<T>,
    decoder: RtmpChunkDecoder,
    url: RtmpUrl,
    stream_id: u32,
    connected: bool,
}

impl RtmpClient<TcpTransport> {
    pub fn connect_tcp(
        server_url: &str,
        stream_key: &str,
        timeout: Duration,
    ) -> Result<Self, RtmpError> {
        let url = RtmpUrl::parse(server_url, stream_key)?;
        if url.tls {
            return Err(RtmpError::TlsUnavailable);
        }
        let transport = TcpTransport::connect(&url.host, url.port, timeout)?;
        let mut client = Self::new(url, transport);
        client.handshake()?;
        client.send_connect()?;
        client.publish()?;
        Ok(client)
    }
}

impl RtmpClient<TlsTransport> {
    pub fn connect_tls(
        server_url: &str,
        stream_key: &str,
        timeout: Duration,
    ) -> Result<Self, RtmpError> {
        let url = RtmpUrl::parse(server_url, stream_key)?;
        if !url.tls {
            return Err(RtmpError::InvalidUrl(
                "connect_tls requires an rtmps:// URL".into(),
            ));
        }
        let transport = SystemTls::new()
            .connect(&url.host, url.port, timeout)
            .map_err(|error| match error {
                liucast_net::NetError::Unsupported(_) => RtmpError::TlsUnavailable,
                other => RtmpError::Io(other.to_string()),
            })?;
        let mut client = Self::new(url, transport);
        client.handshake()?;
        client.send_connect()?;
        client.publish()?;
        Ok(client)
    }
}

impl<T: Transport> RtmpClient<T> {
    pub fn new(url: RtmpUrl, transport: T) -> Self {
        Self {
            transport: ControlTransport::new(transport),
            decoder: RtmpChunkDecoder::new(),
            url,
            stream_id: 0,
            connected: false,
        }
    }

    pub fn url(&self) -> &RtmpUrl {
        &self.url
    }

    pub fn handshake(&mut self) -> Result<(), RtmpError> {
        self.connected = false;
        self.stream_id = 0;
        self.transport.reset();
        self.decoder = RtmpChunkDecoder::new();
        let mut c1 = vec![0_u8; 1536];
        c1[0..4].copy_from_slice(&0_u32.to_be_bytes());
        c1[4..8].copy_from_slice(&0_u32.to_be_bytes());
        fill_pseudo_random(&mut c1[8..]);

        self.transport.write_all(&[3])?;
        self.transport.write_all(&c1)?;
        self.transport.flush()?;
        if chunk::read_exact(&mut self.transport, 1)?[0] != 3 {
            return Err(RtmpError::Protocol("unsupported RTMP handshake version"));
        }
        let s1 = chunk::read_exact(&mut self.transport, 1536)?;
        let s2 = chunk::read_exact(&mut self.transport, 1536)?;
        if s2[..4] != c1[..4] || s2[8..] != c1[8..] {
            return Err(RtmpError::Protocol("RTMP handshake echo mismatch"));
        }
        self.transport.write_all(&s1)?;
        self.transport.flush()?;
        // ACK counts RTMP chunks, excluding handshake bytes and TLS framing.
        self.transport.reset();
        Ok(())
    }

    pub fn send_connect(&mut self) -> Result<(), RtmpError> {
        self.connected = false;
        self.stream_id = 0;
        let connect = AmfValue::Object(vec![
            ("app".into(), AmfValue::String(self.url.app.clone())),
            ("type".into(), AmfValue::String("nonprivate".into())),
            ("flashVer".into(), AmfValue::String("FMLE/3.0".into())),
            ("tcUrl".into(), AmfValue::String(self.url.tc_url())),
        ]);
        let mut payload = ByteWriter::new();
        encode_amf(
            &[
                AmfValue::String("connect".into()),
                AmfValue::Number(1.0),
                connect,
            ],
            &mut payload,
        )?;
        self.send_message(
            3,
            &RtmpMessage {
                type_id: MSG_COMMAND_AMF0,
                stream_id: 0,
                timestamp: 0,
                payload: payload.into_vec(),
            },
        )?;
        let result = self.wait_result(1.0)?;
        if result.get(3).and_then(|value| value.get("code"))
            != Some(&AmfValue::String("NetConnection.Connect.Success".into()))
        {
            return Err(RtmpError::Protocol("RTMP connection was not accepted"));
        }
        self.connected = true;
        Ok(())
    }

    pub fn publish(&mut self) -> Result<(), RtmpError> {
        if !self.connected {
            return Err(RtmpError::Protocol("RTMP connection is not confirmed"));
        }
        self.stream_id = 0;
        let mut create = ByteWriter::new();
        encode_amf(
            &[
                AmfValue::String("createStream".into()),
                AmfValue::Number(2.0),
                AmfValue::Null,
            ],
            &mut create,
        )?;
        self.send_message(
            3,
            &RtmpMessage {
                type_id: MSG_COMMAND_AMF0,
                stream_id: 0,
                timestamp: 0,
                payload: create.into_vec(),
            },
        )?;
        let result = self.wait_result(2.0)?;
        let stream_id = match result.get(3) {
            Some(AmfValue::Number(value))
                if value.is_finite()
                    && value.fract() == 0.0
                    && (1.0..=f64::from(u32::MAX)).contains(value) =>
            {
                *value as u32
            }
            _ => return Err(RtmpError::Protocol("invalid RTMP stream id")),
        };
        let mut payload = ByteWriter::new();
        encode_amf(
            &[
                AmfValue::String("publish".into()),
                AmfValue::Number(0.0),
                AmfValue::Null,
                AmfValue::String(self.url.stream_key.clone()),
                AmfValue::String("live".into()),
            ],
            &mut payload,
        )?;
        self.send_message(
            5,
            &RtmpMessage {
                type_id: MSG_COMMAND_AMF0,
                stream_id,
                timestamp: 0,
                payload: payload.into_vec(),
            },
        )?;
        self.wait_publish(stream_id)?;
        self.stream_id = stream_id;
        Ok(())
    }

    fn wait_result(&mut self, transaction: f64) -> Result<Vec<AmfValue>, RtmpError> {
        for _ in 0..64 {
            let message = self.read_message()?;
            if message.type_id != MSG_COMMAND_AMF0 || message.stream_id != 0 {
                continue;
            }
            let values = decode_amf(&message.payload)?;
            if values.get(1) != Some(&AmfValue::Number(transaction)) {
                continue;
            }
            match values.first() {
                Some(AmfValue::String(name)) if name == "_result" => return Ok(values),
                Some(AmfValue::String(name)) if name == "_error" => {
                    return Err(RtmpError::Protocol("RTMP command rejected"));
                }
                _ => {}
            }
        }
        Err(RtmpError::Protocol("RTMP command response limit exceeded"))
    }

    fn wait_publish(&mut self, stream_id: u32) -> Result<(), RtmpError> {
        for _ in 0..64 {
            let message = self.read_message()?;
            if message.type_id != MSG_COMMAND_AMF0 || message.stream_id != stream_id {
                continue;
            }
            let values = decode_amf(&message.payload)?;
            if values.first() != Some(&AmfValue::String("onStatus".into())) {
                continue;
            }
            let status = values
                .get(3)
                .ok_or(RtmpError::Protocol("missing publish status"))?;
            let code = match status.get("code") {
                Some(AmfValue::String(code)) => code,
                _ => return Err(RtmpError::Protocol("missing publish status code")),
            };
            if status.get("level") == Some(&AmfValue::String("error".into())) {
                return Err(RtmpError::Protocol("RTMP publication rejected"));
            }
            if code == "NetStream.Publish.Start" {
                return Ok(());
            }
            if code.starts_with("NetStream.Publish.") {
                return Err(RtmpError::Protocol("RTMP publication rejected"));
            }
        }
        Err(RtmpError::Protocol("RTMP publish response limit exceeded"))
    }

    pub fn set_chunk_size(&mut self, size: usize) -> Result<(), RtmpError> {
        let size = size.clamp(1, 0x7fff_ffff);
        let mut payload = ByteWriter::new();
        payload.push_u32_be(size as u32);
        self.send_message(
            2,
            &RtmpMessage {
                type_id: MSG_SET_CHUNK_SIZE,
                stream_id: 0,
                timestamp: 0,
                payload: payload.into_vec(),
            },
        )?;
        self.transport.set_chunk_size(size);
        Ok(())
    }

    pub fn send_audio(&mut self, timestamp: u32, payload: Vec<u8>) -> Result<(), RtmpError> {
        if self.stream_id == 0 {
            return Err(RtmpError::Protocol("RTMP publication is not confirmed"));
        }
        self.send_message(
            5,
            &RtmpMessage {
                type_id: MSG_AUDIO,
                stream_id: self.stream_id,
                timestamp,
                payload,
            },
        )
    }

    pub fn send_video(&mut self, timestamp: u32, payload: Vec<u8>) -> Result<(), RtmpError> {
        if self.stream_id == 0 {
            return Err(RtmpError::Protocol("RTMP publication is not confirmed"));
        }
        self.send_message(
            6,
            &RtmpMessage {
                type_id: MSG_VIDEO,
                stream_id: self.stream_id,
                timestamp,
                payload,
            },
        )
    }

    pub fn read_message(&mut self) -> Result<RtmpMessage, RtmpError> {
        let message = self.decoder.read_message(&mut self.transport)?;
        if message.type_id == MSG_WINDOW_ACKNOWLEDGEMENT_SIZE {
            if message.stream_id != 0 {
                return Err(RtmpError::Protocol("invalid acknowledgement window stream"));
            }
            let bytes: [u8; 4] = message
                .payload
                .as_slice()
                .try_into()
                .map_err(|_| RtmpError::Protocol("invalid acknowledgement window length"))?;
            let window = NonZeroU32::new(u32::from_be_bytes(bytes))
                .ok_or(RtmpError::Protocol("invalid acknowledgement window size"))?;
            self.transport.set_ack_window(window)?;
        }
        if message.type_id == MSG_USER_CONTROL && message.payload.starts_with(&6_u16.to_be_bytes())
        {
            if message.stream_id != 0 || message.payload.len() != 6 {
                return Err(RtmpError::Protocol("invalid ping request"));
            }
            let mut payload = message.payload.clone();
            payload[..2].copy_from_slice(&7_u16.to_be_bytes());
            self.send_message(
                2,
                &RtmpMessage {
                    type_id: MSG_USER_CONTROL,
                    stream_id: 0,
                    timestamp: 0,
                    payload,
                },
            )?;
        }
        Ok(message)
    }

    pub fn into_inner(self) -> T {
        self.transport.into_inner()
    }

    fn send_message(
        &mut self,
        chunk_stream_id: u32,
        message: &RtmpMessage,
    ) -> Result<(), RtmpError> {
        self.transport.send_message(chunk_stream_id, message)
    }
}

fn fill_pseudo_random(buffer: &mut [u8]) {
    use std::time::{SystemTime, UNIX_EPOCH};
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0x4c69_7543_6173_7421);
    let mut state = seed;
    for byte in buffer {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *byte = state as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::RtmpChunkWriter;
    use liucast_net::MemoryTransport;

    struct ScriptedTransport {
        incoming: MemoryTransport,
        written: Vec<u8>,
        responses: Vec<u8>,
        prepared: bool,
    }

    impl Transport for ScriptedTransport {
        fn read(&mut self, buffer: &mut [u8]) -> Result<usize, liucast_net::NetError> {
            let length = buffer.len().min(7);
            self.incoming.read(&mut buffer[..length])
        }

        fn write_all(&mut self, buffer: &[u8]) -> Result<(), liucast_net::NetError> {
            self.written.extend_from_slice(buffer);
            if !self.prepared && buffer.len() == 1536 {
                let mut incoming = vec![3];
                let mut s1 = vec![0; 1536];
                s1[..4].copy_from_slice(&7_u32.to_be_bytes());
                incoming.extend_from_slice(&s1);
                incoming.extend_from_slice(buffer);
                incoming.append(&mut self.responses);
                self.incoming = MemoryTransport::new(incoming);
                self.prepared = true;
            }
            Ok(())
        }

        fn flush(&mut self) -> Result<(), liucast_net::NetError> {
            Ok(())
        }
    }

    fn response(name: &str, transaction: f64, stream_id: u32, info: AmfValue) -> Vec<u8> {
        let mut payload = ByteWriter::new();
        encode_amf(
            &[
                AmfValue::String(name.into()),
                AmfValue::Number(transaction),
                AmfValue::Null,
                info,
            ],
            &mut payload,
        )
        .unwrap();
        RtmpChunkWriter::new(128)
            .encode_message(
                3,
                &RtmpMessage {
                    type_id: MSG_COMMAND_AMF0,
                    stream_id,
                    timestamp: 0,
                    payload: payload.into_vec(),
                },
            )
            .unwrap()
    }

    fn code(value: &str) -> AmfValue {
        AmfValue::Object(vec![("code".into(), AmfValue::String(value.into()))])
    }

    fn accepted(stream_id: f64, publish_code: &str) -> Vec<u8> {
        let mut responses = response("_result", 1.0, 0, code("NetConnection.Connect.Success"));
        responses.extend(response("_result", 2.0, 0, AmfValue::Number(stream_id)));
        responses.extend(response("onStatus", 0.0, 7, code(publish_code)));
        responses
    }

    fn scripted(responses: Vec<u8>) -> RtmpClient<ScriptedTransport> {
        RtmpClient::new(
            RtmpUrl::parse("rtmp://localhost/live", "fixture-key-local").unwrap(),
            ScriptedTransport {
                incoming: MemoryTransport::default(),
                written: Vec::new(),
                responses,
                prepared: false,
            },
        )
    }

    #[test]
    fn handshake_and_connect_write_valid_rtmp() {
        let mut client = scripted(accepted(7.0, "NetStream.Publish.Start"));
        client.handshake().unwrap();
        client.set_chunk_size(4096).unwrap();
        client.send_connect().unwrap();
        client.publish().unwrap();

        let written = client.into_inner().written;
        assert_eq!(written[0], 3);
        assert!(written.len() > 1 + 1536 + 1536);
        assert!(written[3073..].len() > 100);
    }

    #[test]
    fn handshake_rejects_version_truncation_and_bad_echo_before_commands() {
        let mut bad_echo = vec![3];
        bad_echo.extend(vec![0; 1536]);
        bad_echo.extend(vec![0x99; 1536]);
        for incoming in [vec![2], vec![3, 0], bad_echo] {
            let mut client = RtmpClient::new(
                RtmpUrl::parse("rtmp://localhost/live", "fixture-key-local").unwrap(),
                MemoryTransport::new(incoming),
            );
            assert!(client.handshake().is_err());
            assert_eq!(client.into_inner().written().len(), 1537);
        }
    }

    #[test]
    fn connect_requires_matching_success_and_sanitizes_server_rejection() {
        for (name, status) in [
            ("_result", "NetConnection.Connect.Rejected"),
            ("_error", "fixture-key-local"),
        ] {
            let mut client = scripted(response(name, 1.0, 0, code(status)));
            client.handshake().unwrap();
            let error = client.send_connect().unwrap_err();
            assert!(!error.to_string().contains("fixture-key-local"));
            assert_eq!(client.stream_id, 0);
        }
        let mut responses = response("_result", 99.0, 0, code("NetConnection.Connect.Success"));
        responses.extend(accepted(7.0, "NetStream.Publish.Start"));
        let mut client = scripted(responses);
        client.handshake().unwrap();
        client.send_connect().unwrap();
        client.publish().unwrap();
        assert_eq!(client.stream_id, 7);
    }

    #[test]
    fn create_stream_rejects_invalid_ids_without_disclosing_key() {
        for id in [
            0.0,
            -1.0,
            1.5,
            f64::NAN,
            f64::INFINITY,
            f64::from(u32::MAX) + 1.0,
        ] {
            let mut client = scripted(accepted(id, "NetStream.Publish.Start"));
            client.handshake().unwrap();
            client.send_connect().unwrap();
            assert!(matches!(
                client.publish(),
                Err(RtmpError::Protocol("invalid RTMP stream id"))
            ));
            assert!(!client
                .into_inner()
                .written
                .windows(b"fixture-key-local".len())
                .any(|window| window == b"fixture-key-local"));
        }
    }

    #[test]
    fn publish_rejection_or_missing_confirmation_never_enables_media() {
        for status in ["NetStream.Publish.BadName", "fixture-key-local"] {
            let mut client = scripted(accepted(7.0, status));
            assert!(client.publish().is_err());
            assert!(client.send_video(0, vec![1]).is_err());
            assert!(client.send_audio(0, vec![2]).is_err());
            assert!(client.into_inner().written.is_empty());
            let mut client = scripted(accepted(7.0, status));
            client.handshake().unwrap();
            client.send_connect().unwrap();
            assert!(client.publish().is_err());
            assert_eq!(client.stream_id, 0);
            assert!(client.send_video(0, vec![1]).is_err());
            assert!(client.send_audio(0, vec![2]).is_err());
        }
    }

    #[test]
    fn unrelated_responses_have_a_finite_message_budget() {
        let mut responses = Vec::new();
        for _ in 0..64 {
            responses.extend(response("_result", 99.0, 0, AmfValue::Null));
        }
        responses.extend(accepted(7.0, "NetStream.Publish.Start"));
        let mut client = scripted(responses);
        client.handshake().unwrap();
        assert_eq!(
            client.send_connect(),
            Err(RtmpError::Protocol("RTMP command response limit exceeded"))
        );
    }

    #[test]
    fn ping_during_negotiation_is_answered_before_waiting_for_result() {
        let mut payload = 6_u16.to_be_bytes().to_vec();
        payload.extend_from_slice(&123_u32.to_be_bytes());
        let mut responses = RtmpChunkWriter::new(128)
            .encode_message(
                2,
                &RtmpMessage {
                    type_id: MSG_USER_CONTROL,
                    stream_id: 0,
                    timestamp: 0,
                    payload,
                },
            )
            .unwrap();
        responses.extend(accepted(7.0, "NetStream.Publish.Start"));
        let mut client = scripted(responses);
        client.handshake().unwrap();
        client.send_connect().unwrap();
        client.publish().unwrap();
        let written = client.into_inner().written;
        let mut outgoing = MemoryTransport::new(written[3073..].to_vec());
        let mut decoder = RtmpChunkDecoder::new();
        assert_eq!(
            decoder.read_message(&mut outgoing).unwrap().type_id,
            MSG_COMMAND_AMF0
        );
        let pong = decoder.read_message(&mut outgoing).unwrap();
        assert_eq!(pong.type_id, MSG_USER_CONTROL);
        assert_eq!(pong.stream_id, 0);
        assert_eq!(pong.payload, [0, 7, 0, 0, 0, 123]);
    }

    #[test]
    fn malformed_ack_windows_and_ping_requests_fail_without_payload_echo() {
        for (type_id, stream_id, payload) in [
            (MSG_WINDOW_ACKNOWLEDGEMENT_SIZE, 0, vec![]),
            (MSG_WINDOW_ACKNOWLEDGEMENT_SIZE, 0, vec![1; 3]),
            (MSG_WINDOW_ACKNOWLEDGEMENT_SIZE, 0, vec![1; 5]),
            (MSG_WINDOW_ACKNOWLEDGEMENT_SIZE, 0, vec![0; 4]),
            (
                MSG_WINDOW_ACKNOWLEDGEMENT_SIZE,
                1,
                16_u32.to_be_bytes().to_vec(),
            ),
            (
                MSG_WINDOW_ACKNOWLEDGEMENT_SIZE,
                0,
                b"fixture-key-local".to_vec(),
            ),
            (MSG_USER_CONTROL, 0, vec![0, 6]),
            (MSG_USER_CONTROL, 0, vec![0, 6, 1, 2, 3, 4, 5]),
            (MSG_USER_CONTROL, 1, vec![0, 6, 1, 2, 3, 4]),
        ] {
            let bytes = RtmpChunkWriter::new(128)
                .encode_message(
                    2,
                    &RtmpMessage {
                        type_id,
                        stream_id,
                        timestamp: 0,
                        payload,
                    },
                )
                .unwrap();
            let mut client = RtmpClient::new(
                RtmpUrl::parse("rtmp://localhost/live", "fixture-key-local").unwrap(),
                MemoryTransport::new(bytes),
            );
            let error = client.read_message().unwrap_err();
            assert!(matches!(error, RtmpError::Protocol(_)));
            assert!(!error.to_string().contains("fixture-key-local"));
            assert!(client.into_inner().written().is_empty());
        }
    }

    #[test]
    fn tcp_connector_rejects_tls_urls() {
        let result =
            RtmpClient::connect_tcp("rtmps://example.com/live", "key", Duration::from_millis(10));
        assert!(matches!(result, Err(RtmpError::TlsUnavailable)));
    }

    #[test]
    fn tls_connector_rejects_plaintext_urls_without_connecting() {
        let result =
            RtmpClient::connect_tls("rtmp://example.com/live", "key", Duration::from_millis(10));
        assert!(matches!(result, Err(RtmpError::InvalidUrl(_))));
    }
}
