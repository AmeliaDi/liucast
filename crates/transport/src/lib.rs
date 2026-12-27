pub mod srt;
pub mod whip;

use std::fmt;
use std::time::Duration;

use liucast_codec::{AudioCodec, Codec, CodecConfig, EncodedPacket, VideoCodec};
use liucast_container::packetize_for_container;
use liucast_net::{SystemTls, TcpTransport, TlsConnector, Transport};
use liucast_rtmp::{RtmpClient, RtmpError, RtmpUrl};
use liucast_stream::{PacketSink, SinkError};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum TransportProtocol {
    Rtmp,
    Rtmps,
    Srt,
    Whip,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum TransportAvailability {
    Live,
    Contract,
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransportStatus {
    pub protocol: TransportProtocol,
    pub availability: TransportAvailability,
    pub reason: String,
}

pub fn protocol_statuses() -> Vec<TransportStatus> {
    vec![
        TransportStatus {
            protocol: TransportProtocol::Rtmp,
            availability: TransportAvailability::Live,
            reason: "RTMP/FLV packetization and TCP publish are implemented; not validated against a real ingest"
                .into(),
        },
        TransportStatus {
            protocol: TransportProtocol::Rtmps,
            availability: if cfg!(target_os = "linux") {
                TransportAvailability::Live
            } else {
                TransportAvailability::Unavailable
            },
            reason: if cfg!(target_os = "linux") {
                "RTMPS uses fail-closed TLS 1.3 with Linux system roots; live ingest is not validated"
            } else {
                "RTMPS is unavailable because system trust roots are implemented only for Linux"
            }
            .into(),
        },
        TransportStatus {
            protocol: TransportProtocol::Srt,
            availability: TransportAvailability::Contract,
            reason: "SRT data/control packet codecs and handshake structures are implemented; caller/listener sessions are not"
                .into(),
        },
        TransportStatus {
            protocol: TransportProtocol::Whip,
            availability: TransportAvailability::Contract,
            reason: "HTTP SDP signaling and offer/answer parsing work; ICE, DTLS and SRTP media are not implemented"
                .into(),
        },
    ]
}

#[derive(Debug)]
pub enum TransportError {
    InvalidConfig(String),
    Rtmp(RtmpError),
    Io(String),
    TlsUnavailable,
    ContractOnly(String),
    Unsupported(&'static str),
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(f, "invalid transport configuration: {message}"),
            Self::Rtmp(error) => write!(f, "RTMP error: {error}"),
            Self::Io(message) => write!(f, "transport I/O error: {message}"),
            Self::TlsUnavailable => write!(f, "RTMPS requires an unavailable TLS transport"),
            Self::ContractOnly(message) => write!(f, "contract-only transport: {message}"),
            Self::Unsupported(feature) => write!(f, "unsupported transport feature: {feature}"),
        }
    }
}

impl std::error::Error for TransportError {}

impl From<RtmpError> for TransportError {
    fn from(error: RtmpError) -> Self {
        Self::Rtmp(error)
    }
}

impl From<liucast_container::ContainerError> for TransportError {
    fn from(error: liucast_container::ContainerError) -> Self {
        match error {
            liucast_container::ContainerError::Unsupported(feature) => Self::Unsupported(feature),
            other => Self::InvalidConfig(other.to_string()),
        }
    }
}

fn retryable_rtmp(error: &RtmpError) -> bool {
    matches!(error, RtmpError::Io(_))
}

fn sink_error(error: TransportError) -> SinkError {
    let retryable = matches!(
        &error,
        TransportError::Rtmp(RtmpError::Io(_)) | TransportError::Io(_)
    );
    SinkError {
        message: error.to_string(),
        retryable,
    }
}

#[derive(Clone)]
pub struct RtmpSinkConfig {
    pub server_url: String,
    pub stream_key: String,
    pub timeout: Duration,
    pub video: Option<CodecConfig>,
    pub audio: Option<CodecConfig>,
}

impl fmt::Debug for RtmpSinkConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RtmpSinkConfig")
            .field("server_url", &self.server_url)
            .field("stream_key", &"<redacted>")
            .field("timeout", &self.timeout)
            .field("video", &self.video.as_ref().map(|config| config.codec))
            .field("audio", &self.audio.as_ref().map(|config| config.codec))
            .finish()
    }
}

fn validate_rtmp_config(config: &RtmpSinkConfig) -> Result<(), TransportError> {
    if let Some(video) = &config.video {
        if video.codec == Codec::Video(VideoCodec::RawRgba) {
            return Err(TransportError::Unsupported(
                "RTMP does not accept RAW/synthetic video; encode H.264 first",
            ));
        }
        if video.codec != Codec::Video(VideoCodec::H264) {
            return Err(TransportError::Unsupported("RTMP video codec"));
        }
        if video.codec_private.is_empty() {
            return Err(TransportError::InvalidConfig(
                "H.264 RTMP track needs avcC".into(),
            ));
        }
    }
    if let Some(audio) = &config.audio {
        if audio.codec != Codec::Audio(AudioCodec::AacLc) {
            return Err(TransportError::Unsupported("RTMP audio codec"));
        }
        if audio.codec_private.is_empty() {
            return Err(TransportError::InvalidConfig(
                "AAC RTMP track needs AudioSpecificConfig".into(),
            ));
        }
    }
    Ok(())
}

fn send_sequence_headers<T: Transport>(
    client: &mut RtmpClient<T>,
    video: &Option<CodecConfig>,
    audio: &Option<CodecConfig>,
) -> Result<(), TransportError> {
    if let Some(video) = video {
        if video.codec != Codec::Video(VideoCodec::H264) {
            return Err(TransportError::Unsupported("RTMP video codec"));
        }
        if video.codec_private.is_empty() {
            return Err(TransportError::InvalidConfig(
                "H.264 RTMP track needs avcC".into(),
            ));
        }
        let mut body = vec![0x17, 0, 0, 0, 0];
        body.extend_from_slice(&video.codec_private);
        client.send_video(0, body)?;
    }
    if let Some(audio) = audio {
        if audio.codec != Codec::Audio(AudioCodec::AacLc) {
            return Err(TransportError::Unsupported("RTMP audio codec"));
        }
        if audio.codec_private.is_empty() {
            return Err(TransportError::InvalidConfig(
                "AAC RTMP track needs AudioSpecificConfig".into(),
            ));
        }
        let mut body = vec![0xaf, 0];
        body.extend_from_slice(&audio.codec_private);
        client.send_audio(0, body)?;
    }
    Ok(())
}

// TODO(opt-hw): RTMP body and chunk serialization copies each packet. Add
// reusable scratch buffers, vectored writes and SIMD FLV/AMF serialization.
fn send_rtmp_packet<T: Transport>(
    client: &mut RtmpClient<T>,
    packet: &EncodedPacket,
) -> Result<(), TransportError> {
    let timestamp = packet.pts_ms() as u32;
    match packet.codec {
        Codec::Video(VideoCodec::H264) => {
            let data = packetize_for_container(packet, packet.codec)?;
            let composition = (packet.pts_ms() as i64 - packet.dts_ms() as i64)
                .clamp(-0x80_0000, 0x7f_ffff) as i32;
            let frame_type = if packet.keyframe { 1 } else { 2 };
            let mut body = Vec::with_capacity(5 + data.len());
            body.push((frame_type << 4) | 7);
            body.push(1);
            body.push((composition >> 16) as u8);
            body.push((composition >> 8) as u8);
            body.push(composition as u8);
            body.extend_from_slice(&data);
            client.send_video(timestamp, body)?;
        }
        Codec::Audio(AudioCodec::AacLc) => {
            let data = packetize_for_container(packet, packet.codec)?;
            let mut body = Vec::with_capacity(2 + data.len());
            body.push(0xaf);
            body.push(1);
            body.extend_from_slice(&data);
            client.send_audio(timestamp, body)?;
        }
        _ => return Err(TransportError::Unsupported("RTMP media codec")),
    }
    Ok(())
}

pub struct RtmpSink {
    config: RtmpSinkConfig,
    client: RtmpClient<TcpTransport>,
    bytes_sent: u64,
}

impl RtmpSink {
    pub fn connect(config: RtmpSinkConfig) -> Result<Self, TransportError> {
        let url = RtmpUrl::parse(&config.server_url, &config.stream_key)?;
        if url.tls {
            return Err(TransportError::TlsUnavailable);
        }
        validate_rtmp_config(&config)?;
        let mut client =
            RtmpClient::connect_tcp(&config.server_url, &config.stream_key, config.timeout)?;
        client.set_chunk_size(4096)?;
        send_sequence_headers(&mut client, &config.video, &config.audio)?;
        Ok(Self {
            config,
            client,
            bytes_sent: 0,
        })
    }

    pub fn bytes_sent(&self) -> u64 {
        self.bytes_sent
    }
}

impl PacketSink for RtmpSink {
    fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
        send_rtmp_packet(&mut self.client, packet)
            .map(|()| self.bytes_sent += packet.data.len() as u64)
            .map_err(sink_error)
    }

    fn reconnect(&mut self) -> Result<(), SinkError> {
        let url = RtmpUrl::parse(&self.config.server_url, &self.config.stream_key)
            .map_err(|error| SinkError::fatal(error.to_string()))?;
        if url.tls {
            return Err(SinkError::fatal(
                "RTMPS cannot reconnect through plain RTMP",
            ));
        }
        let mut client = RtmpClient::connect_tcp(
            &self.config.server_url,
            &self.config.stream_key,
            self.config.timeout,
        )
        .map_err(|error| SinkError {
            message: error.to_string(),
            retryable: retryable_rtmp(&error),
        })?;
        client.set_chunk_size(4096).map_err(|error| SinkError {
            message: error.to_string(),
            retryable: false,
        })?;
        send_sequence_headers(&mut client, &self.config.video, &self.config.audio)
            .map_err(sink_error)?;
        self.client = client;
        Ok(())
    }
}

pub struct RtmpsSink {
    config: RtmpSinkConfig,
    tls: Box<dyn TlsConnector + Send>,
    client: Option<RtmpClient<Box<dyn Transport + Send>>>,
}

impl RtmpsSink {
    pub fn new(config: RtmpSinkConfig, tls: Box<dyn TlsConnector + Send>) -> Self {
        Self {
            config,
            tls,
            client: None,
        }
    }

    pub fn with_system_tls(config: RtmpSinkConfig) -> Self {
        Self::new(config, Box::new(SystemTls::new()))
    }

    fn connect(&mut self) -> Result<(), TransportError> {
        let url = RtmpUrl::parse(&self.config.server_url, &self.config.stream_key)?;
        if !url.tls {
            return Err(TransportError::InvalidConfig(
                "RTMPS requires an rtmps:// URL".into(),
            ));
        }
        validate_rtmp_config(&self.config)?;
        let transport = self
            .tls
            .connect_tls(&url.host, url.port, self.config.timeout)
            .map_err(|error| match error {
                liucast_net::NetError::Unsupported(_) => TransportError::TlsUnavailable,
                other => TransportError::Io(other.to_string()),
            })?;
        let mut client = RtmpClient::new(url, transport);
        client.handshake()?;
        client.send_connect()?;
        client.publish()?;
        client.set_chunk_size(4096)?;
        send_sequence_headers(&mut client, &self.config.video, &self.config.audio)?;
        self.client = Some(client);
        Ok(())
    }
}

impl PacketSink for RtmpsSink {
    fn send(&mut self, packet: &EncodedPacket) -> Result<(), SinkError> {
        if self.client.is_none() {
            self.connect().map_err(sink_error)?;
        }
        let client = self
            .client
            .as_mut()
            .ok_or_else(|| SinkError::retryable("RTMPS client is unavailable"))?;
        send_rtmp_packet(client, packet).map_err(sink_error)
    }

    fn reconnect(&mut self) -> Result<(), SinkError> {
        self.client = None;
        self.connect().map_err(sink_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_codec::{AudioParameters, FrameRate, VideoParameters};
    use liucast_net::NoTls;

    #[test]
    fn protocol_statuses_are_explicit() {
        let statuses = protocol_statuses();
        assert_eq!(statuses[0].availability, TransportAvailability::Live);
        let expected_rtmps = if cfg!(target_os = "linux") {
            TransportAvailability::Live
        } else {
            TransportAvailability::Unavailable
        };
        assert_eq!(statuses[1].availability, expected_rtmps);
        assert_eq!(statuses[2].availability, TransportAvailability::Contract);
        assert_eq!(statuses[3].availability, TransportAvailability::Contract);
        assert!(!statuses[1].reason.contains("TODO"));
    }

    #[test]
    fn injected_unavailable_tls_fails_closed_and_redacts_config() {
        let config = RtmpSinkConfig {
            server_url: "rtmps://example.com/live".into(),
            stream_key: "secret".into(),
            timeout: Duration::from_millis(1),
            video: Some(
                CodecConfig::video(VideoParameters::new(
                    VideoCodec::H264,
                    16,
                    16,
                    FrameRate::fps(30),
                ))
                .unwrap(),
            ),
            audio: Some(
                CodecConfig::audio(AudioParameters::new(AudioCodec::AacLc, 48_000, 2)).unwrap(),
            ),
        };
        assert!(!format!("{config:?}").contains("secret"));
        let mut sink = RtmpsSink::new(config, Box::new(NoTls));
        assert!(matches!(
            sink.connect(),
            Err(TransportError::TlsUnavailable)
        ));
    }

    #[test]
    fn rejects_raw_synthetic_video_before_opening_a_connection() {
        let config = RtmpSinkConfig {
            server_url: "rtmp://127.0.0.1:1/live".into(),
            stream_key: "secret".into(),
            timeout: Duration::from_millis(50),
            video: Some(
                CodecConfig::video(VideoParameters::new(
                    VideoCodec::RawRgba,
                    16,
                    16,
                    FrameRate::fps(30),
                ))
                .unwrap(),
            ),
            audio: None,
        };
        assert!(matches!(
            RtmpSink::connect(config),
            Err(TransportError::Unsupported(message))
                if message.contains("RAW/synthetic")
        ));
    }

    #[test]
    fn rejects_non_tls_rtmps_urls() {
        let config = RtmpSinkConfig {
            server_url: "rtmp://example.com/live".into(),
            stream_key: "secret".into(),
            timeout: Duration::from_millis(1),
            video: None,
            audio: None,
        };
        let mut sink = RtmpsSink::with_system_tls(config);
        assert!(matches!(
            sink.connect(),
            Err(TransportError::InvalidConfig(_))
        ));
    }
}
