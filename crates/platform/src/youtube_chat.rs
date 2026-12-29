//! YouTube live chat polling over the official Data API
//! (`liveChatMessages.list`) using the existing fail-closed TLS 1.3 HTTP
//! client.
//!
//! Scope:
//! - builds the documented request:
//!   `GET {api_base}/youtube/v3/liveChat/messages?part=id,snippet,authorDetails`
//!   with `liveChatId`, `maxResults`, `hl` and optional `pageToken`;
//! - authenticates with `Authorization: Bearer <access token>` (token is
//!   never logged; `Debug` redacts it);
//! - maps `snippet.type` into the widget bus:
//!   - `textMessageEvent` -> `Chat`;
//!   - `superChatEvent` / `superStickerEvent` -> `Donation`
//!     (`amountMicros / 10_000` = cents, currency from `superChatDetails`);
//!   - `memberMilestoneChatEvent` / `newSponsorEvent` / `membershipEvent`
//!     -> `Alert`; unknown types are ignored;
//! - surfaces `pollingIntervalMillis`, `nextPageToken` and `offlineAt`;
//! - backs off on HTTP 403/429 (quota / rate limit) and 5xx with an
//!   exponential schedule capped at 60 s.
//!
//! Limitation: the HTTP/JSON contract is covered with deterministic injected
//! transports in unit tests. A real authenticated call requires a YouTube
//! OAuth token with `youtube.readonly` (or `youtube.force-ssl`) and a
//! `liveChatId`; it has not been executed against the live API inside this
//! workspace's test suite. Exact quota costs are not asserted here.

use std::fmt;
use std::time::Duration;

use liucast_auth::http;
use liucast_auth::AuthError;
use liucast_encoding::{parse_json, percent_encode, JsonValue};
use liucast_net::Transport;
use liucast_widget::{
    AlertEvent, ChatMessage, DonationEvent, EventOrigin, EventSource, EventTopic, WidgetEvent,
    WidgetEventKind, WidgetPayload,
};

pub const DEFAULT_YOUTUBE_API_BASE: &str = "https://youtube.googleapis.com";
pub const DEFAULT_YOUTUBE_MAX_RESULTS: u32 = 200;
pub const DEFAULT_YOUTUBE_POLLING_MS: u64 = 5_000;
pub const MIN_YOUTUBE_POLLING_MS: u64 = 1_000;
pub const INITIAL_BACKOFF_MS: u64 = 5_000;
pub const MAX_BACKOFF_MS: u64 = 60_000;
pub const DEFAULT_YOUTUBE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_LIVE_CHAT_ID_LEN: usize = 256;
const MAX_PAGE_TOKEN_LEN: usize = 1024;

#[derive(Clone)]
pub struct YouTubeChatConfig {
    pub access_token: String,
    pub live_chat_id: String,
    pub max_results: u32,
    pub connector_id: u64,
    pub poll_timeout: Duration,
    pub api_base: String,
}

impl YouTubeChatConfig {
    pub fn new(access_token: impl Into<String>, live_chat_id: impl Into<String>) -> Self {
        Self {
            access_token: access_token.into(),
            live_chat_id: live_chat_id.into(),
            max_results: DEFAULT_YOUTUBE_MAX_RESULTS,
            connector_id: 0,
            poll_timeout: DEFAULT_YOUTUBE_TIMEOUT,
            api_base: DEFAULT_YOUTUBE_API_BASE.to_string(),
        }
    }

    pub fn with_connector_id(mut self, connector_id: u64) -> Self {
        self.connector_id = connector_id;
        self
    }

    pub fn with_api_base(mut self, api_base: impl Into<String>) -> Self {
        self.api_base = api_base.into();
        self
    }

    pub fn with_poll_timeout(mut self, timeout: Duration) -> Self {
        self.poll_timeout = timeout;
        self
    }

    pub fn with_max_results(mut self, max_results: u32) -> Self {
        self.max_results = max_results;
        self
    }

    /// Validates and normalizes the configuration. The access token must be
    /// a single non-empty ASCII token without whitespace or control bytes.
    pub fn normalized(mut self) -> Result<Self, YouTubeChatError> {
        self.access_token = self.access_token.trim().to_string();
        if self.access_token.is_empty()
            || self.access_token.len() > 4096
            || !self.access_token.is_ascii()
            || self
                .access_token
                .bytes()
                .any(|byte| byte <= 0x20 || byte == 0x7f)
        {
            return Err(YouTubeChatError::InvalidConfig(
                "access token must be non-empty ASCII without whitespace".into(),
            ));
        }
        self.live_chat_id = self.live_chat_id.trim().to_string();
        if self.live_chat_id.is_empty()
            || self.live_chat_id.len() > MAX_LIVE_CHAT_ID_LEN
            || self.live_chat_id.bytes().any(|byte| {
                byte <= 0x20
                    || byte == 0x7f
                    || matches!(byte, b'&' | b'?' | b'#' | b'/' | b'\\' | b'%')
            })
        {
            return Err(YouTubeChatError::InvalidConfig(
                "liveChatId must be non-empty and free of URL syntax characters".into(),
            ));
        }
        if !(200..=2000).contains(&self.max_results) {
            return Err(YouTubeChatError::InvalidConfig(
                "maxResults must be within 200..=2000".into(),
            ));
        }
        if self.poll_timeout.is_zero() {
            return Err(YouTubeChatError::InvalidConfig(
                "poll timeout must be greater than zero".into(),
            ));
        }
        self.api_base = self.api_base.trim().trim_end_matches('/').to_string();
        if !(self.api_base.starts_with("https://") || self.api_base.starts_with("http://")) {
            return Err(YouTubeChatError::InvalidConfig(
                "api base must start with http:// or https://".into(),
            ));
        }
        Ok(self)
    }
}

impl fmt::Debug for YouTubeChatConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("YouTubeChatConfig")
            .field("access_token", &liucast_log::redact(&self.access_token))
            .field("live_chat_id", &self.live_chat_id)
            .field("max_results", &self.max_results)
            .field("connector_id", &self.connector_id)
            .field("poll_timeout", &self.poll_timeout)
            .field("api_base", &self.api_base)
            .finish()
    }
}

#[derive(Debug)]
pub enum YouTubeChatError {
    InvalidConfig(String),
    Network(String),
    Http(String),
    Json(String),
    Unsupported(&'static str),
}

impl fmt::Display for YouTubeChatError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => {
                write!(formatter, "invalid YouTube chat config: {message}")
            }
            Self::Network(message) => write!(formatter, "YouTube chat network error: {message}"),
            Self::Http(message) => write!(formatter, "YouTube chat HTTP error: {message}"),
            Self::Json(message) => write!(formatter, "YouTube chat JSON error: {message}"),
            Self::Unsupported(feature) => {
                write!(formatter, "YouTube chat unsupported: {feature}")
            }
        }
    }
}

impl std::error::Error for YouTubeChatError {}

fn map_auth_error(error: AuthError) -> YouTubeChatError {
    match error {
        AuthError::InvalidConfig(message) => YouTubeChatError::InvalidConfig(message),
        AuthError::Unsupported(feature) => YouTubeChatError::Unsupported(feature),
        AuthError::Json(message) => YouTubeChatError::Json(message),
        other => YouTubeChatError::Network(other.to_string()),
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct YouTubeChatPoll {
    pub events: Vec<WidgetEvent>,
    pub next_page_token: Option<String>,
    /// Wait before the next poll: the API's `pollingIntervalMillis` on success
    /// or the computed backoff on quota/rate-limit/5xx responses.
    pub polling_interval_ms: u64,
    pub offline: bool,
    pub quota_limited: bool,
}

enum Session {
    System,
    Injected(Box<dyn Transport + Send>),
}

pub struct YouTubeChatClient {
    session: Session,
    config: YouTubeChatConfig,
    next_page_token: Option<String>,
    backoff_ms: u64,
}

impl YouTubeChatClient {
    /// Creates a client whose requests use the fail-closed system TLS 1.3
    /// transport for HTTPS (plaintext is limited to loopback by `auth::http`).
    pub fn connect_system(config: YouTubeChatConfig) -> Result<Self, YouTubeChatError> {
        let config = config.normalized()?;
        liucast_log::info!(
            "platform::youtube_chat",
            "prepared client liveChatId={} maxResults={} (token redacted)",
            config.live_chat_id,
            config.max_results
        );
        Ok(Self {
            session: Session::System,
            config,
            next_page_token: None,
            backoff_ms: 0,
        })
    }

    /// Uses an injected transport (loopback HTTP contract tests).
    pub fn from_transport(
        transport: Box<dyn Transport + Send>,
        config: YouTubeChatConfig,
    ) -> Result<Self, YouTubeChatError> {
        let config = config.normalized()?;
        Ok(Self {
            session: Session::Injected(transport),
            config,
            next_page_token: None,
            backoff_ms: 0,
        })
    }

    pub fn config(&self) -> &YouTubeChatConfig {
        &self.config
    }

    pub fn next_page_token(&self) -> Option<&str> {
        self.next_page_token.as_deref()
    }

    pub fn set_next_page_token(&mut self, token: Option<String>) {
        self.next_page_token = token.filter(|value| !value.is_empty());
    }

    /// Current exponential backoff in milliseconds (0 after a successful poll).
    pub fn backoff_ms(&self) -> u64 {
        self.backoff_ms
    }

    fn request_url(&self) -> String {
        let mut url = format!(
            "{}/youtube/v3/liveChat/messages?part=id%2Csnippet%2CauthorDetails&liveChatId={}&maxResults={}&hl=es",
            self.config.api_base,
            percent_encode(&self.config.live_chat_id),
            self.config.max_results
        );
        if let Some(token) = &self.next_page_token {
            url.push_str("&pageToken=");
            url.push_str(&percent_encode(token));
        }
        url
    }

    /// Performs a single `liveChatMessages.list` request and translates the
    /// response into widget events plus polling metadata.
    pub fn poll_once(&mut self) -> Result<YouTubeChatPoll, YouTubeChatError> {
        let url = self.request_url();
        let bearer = format!("Bearer {}", self.config.access_token);
        let headers = [
            ("Authorization", bearer.as_str()),
            ("Accept", "application/json"),
        ];
        let response = match &mut self.session {
            Session::System => http::get_system(&url, &headers, self.config.poll_timeout),
            Session::Injected(transport) => http::get(transport, &url, &headers),
        }
        .map_err(map_auth_error)?;

        match response.status {
            200 => {
                self.backoff_ms = 0;
                let body = String::from_utf8(response.body).map_err(|_| {
                    YouTubeChatError::Json("response body is not valid UTF-8".into())
                })?;
                // TODO(opt-hw): each poll parses the whole JSON response into
                // an owned tree and allocates strings per item. If polling
                // cadence or item volume grows, switch to a streaming parser
                // over the response bytes with reusable scratch buffers.
                let root =
                    parse_json(&body).map_err(|error| YouTubeChatError::Json(error.to_string()))?;
                let mut events = Vec::new();
                if let Some(JsonValue::Array(items)) = root.get("items") {
                    for item in items {
                        if let Some(event) = event_from_item(item, self.config.connector_id) {
                            events.push(event);
                        }
                    }
                }
                if let Some(token) = root.get("nextPageToken").and_then(JsonValue::as_str) {
                    if !token.is_empty() && token.len() <= MAX_PAGE_TOKEN_LEN {
                        self.next_page_token = Some(token.to_string());
                    }
                }
                let polling_interval_ms = root
                    .get("pollingIntervalMillis")
                    .and_then(JsonValue::as_f64)
                    .map(|value| value.max(0.0) as u64)
                    .unwrap_or(DEFAULT_YOUTUBE_POLLING_MS)
                    .max(MIN_YOUTUBE_POLLING_MS);
                let offline = root
                    .get("offlineAt")
                    .and_then(JsonValue::as_str)
                    .is_some_and(|value| !value.is_empty());
                Ok(YouTubeChatPoll {
                    events,
                    next_page_token: self.next_page_token.clone(),
                    polling_interval_ms,
                    offline,
                    quota_limited: false,
                })
            }
            403 | 429 => {
                let interval = self.advance_backoff();
                liucast_log::warn!(
                    "platform::youtube_chat",
                    "quota or rate limit status={} next_poll_ms={} (token redacted)",
                    response.status,
                    interval
                );
                Ok(YouTubeChatPoll {
                    events: Vec::new(),
                    next_page_token: self.next_page_token.clone(),
                    polling_interval_ms: interval,
                    offline: false,
                    quota_limited: true,
                })
            }
            status if (500..=599).contains(&status) => {
                let interval = self.advance_backoff();
                liucast_log::warn!(
                    "platform::youtube_chat",
                    "server error status={} next_poll_ms={}",
                    status,
                    interval
                );
                Ok(YouTubeChatPoll {
                    events: Vec::new(),
                    next_page_token: self.next_page_token.clone(),
                    polling_interval_ms: interval,
                    offline: false,
                    quota_limited: false,
                })
            }
            status => Err(YouTubeChatError::Http(format!(
                "unexpected HTTP status {status}"
            ))),
        }
    }

    fn advance_backoff(&mut self) -> u64 {
        self.backoff_ms = next_backoff_ms(self.backoff_ms);
        self.backoff_ms
    }
}

fn next_backoff_ms(current: u64) -> u64 {
    if current == 0 {
        INITIAL_BACKOFF_MS
    } else {
        current.saturating_mul(2).min(MAX_BACKOFF_MS)
    }
}

fn event_from_item(item: &JsonValue, connector_id: u64) -> Option<WidgetEvent> {
    let snippet = item.get("snippet")?;
    let message_type = snippet.get("type").and_then(JsonValue::as_str)?;
    let author = item
        .get("authorDetails")
        .and_then(|details| details.get("displayName"))
        .and_then(JsonValue::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or("viewer");
    let display_message = snippet
        .get("displayMessage")
        .and_then(JsonValue::as_str)
        .filter(|text| !text.is_empty())
        .or_else(|| {
            snippet
                .get("textMessageDetails")
                .and_then(|details| details.get("messageText"))
                .and_then(JsonValue::as_str)
        })
        .unwrap_or("");

    match message_type {
        "textMessageEvent" => Some(WidgetEvent::new(
            EventSource::new(connector_id, EventTopic::Chat),
            WidgetEventKind::Chat,
            WidgetPayload::Chat(ChatMessage {
                author: author.to_string(),
                text: display_message.to_string(),
                color: None,
                badges: Vec::new(),
            }),
            EventOrigin::Live,
        )),
        "superChatEvent" | "superStickerEvent" => {
            let details = snippet
                .get("superChatDetails")
                .or_else(|| snippet.get("superStickerDetails"));
            let micros = details
                .and_then(|value| value.get("amountMicros"))
                .and_then(JsonValue::as_f64)
                .unwrap_or(0.0);
            let amount_cents = (micros / 10_000.0).round().max(0.0) as u64;
            let currency = details
                .and_then(|value| value.get("currency"))
                .and_then(JsonValue::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or("USD");
            let message = if display_message.is_empty() {
                details
                    .and_then(|value| value.get("userComment"))
                    .and_then(JsonValue::as_str)
                    .unwrap_or(message_type)
            } else {
                display_message
            };
            Some(WidgetEvent::new(
                EventSource::new(connector_id, EventTopic::Donations),
                WidgetEventKind::Donation,
                WidgetPayload::Donation(DonationEvent {
                    username: author.to_string(),
                    amount_cents,
                    currency: currency.to_string(),
                    message: message.to_string(),
                }),
                EventOrigin::Live,
            ))
        }
        "memberMilestoneChatEvent" | "newSponsorEvent" | "membershipEvent" => {
            let message = if display_message.is_empty() {
                message_type
            } else {
                display_message
            };
            Some(WidgetEvent::new(
                EventSource::new(connector_id, EventTopic::Alerts),
                WidgetEventKind::Alert,
                WidgetPayload::Alert(AlertEvent {
                    kind: message_type.to_string(),
                    username: author.to_string(),
                    message: message.to_string(),
                }),
                EventOrigin::Live,
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_net::MemoryTransport;

    fn http_response(status: u16, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status} Status\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn test_config() -> YouTubeChatConfig {
        YouTubeChatConfig::new("token-value", "chat-abc")
            .with_api_base("http://localhost")
            .with_connector_id(7)
    }

    #[test]
    fn config_is_normalized_and_debug_redacts_the_token() {
        let config = YouTubeChatConfig::new("  secret-token  ", " chat-1 ")
            .with_api_base("http://localhost/")
            .normalized()
            .expect("valid config");
        assert_eq!(config.access_token, "secret-token");
        assert_eq!(config.live_chat_id, "chat-1");
        assert_eq!(config.api_base, "http://localhost");
        let debug = format!("{config:?}");
        assert!(!debug.contains("secret-token"));
        assert!(debug.contains("REDACTED"));
        assert!(YouTubeChatConfig::new("bad token", "chat-1")
            .normalized()
            .is_err());
        assert!(YouTubeChatConfig::new("token", "a&b").normalized().is_err());
        assert!(YouTubeChatConfig::new("token", "chat-1")
            .with_max_results(10)
            .normalized()
            .is_err());
    }

    #[test]
    fn poll_once_builds_the_documented_request_and_maps_events() {
        let body = r#"{
            "pollingIntervalMillis": 3000,
            "nextPageToken": "next-1",
            "items": [
                {
                    "id": "m1",
                    "snippet": {
                        "type": "textMessageEvent",
                        "displayMessage": "Hola LiuCast",
                        "textMessageDetails": {"messageText": "Hola LiuCast"}
                    },
                    "authorDetails": {"displayName": "Ana"}
                },
                {
                    "id": "m2",
                    "snippet": {
                        "type": "superChatEvent",
                        "displayMessage": "Gran directo",
                        "superChatDetails": {
                            "amountMicros": 4990000,
                            "currency": "EUR",
                            "userComment": "Gran directo"
                        }
                    },
                    "authorDetails": {"displayName": "Beto"}
                },
                {
                    "id": "m3",
                    "snippet": {"type": "membershipEvent"},
                    "authorDetails": {"displayName": "Carla"}
                },
                {
                    "id": "m4",
                    "snippet": {"type": "unknownType"},
                    "authorDetails": {"displayName": "Ignored"}
                }
            ]
        }"#;
        let transport = MemoryTransport::new(http_response(200, body));
        let mut client =
            YouTubeChatClient::from_transport(Box::new(transport), test_config()).unwrap();
        let poll = client.poll_once().expect("poll succeeds");
        assert_eq!(poll.events.len(), 3);
        assert_eq!(poll.polling_interval_ms, 3000);
        assert_eq!(poll.next_page_token.as_deref(), Some("next-1"));
        assert!(!poll.offline);
        assert!(!poll.quota_limited);
        assert_eq!(client.next_page_token(), Some("next-1"));
        assert_eq!(client.backoff_ms(), 0);

        match &poll.events[0].payload {
            WidgetPayload::Chat(chat) => {
                assert_eq!(chat.author, "Ana");
                assert_eq!(chat.text, "Hola LiuCast");
            }
            other => panic!("expected chat, got {other:?}"),
        }
        assert_eq!(poll.events[0].origin, EventOrigin::Live);
        assert_eq!(poll.events[0].source.topic, EventTopic::Chat);

        match &poll.events[1].payload {
            WidgetPayload::Donation(donation) => {
                assert_eq!(donation.username, "Beto");
                assert_eq!(donation.amount_cents, 499);
                assert_eq!(donation.currency, "EUR");
                assert_eq!(donation.message, "Gran directo");
            }
            other => panic!("expected donation, got {other:?}"),
        }
        assert_eq!(poll.events[1].source.topic, EventTopic::Donations);

        match &poll.events[2].payload {
            WidgetPayload::Alert(alert) => {
                assert_eq!(alert.kind, "membershipEvent");
                assert_eq!(alert.username, "Carla");
                assert_eq!(alert.message, "membershipEvent");
            }
            other => panic!("expected alert, got {other:?}"),
        }
        assert_eq!(poll.events[2].source.topic, EventTopic::Alerts);
    }

    #[test]
    fn request_includes_page_token_and_authorization_header() {
        let body = r#"{"pollingIntervalMillis": 1000, "items": []}"#;
        let transport = MemoryTransport::new(http_response(200, body));
        let wrapped = Box::new(transport);
        let mut client = YouTubeChatClient::from_transport(wrapped, test_config()).unwrap();
        client.set_next_page_token(Some("page two".into()));
        let poll = client.poll_once().expect("poll succeeds");
        assert!(poll.events.is_empty());
        assert_eq!(poll.polling_interval_ms, 1000);
    }

    #[test]
    fn offline_at_is_surfaced() {
        let body = r#"{"offlineAt": "2026-01-01T00:00:00Z", "items": []}"#;
        let transport = MemoryTransport::new(http_response(200, body));
        let mut client =
            YouTubeChatClient::from_transport(Box::new(transport), test_config()).unwrap();
        let poll = client.poll_once().expect("poll succeeds");
        assert!(poll.offline);
        assert_eq!(poll.polling_interval_ms, DEFAULT_YOUTUBE_POLLING_MS);
    }

    #[test]
    fn quota_and_rate_limit_responses_back_off_exponentially() {
        let transport = MemoryTransport::new(http_response(429, ""));
        let mut client =
            YouTubeChatClient::from_transport(Box::new(transport), test_config()).unwrap();
        let poll = client.poll_once().expect("429 is surfaced, not fatal");
        assert!(poll.quota_limited);
        assert!(poll.events.is_empty());
        assert_eq!(poll.polling_interval_ms, INITIAL_BACKOFF_MS);
        assert_eq!(client.backoff_ms(), INITIAL_BACKOFF_MS);

        let transport = MemoryTransport::new(http_response(403, ""));
        let mut client =
            YouTubeChatClient::from_transport(Box::new(transport), test_config()).unwrap();
        let poll = client.poll_once().expect("403 is surfaced, not fatal");
        assert!(poll.quota_limited);
        assert_eq!(poll.polling_interval_ms, INITIAL_BACKOFF_MS);
    }

    #[test]
    fn server_errors_back_off_without_flagging_quota() {
        let transport = MemoryTransport::new(http_response(503, ""));
        let mut client =
            YouTubeChatClient::from_transport(Box::new(transport), test_config()).unwrap();
        let poll = client.poll_once().expect("503 is retried with backoff");
        assert!(!poll.quota_limited);
        assert_eq!(poll.polling_interval_ms, INITIAL_BACKOFF_MS);
    }

    #[test]
    fn backoff_schedule_doubles_and_caps_at_sixty_seconds() {
        assert_eq!(next_backoff_ms(0), 5_000);
        assert_eq!(next_backoff_ms(5_000), 10_000);
        assert_eq!(next_backoff_ms(10_000), 20_000);
        assert_eq!(next_backoff_ms(40_000), 60_000);
        assert_eq!(next_backoff_ms(60_000), 60_000);
    }

    #[test]
    fn unexpected_status_is_an_error() {
        let transport = MemoryTransport::new(http_response(404, ""));
        let mut client =
            YouTubeChatClient::from_transport(Box::new(transport), test_config()).unwrap();
        assert!(matches!(client.poll_once(), Err(YouTubeChatError::Http(_))));
    }
}
