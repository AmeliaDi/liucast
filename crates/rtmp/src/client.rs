use std::time::Duration;

use liucast_encoding::ByteWriter;
use liucast_net::{SystemTls, TcpTransport, TlsTransport, Transport};

use crate::amf::{encode_amf, AmfValue};
use crate::chunk::{
    self, RtmpChunkDecoder, RtmpChunkWriter, RtmpMessage, MSG_AUDIO, MSG_COMMAND_AMF0,
    MSG_SET_CHUNK_SIZE, MSG_VIDEO,
};
use crate::url::{RtmpError, RtmpUrl};

pub struct RtmpClient<T: Transport> {
    transport: T,
    writer: RtmpChunkWriter,
    decoder: RtmpChunkDecoder,
    url: RtmpUrl,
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
            transport,
            writer: RtmpChunkWriter::new(128),
            decoder: RtmpChunkDecoder::new(),
            url,
        }
    }

    pub fn url(&self) -> &RtmpUrl {
        &self.url
    }

    pub fn handshake(&mut self) -> Result<(), RtmpError> {
        let mut c1 = vec![0_u8; 1536];
        c1[0..4].copy_from_slice(&0_u32.to_be_bytes());
        c1[4..8].copy_from_slice(&0_u32.to_be_bytes());
        fill_pseudo_random(&mut c1[8..]);

        self.transport.write_all(&[3])?;
        self.transport.write_all(&c1)?;
        let s1 = chunk::read_exact(&mut self.transport, 1536)?;
        let _s2 = chunk::read_exact(&mut self.transport, 1536)?;
        self.transport.write_all(&s1)?;
        self.transport.flush()?;
        Ok(())
    }

    pub fn send_connect(&mut self) -> Result<(), RtmpError> {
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
        )
    }

    pub fn publish(&mut self) -> Result<(), RtmpError> {
        let mut payload = ByteWriter::new();
        encode_amf(
            &[
                AmfValue::String("publish".into()),
                AmfValue::Number(2.0),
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
                stream_id: 1,
                timestamp: 0,
                payload: payload.into_vec(),
            },
        )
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
        self.writer.set_chunk_size(size);
        Ok(())
    }

    pub fn send_audio(&mut self, timestamp: u32, payload: Vec<u8>) -> Result<(), RtmpError> {
        self.send_message(
            5,
            &RtmpMessage {
                type_id: MSG_AUDIO,
                stream_id: 1,
                timestamp,
                payload,
            },
        )
    }

    pub fn send_video(&mut self, timestamp: u32, payload: Vec<u8>) -> Result<(), RtmpError> {
        self.send_message(
            6,
            &RtmpMessage {
                type_id: MSG_VIDEO,
                stream_id: 1,
                timestamp,
                payload,
            },
        )
    }

    pub fn read_message(&mut self) -> Result<RtmpMessage, RtmpError> {
        self.decoder.read_message(&mut self.transport)
    }

    pub fn into_inner(self) -> T {
        self.transport
    }

    fn send_message(
        &mut self,
        chunk_stream_id: u32,
        message: &RtmpMessage,
    ) -> Result<(), RtmpError> {
        let bytes = self.writer.encode_message(chunk_stream_id, message)?;
        self.transport.write_all(&bytes)?;
        self.transport.flush()?;
        Ok(())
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
    use liucast_net::MemoryTransport;

    #[test]
    fn handshake_and_connect_write_valid_rtmp() {
        let mut incoming = vec![0_u8; 1536 + 1536];
        incoming[..4].copy_from_slice(&7_u32.to_be_bytes());
        let transport = MemoryTransport::new(incoming);
        let url = RtmpUrl::parse("rtmp://localhost/live", "key").unwrap();
        let mut client = RtmpClient::new(url, transport);
        client.handshake().unwrap();
        client.set_chunk_size(4096).unwrap();
        client.send_connect().unwrap();
        client.publish().unwrap();

        let written = client.into_inner().into_written();
        assert_eq!(written[0], 3);
        assert!(written.len() > 1 + 1536 + 1536);
        assert!(written[3073..].len() > 100);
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
