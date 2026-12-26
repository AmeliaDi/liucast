use std::collections::BTreeMap;

use liucast_codec::{AudioCodec, Codec, CodecConfig, VideoCodec};
use liucast_encoding::base64_encode;
use liucast_net::Transport;

use crate::TransportError;

#[derive(Clone)]
pub struct WhipConfig {
    pub endpoint_url: String,
    pub bearer_token: Option<String>,
    pub video: Option<CodecConfig>,
    pub audio: Option<CodecConfig>,
    pub ice_ufrag: String,
    pub ice_pwd: String,
    pub dtls_fingerprint: String,
}

impl std::fmt::Debug for WhipConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WhipConfig")
            .field("endpoint_url", &self.endpoint_url)
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "<redacted>"),
            )
            .field("video", &self.video.as_ref().map(|config| config.codec))
            .field("audio", &self.audio.as_ref().map(|config| config.codec))
            .field("ice_ufrag", &self.ice_ufrag)
            .field("ice_pwd", &"<redacted>")
            .field("dtls_fingerprint", &self.dtls_fingerprint)
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SdpAnswer {
    pub raw: String,
    pub ice_ufrag: Option<String>,
    pub ice_pwd: Option<String>,
    pub fingerprint: Option<String>,
    pub setup: Option<String>,
}

impl SdpAnswer {
    pub fn parse(raw: String) -> Self {
        let mut answer = Self {
            raw,
            ice_ufrag: None,
            ice_pwd: None,
            fingerprint: None,
            setup: None,
        };
        for line in answer.raw.lines() {
            if let Some(value) = line.strip_prefix("a=ice-ufrag:") {
                answer.ice_ufrag = Some(value.trim().into());
            } else if let Some(value) = line.strip_prefix("a=ice-pwd:") {
                answer.ice_pwd = Some(value.trim().into());
            } else if let Some(value) = line.strip_prefix("a=fingerprint:") {
                answer.fingerprint = Some(value.trim().into());
            } else if let Some(value) = line.strip_prefix("a=setup:") {
                answer.setup = Some(value.trim().into());
            }
        }
        answer
    }
}

pub struct SdpOffer {
    pub sdp: String,
}

impl SdpOffer {
    pub fn from_configs(
        video: Option<&CodecConfig>,
        audio: Option<&CodecConfig>,
        ice_ufrag: &str,
        ice_pwd: &str,
        fingerprint: &str,
    ) -> Result<Self, TransportError> {
        if video.is_none() && audio.is_none() {
            return Err(TransportError::InvalidConfig(
                "WHIP offer needs at least one media section".into(),
            ));
        }
        let mut sdp = String::new();
        sdp.push_str("v=0\r\n");
        sdp.push_str("o=- 0 0 IN IP4 127.0.0.1\r\n");
        sdp.push_str("s=LiuCast\r\n");
        sdp.push_str("t=0 0\r\n");
        let mut mids = Vec::new();
        if video.is_some() {
            mids.push("0");
        }
        if audio.is_some() {
            mids.push("1");
        }
        sdp.push_str(&format!("a=group:BUNDLE {}\r\n", mids.join(" ")));
        if let Some(video) = video {
            sdp.push_str("m=video 9 UDP/TLS/RTP/SAVPF 96\r\n");
            sdp.push_str("c=IN IP4 0.0.0.0\r\n");
            sdp.push_str("a=mid:0\r\n");
            sdp.push_str("a=sendonly\r\n");
            sdp.push_str("a=rtcp-mux\r\n");
            sdp.push_str(&format!("a=ice-ufrag:{ice_ufrag}\r\n"));
            sdp.push_str(&format!("a=ice-pwd:{ice_pwd}\r\n"));
            sdp.push_str(&format!("a=fingerprint:{fingerprint}\r\n"));
            sdp.push_str("a=setup:actpass\r\n");
            match video.codec {
                Codec::Video(VideoCodec::H264) => {
                    let profile_level = if video.codec_private.len() >= 4 {
                        format!(
                            "{:02x}{:02x}{:02x}",
                            video.codec_private[1], video.codec_private[2], video.codec_private[3]
                        )
                    } else {
                        "42001f".into()
                    };
                    let mut parameter_sets = Vec::new();
                    for nal in liucast_codec::bitstream::split_annex_b(&video.bitstream_header)
                        .unwrap_or_default()
                    {
                        if nal
                            .first()
                            .is_some_and(|header| header & 0x1f == 7 || header & 0x1f == 8)
                        {
                            parameter_sets.push(base64_encode(nal));
                        }
                    }
                    sdp.push_str("a=rtpmap:96 H264/90000\r\n");
                    sdp.push_str(&format!(
                        "a=fmtp:96 packetization-mode=1;profile-level-id={profile_level};sprop-parameter-sets={}\r\n",
                        parameter_sets.join(",")
                    ));
                }
                Codec::Video(VideoCodec::H265) => {
                    sdp.push_str("a=rtpmap:96 H265/90000\r\n");
                    sdp.push_str("a=fmtp:96 profile-id=1\r\n");
                }
                Codec::Video(VideoCodec::Av1) => {
                    sdp.push_str("a=rtpmap:96 AV1/90000\r\n");
                    sdp.push_str("a=fmtp:96 profile=0\r\n");
                }
                Codec::Video(VideoCodec::Vp9) => {
                    sdp.push_str("a=rtpmap:96 VP9/90000\r\n");
                    sdp.push_str("a=fmtp:96 profile-id=0\r\n");
                }
                Codec::Video(VideoCodec::RawRgba) => {
                    return Err(TransportError::Unsupported("raw video over WHIP"))
                }
                Codec::Audio(_) => {
                    return Err(TransportError::InvalidConfig(
                        "audio codec in video SDP section".into(),
                    ))
                }
            }
        }
        if let Some(audio) = audio {
            match audio.codec {
                Codec::Audio(AudioCodec::Opus) => {
                    sdp.push_str("m=audio 9 UDP/TLS/RTP/SAVPF 111\r\n");
                    sdp.push_str("c=IN IP4 0.0.0.0\r\n");
                    sdp.push_str("a=mid:1\r\n");
                    sdp.push_str("a=sendonly\r\n");
                    sdp.push_str("a=rtcp-mux\r\n");
                    sdp.push_str(&format!("a=ice-ufrag:{ice_ufrag}\r\n"));
                    sdp.push_str(&format!("a=ice-pwd:{ice_pwd}\r\n"));
                    sdp.push_str(&format!("a=fingerprint:{fingerprint}\r\n"));
                    sdp.push_str("a=setup:actpass\r\n");
                    sdp.push_str("a=rtpmap:111 opus/48000/2\r\n");
                    sdp.push_str("a=fmtp:111 minptime=10;useinbandfec=1\r\n");
                }
                Codec::Audio(AudioCodec::AacLc) => {
                    sdp.push_str("m=audio 9 UDP/TLS/RTP/SAVPF 97\r\n");
                    sdp.push_str("c=IN IP4 0.0.0.0\r\n");
                    sdp.push_str("a=mid:1\r\n");
                    sdp.push_str("a=sendonly\r\n");
                    sdp.push_str("a=rtcp-mux\r\n");
                    sdp.push_str(&format!("a=ice-ufrag:{ice_ufrag}\r\n"));
                    sdp.push_str(&format!("a=ice-pwd:{ice_pwd}\r\n"));
                    sdp.push_str(&format!("a=fingerprint:{fingerprint}\r\n"));
                    sdp.push_str("a=setup:actpass\r\n");
                    sdp.push_str("a=rtpmap:97 MPEG4-GENERIC/48000/2\r\n");
                    sdp.push_str(
                        "a=fmtp:97 streamtype=5;profile-level-id=1;mode=AAC-hbr;sizelength=13;indexlength=3;indexdeltalength=3\r\n",
                    );
                }
                _ => return Err(TransportError::Unsupported("audio codec over WHIP")),
            }
        }
        Ok(Self { sdp })
    }
}

pub struct WhipSession {
    pub location: String,
    pub answer: SdpAnswer,
}

pub struct WhipClient<T: Transport> {
    transport: T,
    config: WhipConfig,
}

impl<T: Transport> WhipClient<T> {
    pub fn new(transport: T, config: WhipConfig) -> Self {
        Self { transport, config }
    }

    pub fn publish(&mut self) -> Result<WhipSession, TransportError> {
        let (tls, host, port, path) = parse_http_url(&self.config.endpoint_url)?;
        if tls {
            return Err(TransportError::TlsUnavailable);
        }
        let offer = SdpOffer::from_configs(
            self.config.video.as_ref(),
            self.config.audio.as_ref(),
            &self.config.ice_ufrag,
            &self.config.ice_pwd,
            &self.config.dtls_fingerprint,
        )?;
        let response = self.request("POST", &path, &host, port, Some(&offer.sdp))?;
        if response.status != 201 && response.status != 200 {
            return Err(TransportError::InvalidConfig(format!(
                "WHIP endpoint returned HTTP {}",
                response.status
            )));
        }
        let location = response.headers.get("location").cloned().ok_or_else(|| {
            TransportError::InvalidConfig("WHIP response is missing Location".into())
        })?;
        let answer_sdp = String::from_utf8(response.body)
            .map_err(|_| TransportError::InvalidConfig("WHIP answer is not UTF-8".into()))?;
        Ok(WhipSession {
            location,
            answer: SdpAnswer::parse(answer_sdp),
        })
    }

    pub fn delete(&mut self, location: &str) -> Result<(), TransportError> {
        let (tls, host, port, path) = parse_http_url(location)?;
        if tls {
            return Err(TransportError::TlsUnavailable);
        }
        let response = self.request("DELETE", &path, &host, port, None)?;
        if (200..300).contains(&response.status) {
            Ok(())
        } else {
            Err(TransportError::InvalidConfig(format!(
                "WHIP delete returned HTTP {}",
                response.status
            )))
        }
    }

    fn request(
        &mut self,
        method: &str,
        path: &str,
        host: &str,
        port: u16,
        body: Option<&str>,
    ) -> Result<HttpResponse, TransportError> {
        let body = body.unwrap_or("");
        let host_header = if port == 80 {
            host.to_string()
        } else {
            format!("{host}:{port}")
        };
        let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {host_header}\r\n");
        if body.is_empty() {
            request.push_str("Content-Length: 0\r\n");
        } else {
            request.push_str(&format!("Content-Length: {}\r\n", body.len()));
            request.push_str("Content-Type: application/sdp\r\n");
        }
        if let Some(token) = &self.config.bearer_token {
            request.push_str(&format!("Authorization: Bearer {token}\r\n"));
        }
        request.push_str("Connection: close\r\n\r\n");
        request.push_str(body);
        self.transport
            .write_all(request.as_bytes())
            .map_err(|error| TransportError::Io(error.to_string()))?;
        self.transport
            .flush()
            .map_err(|error| TransportError::Io(error.to_string()))?;
        let mut response = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let read = self
                .transport
                .read(&mut buffer)
                .map_err(|error| TransportError::Io(error.to_string()))?;
            if read == 0 {
                break;
            }
            response.extend_from_slice(&buffer[..read]);
            if let Some(parsed) = parse_http_response(&response) {
                let expected = parsed.body_offset + parsed.content_length;
                if response.len() >= expected {
                    break;
                }
            }
        }
        let parsed = parse_http_response(&response)
            .ok_or_else(|| TransportError::Io("incomplete WHIP HTTP response".into()))?;
        Ok(HttpResponse {
            status: parsed.status,
            headers: parsed.headers,
            body: response[parsed.body_offset..].to_vec(),
        })
    }
}

struct HttpResponse {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

struct ParsedResponse {
    status: u16,
    headers: BTreeMap<String, String>,
    content_length: usize,
    body_offset: usize,
}

fn parse_http_response(data: &[u8]) -> Option<ParsedResponse> {
    let header_end = data.windows(4).position(|window| window == b"\r\n\r\n")? + 4;
    let header_text = std::str::from_utf8(&data[..header_end]).ok()?;
    let mut lines = header_text.split("\r\n");
    let status = lines
        .next()?
        .split_whitespace()
        .nth(1)?
        .parse::<u16>()
        .ok()?;
    let mut headers = BTreeMap::new();
    let mut content_length = 0;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim().to_string();
            if name == "content-length" {
                content_length = value.parse().unwrap_or(0);
            }
            headers.insert(name, value);
        }
    }
    Some(ParsedResponse {
        status,
        headers,
        content_length,
        body_offset: header_end,
    })
}

fn parse_http_url(url: &str) -> Result<(bool, String, u16, String), TransportError> {
    let (tls, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(TransportError::InvalidConfig(
            "WHIP URL must use http:// or https://".into(),
        ));
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() => {
            let port = port
                .parse::<u16>()
                .map_err(|_| TransportError::InvalidConfig("invalid WHIP port".into()))?;
            (host.to_string(), port)
        }
        _ => (authority.to_string(), if tls { 443 } else { 80 }),
    };
    if host.is_empty() {
        return Err(TransportError::InvalidConfig(
            "WHIP URL is missing host".into(),
        ));
    }
    Ok((tls, host, port, format!("/{path}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_codec::{AudioParameters, FrameRate, VideoParameters};
    use liucast_net::MemoryTransport;

    #[test]
    fn offer_contains_h264_and_opus_media_sections() {
        let video = CodecConfig::video(VideoParameters::new(
            VideoCodec::H264,
            1280,
            720,
            FrameRate::fps(30),
        ))
        .unwrap();
        let audio = CodecConfig::audio(AudioParameters::new(AudioCodec::Opus, 48_000, 2)).unwrap();
        let offer =
            SdpOffer::from_configs(Some(&video), Some(&audio), "ufrag", "pwd", "sha-256 AA:BB")
                .unwrap();
        assert!(offer.sdp.contains("m=video"));
        assert!(offer.sdp.contains("H264/90000"));
        assert!(offer.sdp.contains("m=audio"));
        assert!(offer.sdp.contains("opus/48000/2"));
        assert!(offer.sdp.contains("a=ice-ufrag:ufrag"));
    }

    #[test]
    fn whip_client_posts_sdp_and_parses_answer() {
        let answer = "v=0\r\na=ice-ufrag:remote\r\na=ice-pwd:remotepwd\r\na=fingerprint:sha-256 CC:DD\r\na=setup:active\r\n";
        let response = format!(
            "HTTP/1.1 201 Created\r\nLocation: http://localhost/whip/session/1\r\nContent-Length: {}\r\n\r\n{}",
            answer.len(),
            answer
        );
        let transport = MemoryTransport::new(response.into_bytes());
        let config = WhipConfig {
            endpoint_url: "http://localhost/whip/publish".into(),
            bearer_token: Some("secret".into()),
            video: Some(
                CodecConfig::video(VideoParameters::new(
                    VideoCodec::H264,
                    16,
                    16,
                    FrameRate::fps(30),
                ))
                .unwrap(),
            ),
            audio: None,
            ice_ufrag: "local".into(),
            ice_pwd: "localpwd".into(),
            dtls_fingerprint: "sha-256 AA:BB".into(),
        };
        let mut client = WhipClient::new(transport, config);
        let session = client.publish().unwrap();
        assert_eq!(session.location, "http://localhost/whip/session/1");
        assert_eq!(session.answer.ice_ufrag.as_deref(), Some("remote"));
        assert!(session.answer.fingerprint.is_some());
    }

    #[test]
    fn https_whip_requires_tls_contract() {
        let transport = MemoryTransport::new(Vec::new());
        let config = WhipConfig {
            endpoint_url: "https://example.com/whip".into(),
            bearer_token: None,
            video: None,
            audio: None,
            ice_ufrag: "u".into(),
            ice_pwd: "p".into(),
            dtls_fingerprint: "sha-256 00".into(),
        };
        let mut client = WhipClient::new(transport, config);
        assert!(matches!(
            client.publish(),
            Err(TransportError::TlsUnavailable)
        ));
    }
}
