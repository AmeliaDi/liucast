use std::fmt;

#[derive(Clone, Eq, PartialEq)]
pub struct RtmpUrl {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub app: String,
    pub stream_key: String,
}

impl fmt::Debug for RtmpUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RtmpUrl")
            .field("tls", &self.tls)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("app", &self.app)
            .field("stream_key", &"<redacted>")
            .finish()
    }
}

impl RtmpUrl {
    pub fn parse(server_url: &str, stream_key: &str) -> Result<Self, RtmpError> {
        let (tls, rest) = if let Some(rest) = server_url.strip_prefix("rtmp://") {
            (false, rest)
        } else if let Some(rest) = server_url.strip_prefix("rtmps://") {
            (true, rest)
        } else {
            return Err(RtmpError::InvalidUrl(
                "URL must start with rtmp:// or rtmps://".into(),
            ));
        };
        if stream_key.trim().is_empty() {
            return Err(RtmpError::MissingStreamKey);
        }

        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        if authority.is_empty() {
            return Err(RtmpError::InvalidUrl("missing host".into()));
        }
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() => {
                let port = port
                    .parse::<u16>()
                    .map_err(|_| RtmpError::InvalidUrl("invalid port".into()))?;
                (host, port)
            }
            _ => (authority, if tls { 443 } else { 1935 }),
        };
        if host.is_empty() || path.is_empty() {
            return Err(RtmpError::InvalidUrl("missing application path".into()));
        }

        Ok(Self {
            tls,
            host: host.to_string(),
            port,
            app: path.trim_matches('/').to_string(),
            stream_key: stream_key.to_string(),
        })
    }

    pub fn tc_url(&self) -> String {
        let scheme = if self.tls { "rtmps" } else { "rtmp" };
        format!("{scheme}://{}:{}/{}", self.host, self.port, self.app)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RtmpError {
    InvalidUrl(String),
    MissingStreamKey,
    TlsUnavailable,
    Io(String),
    Protocol(&'static str),
    Amf(&'static str),
    Encode(&'static str),
}

impl fmt::Display for RtmpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(message) => write!(f, "invalid RTMP URL: {message}"),
            Self::MissingStreamKey => write!(f, "stream key is required"),
            Self::TlsUnavailable => write!(f, "RTMPS requires an unavailable TLS transport"),
            Self::Io(message) => write!(f, "RTMP I/O error: {message}"),
            Self::Protocol(message) => write!(f, "RTMP protocol error: {message}"),
            Self::Amf(message) => write!(f, "AMF error: {message}"),
            Self::Encode(message) => write!(f, "RTMP encoding error: {message}"),
        }
    }
}

impl std::error::Error for RtmpError {}

impl From<liucast_net::NetError> for RtmpError {
    fn from(error: liucast_net::NetError) -> Self {
        Self::Io(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_twitch_and_custom_urls() {
        let url = RtmpUrl::parse("rtmp://live.twitch.tv/app", "live_secret").unwrap();
        assert_eq!(url.host, "live.twitch.tv");
        assert_eq!(url.port, 1935);
        assert_eq!(url.app, "app");
        assert_eq!(url.stream_key, "live_secret");
        assert_eq!(url.tc_url(), "rtmp://live.twitch.tv:1935/app");
        assert!(!format!("{url:?}").contains("live_secret"));

        let tls = RtmpUrl::parse("rtmps://example.com:444/live", "key").unwrap();
        assert!(tls.tls);
        assert_eq!(tls.port, 444);
    }

    #[test]
    fn rejects_invalid_urls() {
        assert!(RtmpUrl::parse("https://example.com/live", "key").is_err());
        assert!(RtmpUrl::parse("rtmp://host/app", "").is_err());
        assert!(RtmpUrl::parse("rtmp://host", "key").is_err());
    }

    #[test]
    fn malformed_urls_never_panic() {
        let inputs = [
            "",
            "rtmp://",
            "rtmp://:",
            "rtmp://:1935/app",
            "rtmp://host:99999/app",
            "rtmp://host:abc/app",
            "rtmps:///app",
            "rtmps://[::1]:443/app",
            "rtmp://host/",
            "rtmp://host//",
            "rtmp://host/app\0key",
        ];
        for input in inputs {
            let _ = RtmpUrl::parse(input, "key");
        }
        let mut state = 0x0bad_f00d_dead_beef_u64;
        for _ in 0..500 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let len = ((state >> 16) % 48) as usize;
            let mut input = String::from("rtmp://");
            for index in 0..len {
                let byte = b'a' + ((state >> (index % 24)) as u8 % 26);
                input.push(byte as char);
            }
            let _ = RtmpUrl::parse(&input, "key");
        }
    }
}
