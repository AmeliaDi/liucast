//! Honest TikTok integration boundary.
//!
//! TikTok's official Live API (ingest and live event access) is gated behind
//! an approval process; `PlatformKind::TikTok` therefore stays in
//! `ApiAccess::RequiresApproval` and the UI module keeps its `Contract`
//! state. This module does **not** claim official support.
//!
//! What it provides instead is a clearly labeled *unofficial local bridge*: a
//! loopback HTTP endpoint that accepts `POST` requests shaped like
//! `{"type":"chat|gift|follow|share|like|donation", "user":"...", "text":"...",
//! "coins": 12, "amount_cents": 500, "currency": "EUR"}` from a user-run
//! bridge process and turns them into `WidgetEvent`s for the widget bus.
//! An optional shared secret must be sent in the `X-TikTok-Bridge-Secret`
//! header; when configured, requests without a matching secret are rejected
//! with `401`.
//!
//! Security notes:
//! - the server only binds loopback by default when constructed through
//!   `bind_loopback`; `bind` accepts any `SocketAddr` chosen by the caller;
//! - requests are capped at 64 KiB and nonblocking so a stuck client never
//!   blocks the caller's UI loop.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

use liucast_widget::{
    AlertEvent, ChatMessage, DonationEvent, EventOrigin, EventSource, EventTopic, WidgetEvent,
    WidgetEventKind, WidgetPayload,
};

pub const TIKTOK_BRIDGE_IS_UNOFFICIAL: bool = true;
pub const DEFAULT_TIKTOK_BRIDGE_MAX_BODY: usize = 64 * 1024;
const DEFAULT_CONNECTION_TIMEOUT: Duration = Duration::from_millis(250);
const MAX_CONNECTIONS_PER_POLL: usize = 8;

#[derive(Clone)]
pub struct TikTokBridgeConfig {
    pub shared_secret: Option<String>,
    pub connector_id: u64,
    pub max_body: usize,
}

impl Default for TikTokBridgeConfig {
    fn default() -> Self {
        Self {
            shared_secret: None,
            connector_id: 0,
            max_body: DEFAULT_TIKTOK_BRIDGE_MAX_BODY,
        }
    }
}

impl TikTokBridgeConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_secret(mut self, secret: impl Into<String>) -> Self {
        let secret = secret.into();
        self.shared_secret = (!secret.is_empty()).then_some(secret);
        self
    }

    pub fn with_connector_id(mut self, connector_id: u64) -> Self {
        self.connector_id = connector_id;
        self
    }
}

impl fmt::Debug for TikTokBridgeConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TikTokBridgeConfig")
            .field(
                "shared_secret",
                &liucast_log::secret_presence(self.shared_secret.as_deref()),
            )
            .field("connector_id", &self.connector_id)
            .field("max_body", &self.max_body)
            .finish()
    }
}

#[derive(Debug)]
pub enum TikTokBridgeError {
    InvalidPayload(String),
    Unsupported(&'static str),
    Io(String),
}

impl fmt::Display for TikTokBridgeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPayload(message) => {
                write!(formatter, "invalid TikTok bridge payload: {message}")
            }
            Self::Unsupported(feature) => {
                write!(formatter, "TikTok bridge unsupported: {feature}")
            }
            Self::Io(message) => write!(formatter, "TikTok bridge I/O error: {message}"),
        }
    }
}

impl std::error::Error for TikTokBridgeError {}

/// Parses one JSON object (or an array of objects) produced by an external
/// TikTok bridge and maps it to widget events. Unknown `type` values are
/// rejected rather than silently dropped, so the bridge operator sees errors.
pub fn parse_bridge_payload(
    json: &str,
    connector_id: u64,
) -> Result<Vec<WidgetEvent>, TikTokBridgeError> {
    let root = liucast_encoding::parse_json(json)
        .map_err(|error| TikTokBridgeError::InvalidPayload(error.to_string()))?;
    let mut events = Vec::new();
    match &root {
        liucast_encoding::JsonValue::Array(items) => {
            for item in items {
                events.push(event_from_object(item, connector_id)?);
            }
        }
        liucast_encoding::JsonValue::Object(_) => {
            events.push(event_from_object(&root, connector_id)?);
        }
        _ => {
            return Err(TikTokBridgeError::InvalidPayload(
                "payload must be a JSON object or array of objects".into(),
            ))
        }
    }
    Ok(events)
}

fn event_from_object(
    value: &liucast_encoding::JsonValue,
    connector_id: u64,
) -> Result<WidgetEvent, TikTokBridgeError> {
    use liucast_encoding::JsonValue;
    if !matches!(value, JsonValue::Object(_)) {
        return Err(TikTokBridgeError::InvalidPayload(
            "each payload entry must be a JSON object".into(),
        ));
    }
    let kind = value
        .get("type")
        .and_then(JsonValue::as_str)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let user = value
        .get("user")
        .or_else(|| value.get("username"))
        .and_then(JsonValue::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or("tiktok_viewer")
        .to_string();
    let text = value
        .get("text")
        .or_else(|| value.get("message"))
        .or_else(|| value.get("comment"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_string();
    let amount_cents = value
        .get("amount_cents")
        .and_then(JsonValue::as_f64)
        .filter(|amount| *amount > 0.0)
        .map(|amount| amount.round() as u64);
    let currency = value
        .get("currency")
        .and_then(JsonValue::as_str)
        .filter(|currency| !currency.is_empty())
        .unwrap_or("USD")
        .to_string();
    let coins = value
        .get("coins")
        .and_then(JsonValue::as_f64)
        .filter(|coins| *coins > 0.0)
        .map(|coins| coins.round() as u64);

    match kind.as_str() {
        "chat" => Ok(WidgetEvent::new(
            EventSource::new(connector_id, EventTopic::Chat),
            WidgetEventKind::Chat,
            WidgetPayload::Chat(ChatMessage {
                author: user,
                text,
                color: None,
                badges: Vec::new(),
            }),
            EventOrigin::Live,
        )),
        "donation" | "superchat" if amount_cents.is_some() => Ok(WidgetEvent::new(
            EventSource::new(connector_id, EventTopic::Donations),
            WidgetEventKind::Donation,
            WidgetPayload::Donation(DonationEvent {
                username: user,
                amount_cents: amount_cents.unwrap_or(0),
                currency,
                message: text,
            }),
            EventOrigin::Live,
        )),
        "donation" | "superchat" => Err(TikTokBridgeError::InvalidPayload(
            "donation bridge events require amount_cents > 0".into(),
        )),
        "gift" | "follow" | "share" | "like" | "member" | "subscription" => {
            let mut message = text;
            if message.is_empty() {
                message = match (kind.as_str(), coins) {
                    ("gift", Some(coins)) => format!("envió un regalo ({coins} monedas)"),
                    ("follow", _) => "te ha seguido".to_string(),
                    ("share", _) => "compartió el directo".to_string(),
                    ("like", _) => "le gustó el directo".to_string(),
                    _ => kind.clone(),
                };
            }
            Ok(WidgetEvent::new(
                EventSource::new(connector_id, EventTopic::Alerts),
                WidgetEventKind::Alert,
                WidgetPayload::Alert(AlertEvent {
                    kind,
                    username: user,
                    message,
                }),
                EventOrigin::Live,
            ))
        }
        "" => Err(TikTokBridgeError::InvalidPayload(
            "missing `type` field".into(),
        )),
        other => Err(TikTokBridgeError::InvalidPayload(format!(
            "unknown bridge event type `{other}`"
        ))),
    }
}

/// Loopback webhook server fed by a user-run local bridge. It is explicitly
/// unofficial and never flips TikTok's platform state to `Live`.
pub struct TikTokBridgeServer {
    listener: TcpListener,
    config: TikTokBridgeConfig,
    last_events: Vec<WidgetEvent>,
}

impl TikTokBridgeServer {
    /// Binds the given address. Callers should normally use loopback.
    pub fn bind(addr: SocketAddr, config: TikTokBridgeConfig) -> Result<Self, TikTokBridgeError> {
        let listener =
            TcpListener::bind(addr).map_err(|error| TikTokBridgeError::Io(error.to_string()))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| TikTokBridgeError::Io(error.to_string()))?;
        liucast_log::info!(
            "platform::tiktok_bridge",
            "unofficial local bridge listening on {} (secret {})",
            listener
                .local_addr()
                .map(|value| value.to_string())
                .unwrap_or_else(|_| "unknown".into()),
            liucast_log::secret_presence(config.shared_secret.as_deref())
        );
        Ok(Self {
            listener,
            config,
            last_events: Vec::new(),
        })
    }

    pub fn bind_loopback(port: u16, config: TikTokBridgeConfig) -> Result<Self, TikTokBridgeError> {
        Self::bind(SocketAddr::from(([127, 0, 0, 1], port)), config)
    }

    pub fn local_addr(&self) -> Result<SocketAddr, TikTokBridgeError> {
        self.listener
            .local_addr()
            .map_err(|error| TikTokBridgeError::Io(error.to_string()))
    }

    pub fn config(&self) -> &TikTokBridgeConfig {
        &self.config
    }

    /// Drains pending connections without blocking, returning the widget
    /// events accepted during this poll.
    pub fn poll(&mut self) -> Vec<WidgetEvent> {
        let mut events = Vec::new();
        for _ in 0..MAX_CONNECTIONS_PER_POLL {
            match self.listener.accept() {
                Ok((stream, address)) => {
                    let accepted = match self.accept_stream(stream) {
                        Ok(batch) => batch,
                        Err(error) => {
                            liucast_log::warn!(
                                "platform::tiktok_bridge",
                                "request from {} rejected: {}",
                                address,
                                error
                            );
                            Vec::new()
                        }
                    };
                    events.extend(accepted);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => {
                    liucast_log::warn!("platform::tiktok_bridge", "accept failed: {}", error);
                    break;
                }
            }
        }
        self.last_events = events.clone();
        events
    }

    pub fn take_last_batch(&mut self) -> Vec<WidgetEvent> {
        std::mem::take(&mut self.last_events)
    }

    fn accept_stream(&self, stream: TcpStream) -> Result<Vec<WidgetEvent>, TikTokBridgeError> {
        let mut stream = stream;
        stream
            .set_nonblocking(false)
            .map_err(|error| TikTokBridgeError::Io(error.to_string()))?;
        stream
            .set_read_timeout(Some(DEFAULT_CONNECTION_TIMEOUT))
            .map_err(|error| TikTokBridgeError::Io(error.to_string()))?;

        let mut buffer: Vec<u8> = Vec::with_capacity(1024);
        let header_end = loop {
            if let Some(position) = find_header_end(&buffer) {
                break position;
            }
            if buffer.len() >= self.config.max_body {
                let _ = write_http_response(&mut stream, 413, "payload too large");
                return Err(TikTokBridgeError::InvalidPayload(
                    "request exceeds max_body".into(),
                ));
            }
            let mut chunk = [0_u8; 2048];
            match stream.read(&mut chunk) {
                Ok(0) => {
                    let _ = write_http_response(&mut stream, 400, "bad request");
                    return Err(TikTokBridgeError::InvalidPayload(
                        "connection closed before headers".into(),
                    ));
                }
                Ok(count) => {
                    if buffer.len() + count > self.config.max_body {
                        let _ = write_http_response(&mut stream, 413, "payload too large");
                        return Err(TikTokBridgeError::InvalidPayload(
                            "request exceeds max_body".into(),
                        ));
                    }
                    buffer.extend_from_slice(&chunk[..count]);
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        || error.kind() == std::io::ErrorKind::TimedOut =>
                {
                    let _ = write_http_response(&mut stream, 408, "timeout");
                    return Err(TikTokBridgeError::Io("request read timeout".into()));
                }
                Err(error) => {
                    return Err(TikTokBridgeError::Io(error.to_string()));
                }
            }
        };

        let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
        let mut lines = head.split("\r\n");
        let request_line = lines.next().unwrap_or_default();
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or_default();
        if method != "POST" {
            let _ = write_http_response(&mut stream, 405, "method not allowed");
            return Err(TikTokBridgeError::InvalidPayload(
                "only POST is accepted".into(),
            ));
        }
        let mut headers = BTreeMap::new();
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
            }
        }
        if let Some(secret) = self.config.shared_secret.as_deref() {
            let supplied = headers
                .get("x-tiktok-bridge-secret")
                .map(String::as_str)
                .unwrap_or_default();
            if !constant_time_eq(supplied.as_bytes(), secret.as_bytes()) {
                let _ = write_http_response(&mut stream, 401, "unauthorized");
                return Err(TikTokBridgeError::InvalidPayload(
                    "shared secret mismatch".into(),
                ));
            }
        }
        let content_length = headers
            .get("content-length")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        if content_length > self.config.max_body {
            let _ = write_http_response(&mut stream, 413, "payload too large");
            return Err(TikTokBridgeError::InvalidPayload(
                "content-length exceeds max_body".into(),
            ));
        }
        let body_start = header_end + 4;
        while buffer.len() < body_start + content_length {
            let mut chunk = [0_u8; 2048];
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(count) => {
                    if buffer.len() + count > body_start + content_length {
                        let overflow = buffer.len() + count - (body_start + content_length);
                        buffer.extend_from_slice(&chunk[..count - overflow]);
                        break;
                    }
                    buffer.extend_from_slice(&chunk[..count]);
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        || error.kind() == std::io::ErrorKind::TimedOut =>
                {
                    break;
                }
                Err(error) => return Err(TikTokBridgeError::Io(error.to_string())),
            }
        }
        if buffer.len() < body_start + content_length {
            let _ = write_http_response(&mut stream, 400, "bad request");
            return Err(TikTokBridgeError::InvalidPayload(
                "request body shorter than Content-Length".into(),
            ));
        }
        let body = String::from_utf8_lossy(&buffer[body_start..body_start + content_length]);
        let events = parse_bridge_payload(&body, self.config.connector_id)?;
        write_http_response(&mut stream, 200, "ok")?;
        Ok(events)
    }
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    body: &str,
) -> Result<(), TikTokBridgeError> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|error| TikTokBridgeError::Io(error.to_string()))
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0_u8;
    for (a, b) in left.iter().zip(right.iter()) {
        difference |= a ^ b;
    }
    difference == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    fn send_post(address: SocketAddr, secret: Option<&str>, body: &str) -> String {
        let mut stream = TcpStream::connect(address).expect("connect to bridge");
        let mut request = format!(
            "POST /hook HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        if let Some(secret) = secret {
            request.push_str(&format!("X-TikTok-Bridge-Secret: {secret}\r\n"));
        }
        request.push_str("\r\n");
        request.push_str(body);
        stream.write_all(request.as_bytes()).expect("write request");
        stream.flush().expect("flush");
        let mut response = String::new();
        let _ = stream.read_to_string(&mut response);
        response
    }

    #[test]
    fn parses_chat_alert_and_donation_payloads() {
        let chat = parse_bridge_payload(r#"{"type":"chat","user":"ana","text":"hola"}"#, 4)
            .expect("chat payload");
        assert_eq!(chat.len(), 1);
        assert_eq!(chat[0].kind, WidgetEventKind::Chat);
        assert_eq!(chat[0].origin, EventOrigin::Live);
        assert_eq!(chat[0].source.connector_id, 4);
        match &chat[0].payload {
            WidgetPayload::Chat(message) => {
                assert_eq!(message.author, "ana");
                assert_eq!(message.text, "hola");
            }
            other => panic!("expected chat, got {other:?}"),
        }

        let alerts = parse_bridge_payload(
            r#"[{"type":"gift","user":"beto","coins":50},{"type":"follow","user":"carla"}]"#,
            4,
        )
        .expect("alerts payload");
        assert_eq!(alerts.len(), 2);
        match &alerts[0].payload {
            WidgetPayload::Alert(alert) => {
                assert_eq!(alert.kind, "gift");
                assert_eq!(alert.username, "beto");
                assert!(alert.message.contains("50"));
            }
            other => panic!("expected alert, got {other:?}"),
        }
        match &alerts[1].payload {
            WidgetPayload::Alert(alert) => {
                assert_eq!(alert.kind, "follow");
                assert_eq!(alert.username, "carla");
            }
            other => panic!("expected alert, got {other:?}"),
        }
        assert_eq!(alerts[0].source.topic, EventTopic::Alerts);

        let donations = parse_bridge_payload(
            r#"{"type":"donation","user":"dani","amount_cents":250,"currency":"EUR","text":"animo"}"#,
            4,
        )
        .expect("donation payload");
        match &donations[0].payload {
            WidgetPayload::Donation(donation) => {
                assert_eq!(donation.username, "dani");
                assert_eq!(donation.amount_cents, 250);
                assert_eq!(donation.currency, "EUR");
                assert_eq!(donation.message, "animo");
            }
            other => panic!("expected donation, got {other:?}"),
        }
        assert_eq!(donations[0].source.topic, EventTopic::Donations);
    }

    #[test]
    fn rejects_invalid_payloads_without_panicking() {
        assert!(matches!(
            parse_bridge_payload("not json", 0),
            Err(TikTokBridgeError::InvalidPayload(_))
        ));
        assert!(matches!(
            parse_bridge_payload(r#"{"type":"unknown"}"#, 0),
            Err(TikTokBridgeError::InvalidPayload(_))
        ));
        assert!(matches!(
            parse_bridge_payload(r#"{"user":"ana"}"#, 0),
            Err(TikTokBridgeError::InvalidPayload(_))
        ));
        assert!(matches!(
            parse_bridge_payload(r#"{"type":"donation","user":"ana"}"#, 0),
            Err(TikTokBridgeError::InvalidPayload(_))
        ));
        assert!(matches!(
            parse_bridge_payload(r#"[1,2]"#, 0),
            Err(TikTokBridgeError::InvalidPayload(_))
        ));
        assert!(matches!(
            parse_bridge_payload(r#""chat""#, 0),
            Err(TikTokBridgeError::InvalidPayload(_))
        ));
    }

    #[test]
    fn config_debug_redacts_the_shared_secret() {
        let config = TikTokBridgeConfig::new()
            .with_secret("super-secret")
            .with_connector_id(2);
        let debug = format!("{config:?}");
        assert!(!debug.contains("super-secret"));
        assert!(debug.contains("present [REDACTED]"));
        assert_eq!(config.connector_id, 2);
    }

    #[test]
    fn server_accepts_a_post_and_emits_events() {
        let config = TikTokBridgeConfig::new().with_connector_id(3);
        let mut server = TikTokBridgeServer::bind_loopback(0, config).expect("bind");
        let address = server.local_addr().expect("local addr");
        assert!(address.ip().is_loopback());

        let client = thread::spawn(move || {
            send_post(
                address,
                None,
                r#"{"type":"chat","user":"ana","text":"desde el puente"}"#,
            )
        });

        let mut events = Vec::new();
        for _ in 0..100 {
            events.extend(server.poll());
            if !events.is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let response = client.join().expect("client thread");
        assert!(
            response.starts_with("HTTP/1.1 200 OK"),
            "response: {response}"
        );
        assert_eq!(events.len(), 1);
        match &events[0].payload {
            WidgetPayload::Chat(message) => {
                assert_eq!(message.author, "ana");
                assert_eq!(message.text, "desde el puente");
            }
            other => panic!("expected chat, got {other:?}"),
        }
        assert_eq!(events[0].source.connector_id, 3);
    }

    #[test]
    fn server_rejects_a_wrong_secret_and_accepts_the_right_one() {
        let config = TikTokBridgeConfig::new()
            .with_secret("token-123")
            .with_connector_id(1);
        let mut server = TikTokBridgeServer::bind_loopback(0, config).expect("bind");
        let address = server.local_addr().expect("local addr");

        let wrong = thread::spawn(move || {
            send_post(
                address,
                Some("bad"),
                r#"{"type":"follow","user":"intruso"}"#,
            )
        });
        let mut events = Vec::new();
        for _ in 0..100 {
            events.extend(server.poll());
            if !events.is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let response = wrong.join().expect("client thread");
        assert!(
            response.starts_with("HTTP/1.1 401 Unauthorized"),
            "response: {response}"
        );
        assert!(events.is_empty());

        let right = thread::spawn(move || {
            send_post(
                address,
                Some("token-123"),
                r#"{"type":"follow","user":"valido"}"#,
            )
        });
        for _ in 0..100 {
            events.extend(server.poll());
            if !events.is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let response = right.join().expect("client thread");
        assert!(
            response.starts_with("HTTP/1.1 200 OK"),
            "response: {response}"
        );
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn non_post_requests_are_rejected() {
        let config = TikTokBridgeConfig::new();
        let mut server = TikTokBridgeServer::bind_loopback(0, config).expect("bind");
        let address = server.local_addr().expect("local addr");
        let client = thread::spawn(move || {
            let mut stream = TcpStream::connect(address).expect("connect");
            stream
                .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .expect("write");
            let mut response = String::new();
            let _ = stream.read_to_string(&mut response);
            response
        });
        let mut events = Vec::new();
        for _ in 0..100 {
            events.extend(server.poll());
            let response_ready = false;
            let _ = response_ready;
            thread::sleep(Duration::from_millis(10));
        }
        let response = client.join().expect("client thread");
        assert!(
            response.starts_with("HTTP/1.1 405 Method Not Allowed"),
            "response: {response}"
        );
        assert!(events.is_empty());
    }
}
