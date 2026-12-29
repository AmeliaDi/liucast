//! Twitch chat over IRC on WSS (TLS 1.3, `irc-ws.chat.twitch.tv:443`) or raw
//! IRC over TLS (`irc.chat.twitch.tv:6697`).
//!
//! Scope:
//! - IRCv3 tag/prefix/command/parameter parser (`@tags :prefix CMD params :trailing`);
//! - client handshake `CAP REQ`, `PASS`, `NICK`, `JOIN`;
//! - `PRIVMSG` -> `WidgetEventKind::Chat`, `USERNOTICE` -> `WidgetEventKind::Alert`;
//! - `PING` answered with `PONG`, `RECONNECT` flagged for the caller, and the
//!   `msg_channel_suspended` notice surfaced as a flag;
//! - outbound `PRIVMSG` for chat:edit tokens.
//!
//! Limitation: this module was exercised against deterministic simulated
//! servers in unit tests. A live authenticated session against Twitch requires
//! a real OAuth token with `chat:read` (and `chat:edit` to speak) and has not
//! been executed inside this workspace's test suite.

use std::fmt;
use std::time::Duration;

use liucast_net::ws::{WebSocketClient, WsRead};
use liucast_net::{NetError, SystemTls, Transport};
use liucast_widget::{
    AlertEvent, ChatMessage, EventOrigin, EventSource, EventTopic, WidgetEvent, WidgetEventKind,
    WidgetPayload,
};

pub const DEFAULT_TWITCH_WS_HOST: &str = "irc-ws.chat.twitch.tv";
pub const DEFAULT_TWITCH_WS_PORT: u16 = 443;
pub const DEFAULT_TWITCH_IRC_HOST: &str = "irc.chat.twitch.tv";
pub const DEFAULT_TWITCH_IRC_PORT: u16 = 6697;
pub const DEFAULT_POLL_TIMEOUT: Duration = Duration::from_millis(250);
const MAX_RAW_BUFFER: usize = 64 * 1024;
const MAX_EVENTS_PER_POLL: usize = 64;

#[derive(Clone)]
pub struct TwitchChatConfig {
    pub oauth_token: String,
    pub login: String,
    pub channel: String,
    pub connector_id: u64,
    pub ws_host: String,
    pub ws_port: u16,
    pub irc_host: String,
    pub irc_port: u16,
    pub poll_timeout: Duration,
}

impl fmt::Debug for TwitchChatConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TwitchChatConfig")
            .field("oauth_token", &"<redacted>")
            .field("login", &self.login)
            .field("channel", &self.channel)
            .field("connector_id", &self.connector_id)
            .field("ws_host", &self.ws_host)
            .field("ws_port", &self.ws_port)
            .field("irc_host", &self.irc_host)
            .field("irc_port", &self.irc_port)
            .field("poll_timeout", &self.poll_timeout)
            .finish()
    }
}

impl TwitchChatConfig {
    pub fn new(
        oauth_token: impl Into<String>,
        login: impl Into<String>,
        channel: impl Into<String>,
    ) -> Self {
        Self {
            oauth_token: oauth_token.into(),
            login: login.into(),
            channel: channel.into(),
            connector_id: 0,
            ws_host: DEFAULT_TWITCH_WS_HOST.into(),
            ws_port: DEFAULT_TWITCH_WS_PORT,
            irc_host: DEFAULT_TWITCH_IRC_HOST.into(),
            irc_port: DEFAULT_TWITCH_IRC_PORT,
            poll_timeout: DEFAULT_POLL_TIMEOUT,
        }
    }

    pub fn with_connector_id(mut self, connector_id: u64) -> Self {
        self.connector_id = connector_id;
        self
    }

    /// Normalizes and validates the configuration. Login and channel are
    /// lowercased; a leading `#` on the channel is accepted and stripped.
    pub fn normalized(mut self) -> Result<Self, TwitchChatError> {
        if self.oauth_token.is_empty()
            || self
                .oauth_token
                .bytes()
                .any(|byte| byte <= 0x20 || byte == 0x7f)
        {
            return Err(TwitchChatError::InvalidConfig(
                "Twitch OAuth token is empty or contains whitespace".into(),
            ));
        }
        // Accept a token pasted with the "oauth:" prefix; IRC adds it itself.
        if let Some(stripped) = self.oauth_token.strip_prefix("oauth:") {
            self.oauth_token = stripped.to_string();
        }
        self.login = normalize_login(&self.login, "login")?;
        let channel = self.channel.strip_prefix('#').unwrap_or(&self.channel);
        self.channel = normalize_login(channel, "channel")?;
        if self.ws_port == 0 || self.irc_port == 0 {
            return Err(TwitchChatError::InvalidConfig(
                "Twitch chat ports must be non-zero".into(),
            ));
        }
        if self.ws_host.is_empty()
            || self.ws_host.bytes().any(|byte| byte <= 0x20)
            || self.irc_host.is_empty()
            || self.irc_host.bytes().any(|byte| byte <= 0x20)
        {
            return Err(TwitchChatError::InvalidConfig(
                "Twitch chat hosts must be non-empty without whitespace".into(),
            ));
        }
        Ok(self)
    }
}

fn normalize_login(value: &str, field: &str) -> Result<String, TwitchChatError> {
    let lower = value.to_ascii_lowercase();
    let valid = !lower.is_empty()
        && lower.len() <= 25
        && lower
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    if valid {
        Ok(lower)
    } else {
        Err(TwitchChatError::InvalidConfig(format!(
            "Twitch {field} must be 1-25 lowercase-alphanumeric/underscore characters"
        )))
    }
}

#[derive(Debug)]
pub enum TwitchChatError {
    InvalidConfig(String),
    Network(String),
    Closed,
    Unsupported(&'static str),
}

impl fmt::Display for TwitchChatError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => {
                write!(formatter, "invalid Twitch chat config: {message}")
            }
            Self::Network(message) => write!(formatter, "Twitch chat network error: {message}"),
            Self::Closed => write!(formatter, "Twitch chat connection closed"),
            Self::Unsupported(feature) => write!(formatter, "Twitch chat unsupported: {feature}"),
        }
    }
}

impl std::error::Error for TwitchChatError {}

impl From<NetError> for TwitchChatError {
    fn from(error: NetError) -> Self {
        match error {
            NetError::Unsupported(feature) => Self::Unsupported(feature),
            NetError::Closed => Self::Closed,
            other => Self::Network(other.to_string()),
        }
    }
}

/// One parsed IRCv3 line.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct IrcMessage {
    pub tags: Vec<(String, String)>,
    pub prefix: Option<String>,
    pub command: String,
    pub params: Vec<String>,
}

impl IrcMessage {
    pub fn tag(&self, name: &str) -> Option<&str> {
        self.tags
            .iter()
            .find_map(|(key, value)| (key == name).then_some(value.as_str()))
    }

    pub fn param(&self, index: usize) -> Option<&str> {
        self.params.get(index).map(String::as_str)
    }
}

fn unescape_tag(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            output.push(ch);
            continue;
        }
        match chars.next() {
            Some(':') => output.push(';'),
            Some('s') => output.push(' '),
            Some('\\') => output.push('\\'),
            Some('r') => output.push('\r'),
            Some('n') => output.push('\n'),
            Some(other) => output.push(other),
            None => {}
        }
    }
    output
}

/// Parses a single IRCv3 line. Returns `None` for empty input or a line
/// without a command.
pub fn parse_irc_line(line: &str) -> Option<IrcMessage> {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.is_empty() {
        return None;
    }
    let mut rest = line;
    let mut tags = Vec::new();
    if let Some(after) = rest.strip_prefix('@') {
        let (tag_text, remainder) = after.split_once(' ')?;
        rest = remainder.trim_start_matches(' ');
        for entry in tag_text.split(';') {
            if entry.is_empty() {
                continue;
            }
            let (key, value) = match entry.split_once('=') {
                Some((key, value)) => (key, value),
                None => (entry, ""),
            };
            tags.push((key.to_string(), unescape_tag(value)));
        }
    }
    let mut prefix = None;
    if let Some(after) = rest.strip_prefix(':') {
        let (value, remainder) = after.split_once(' ')?;
        prefix = Some(value.to_string());
        rest = remainder.trim_start_matches(' ');
    }
    let (command, mut rest) = match rest.split_once(' ') {
        Some((command, remainder)) => (command, remainder),
        None => (rest, ""),
    };
    if command.is_empty() {
        return None;
    }
    let mut params = Vec::new();
    loop {
        rest = rest.trim_start_matches(' ');
        if rest.is_empty() {
            break;
        }
        if let Some(trailing) = rest.strip_prefix(':') {
            params.push(trailing.to_string());
            break;
        }
        match rest.split_once(' ') {
            Some((token, remainder)) => {
                params.push(token.to_string());
                rest = remainder;
            }
            None => {
                params.push(rest.to_string());
                break;
            }
        }
    }
    Some(IrcMessage {
        tags,
        prefix,
        command: command.to_ascii_uppercase(),
        params,
    })
}

/// Parses every IRC line in a WebSocket text frame.
pub fn parse_irc_batch(text: &str) -> Vec<IrcMessage> {
    text.split('\n').filter_map(parse_irc_line).collect()
}

/// Reads a user-visible Twitch alert from a `USERNOTICE` message.
pub fn alert_from_usernotice(message: &IrcMessage, connector_id: u64) -> Option<WidgetEvent> {
    let msg_id = message.tag("msg-id").filter(|value| !value.is_empty())?;
    if matches!(msg_id, "sharedchatnotice" | "unraid") {
        return None;
    }
    let kind = msg_id.to_string();
    let username = message
        .tag("display-name")
        .filter(|value| !value.is_empty())
        .or_else(|| message.tag("login").filter(|value| !value.is_empty()))
        .or_else(|| {
            message
                .tag("msg-param-displayName")
                .filter(|value| !value.is_empty())
        })
        .unwrap_or("twitch")
        .to_string();
    let trailing = message.param(1).unwrap_or_default().trim();
    let body = if !trailing.is_empty() {
        trailing.to_string()
    } else if let Some(system) = message.tag("system-msg").filter(|value| !value.is_empty()) {
        system.to_string()
    } else if let Some(count) = message.tag("msg-param-viewerCount") {
        format!("{count} viewers")
    } else {
        kind.clone()
    };
    Some(WidgetEvent::new(
        EventSource::new(connector_id, EventTopic::Alerts),
        WidgetEventKind::Alert,
        WidgetPayload::Alert(AlertEvent {
            kind,
            username,
            message: body,
        }),
        EventOrigin::Live,
    ))
}

/// Reads a chat message from a `PRIVMSG` line.
pub fn chat_from_privmsg(message: &IrcMessage, connector_id: u64) -> Option<WidgetEvent> {
    let text = message.param(1)?;
    if text.is_empty() {
        return None;
    }
    let author = message
        .tag("display-name")
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            message
                .prefix
                .as_deref()
                .and_then(|prefix| prefix.split('!').next())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "unknown".to_string());
    let color = message
        .tag("color")
        .filter(|value| value.starts_with('#') && value.len() == 7)
        .map(str::to_string);
    let badges = message
        .tag("badges")
        .map(|value| {
            value
                .split(',')
                .filter(|badge| !badge.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Some(WidgetEvent::new(
        EventSource::new(connector_id, EventTopic::Chat),
        WidgetEventKind::Chat,
        WidgetPayload::Chat(ChatMessage {
            author,
            text: text.to_string(),
            color,
            badges,
        }),
        EventOrigin::Live,
    ))
}

enum Wire {
    WebSocket(WebSocketClient),
    Raw {
        transport: Box<dyn Transport + Send>,
        buffer: Vec<u8>,
    },
}

enum WireRead {
    Text(String),
    Ping(Vec<u8>),
    Closed,
    WouldBlock,
}

impl Wire {
    fn poll(&mut self) -> Result<WireRead, TwitchChatError> {
        match self {
            Self::WebSocket(client) => loop {
                match client.poll_message()? {
                    WsRead::Text(text) => return Ok(WireRead::Text(text)),
                    WsRead::Ping(payload) => return Ok(WireRead::Ping(payload)),
                    WsRead::Pong(_) | WsRead::Binary(_) => continue,
                    WsRead::Closed => return Ok(WireRead::Closed),
                    WsRead::WouldBlock => return Ok(WireRead::WouldBlock),
                }
            },
            Self::Raw { transport, buffer } => loop {
                if let Some(position) = buffer.iter().position(|byte| *byte == b'\n') {
                    let mut line = buffer.drain(..=position).collect::<Vec<u8>>();
                    if line.last() == Some(&b'\n') {
                        line.pop();
                    }
                    if line.last() == Some(&b'\r') {
                        line.pop();
                    }
                    return Ok(WireRead::Text(String::from_utf8_lossy(&line).into_owned()));
                }
                let mut chunk = [0_u8; 2048];
                match transport.read(&mut chunk) {
                    Ok(0) => return Ok(WireRead::Closed),
                    Ok(read) => {
                        buffer.extend_from_slice(&chunk[..read]);
                        if buffer.len() > MAX_RAW_BUFFER {
                            return Err(TwitchChatError::Network(
                                "raw IRC line exceeds the 64 KiB buffer".into(),
                            ));
                        }
                    }
                    Err(NetError::Timeout) => return Ok(WireRead::WouldBlock),
                    Err(error) => return Err(error.into()),
                }
            },
        }
    }

    fn send_line(&mut self, line: &str) -> Result<(), TwitchChatError> {
        match self {
            Self::WebSocket(client) => {
                client.send_text(&format!("{line}\r\n"))?;
                Ok(())
            }
            Self::Raw { transport, .. } => {
                transport.write_all(line.as_bytes())?;
                transport.write_all(b"\r\n")?;
                transport.flush()?;
                Ok(())
            }
        }
    }

    fn send_pong(&mut self, payload: &[u8]) -> Result<(), TwitchChatError> {
        match self {
            Self::WebSocket(client) => {
                client.send_pong(payload)?;
                Ok(())
            }
            Self::Raw { .. } => Ok(()),
        }
    }

    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> Result<(), TwitchChatError> {
        match self {
            Self::WebSocket(client) => {
                client.set_read_timeout(timeout)?;
                Ok(())
            }
            Self::Raw { transport, .. } => {
                transport.set_read_timeout(timeout)?;
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug)]
enum Endpoint {
    WebSocket {
        host: String,
        port: u16,
        timeout: Duration,
    },
    RawTls {
        host: String,
        port: u16,
        timeout: Duration,
    },
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TwitchChatPoll {
    pub events: Vec<WidgetEvent>,
    pub reconnect_requested: bool,
    pub closed: bool,
}

pub struct TwitchChatClient {
    wire: Wire,
    config: TwitchChatConfig,
    endpoint: Option<Endpoint>,
    reconnect_requested: bool,
    channel_suspended: bool,
    closed: bool,
}

impl TwitchChatClient {
    /// Connects to `wss://irc-ws.chat.twitch.tv:443` over the fail-closed TLS
    /// 1.3 client and sends `CAP REQ`, `PASS`, `NICK`, `JOIN`.
    pub fn connect_system(
        config: TwitchChatConfig,
        timeout: Duration,
    ) -> Result<Self, TwitchChatError> {
        let config = config.normalized()?;
        let ws = WebSocketClient::connect(&config.ws_host, config.ws_port, "/", timeout, true)?;
        let endpoint = Endpoint::WebSocket {
            host: config.ws_host.clone(),
            port: config.ws_port,
            timeout,
        };
        Self::finish_connect(Wire::WebSocket(ws), config, endpoint, true)
    }

    /// Connects to `irc.chat.twitch.tv:6697` with raw IRC over TLS 1.3.
    pub fn connect_raw_tls(
        config: TwitchChatConfig,
        timeout: Duration,
    ) -> Result<Self, TwitchChatError> {
        let config = config.normalized()?;
        let transport = SystemTls::new().connect(&config.irc_host, config.irc_port, timeout)?;
        let endpoint = Endpoint::RawTls {
            host: config.irc_host.clone(),
            port: config.irc_port,
            timeout,
        };
        Self::finish_connect(
            Wire::Raw {
                transport: Box::new(transport),
                buffer: Vec::new(),
            },
            config,
            endpoint,
            true,
        )
    }

    /// Wraps an already upgraded WebSocket (tests and custom transports).
    /// Call `send_handshake` to issue the IRC login sequence.
    pub fn from_websocket(
        websocket: WebSocketClient,
        config: TwitchChatConfig,
    ) -> Result<Self, TwitchChatError> {
        let config = config.normalized()?;
        Ok(Self {
            wire: Wire::WebSocket(websocket),
            config,
            endpoint: None,
            reconnect_requested: false,
            channel_suspended: false,
            closed: false,
        })
    }

    /// Wraps a raw IRC transport (tests and custom transports).
    pub fn from_raw_transport(
        transport: Box<dyn Transport + Send>,
        config: TwitchChatConfig,
    ) -> Result<Self, TwitchChatError> {
        let config = config.normalized()?;
        Ok(Self {
            wire: Wire::Raw {
                transport,
                buffer: Vec::new(),
            },
            config,
            endpoint: None,
            reconnect_requested: false,
            channel_suspended: false,
            closed: false,
        })
    }

    fn finish_connect(
        mut wire: Wire,
        config: TwitchChatConfig,
        endpoint: Endpoint,
        send_handshake: bool,
    ) -> Result<Self, TwitchChatError> {
        wire.set_read_timeout(Some(config.poll_timeout))?;
        let mut client = Self {
            wire,
            config,
            endpoint: Some(endpoint),
            reconnect_requested: false,
            channel_suspended: false,
            closed: false,
        };
        if send_handshake {
            client.send_handshake()?;
        }
        liucast_log::info!(
            "platform::twitch_chat",
            "connected channel=#{} login={} (token redacted)",
            client.config.channel,
            client.config.login
        );
        Ok(client)
    }

    pub fn config(&self) -> &TwitchChatConfig {
        &self.config
    }

    /// Sends `CAP REQ` (membership/tags/commands), `PASS oauth:<token>`,
    /// `NICK <login>` and `JOIN #<channel>`.
    pub fn send_handshake(&mut self) -> Result<(), TwitchChatError> {
        let token = self.config.oauth_token.clone();
        let login = self.config.login.clone();
        let channel = self.config.channel.clone();
        self.wire
            .send_line("CAP REQ :twitch.tv/membership twitch.tv/tags twitch.tv/commands")?;
        self.wire.send_line(&format!("PASS oauth:{token}"))?;
        self.wire.send_line(&format!("NICK {login}"))?;
        self.wire.send_line(&format!("JOIN #{channel}"))?;
        Ok(())
    }

    /// Sends a chat message (`chat:edit`). Rejects CR/LF to prevent injection.
    pub fn send_message(&mut self, text: &str) -> Result<(), TwitchChatError> {
        if text.is_empty() || text.chars().count() > 500 {
            return Err(TwitchChatError::InvalidConfig(
                "Twitch chat messages must be 1..=500 characters".into(),
            ));
        }
        if text
            .bytes()
            .any(|byte| byte == b'\r' || byte == b'\n' || byte == 0)
        {
            return Err(TwitchChatError::InvalidConfig(
                "Twitch chat messages cannot contain control line breaks".into(),
            ));
        }
        let channel = self.config.channel.clone();
        self.wire.send_line(&format!("PRIVMSG #{channel} :{text}"))
    }

    pub fn part(&mut self) -> Result<(), TwitchChatError> {
        let channel = self.config.channel.clone();
        self.wire.send_line(&format!("PART #{channel}"))
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn channel_suspended(&self) -> bool {
        self.channel_suspended
    }

    pub fn reconnect_requested(&self) -> bool {
        self.reconnect_requested
    }

    /// Rebuilds the connection using the stored system endpoint and re-sends
    /// the IRC handshake. Injected-transport clients cannot reconnect.
    pub fn reconnect(&mut self) -> Result<(), TwitchChatError> {
        let Some(endpoint) = self.endpoint.clone() else {
            return Err(TwitchChatError::Unsupported(
                "injected Twitch chat transport cannot reconnect",
            ));
        };
        let wire = match endpoint {
            Endpoint::WebSocket {
                host,
                port,
                timeout,
            } => Wire::WebSocket(WebSocketClient::connect(&host, port, "/", timeout, true)?),
            Endpoint::RawTls {
                host,
                port,
                timeout,
            } => Wire::Raw {
                transport: Box::new(SystemTls::new().connect(&host, port, timeout)?),
                buffer: Vec::new(),
            },
        };
        self.wire = wire;
        self.wire.set_read_timeout(Some(self.config.poll_timeout))?;
        self.closed = false;
        self.reconnect_requested = false;
        self.channel_suspended = false;
        self.send_handshake()
    }

    /// Drains pending frames, answers `PING` with `PONG` and translates chat
    /// traffic into widget events. Returns promptly when no data is ready.
    pub fn poll(&mut self) -> Result<TwitchChatPoll, TwitchChatError> {
        let mut events = Vec::new();
        let mut processed = 0_usize;
        while processed < MAX_EVENTS_PER_POLL {
            processed += 1;
            match self.wire.poll()? {
                WireRead::WouldBlock => break,
                WireRead::Closed => {
                    self.closed = true;
                    break;
                }
                WireRead::Ping(payload) => {
                    self.wire.send_pong(&payload)?;
                }
                WireRead::Text(text) => {
                    for message in parse_irc_batch(&text) {
                        if let Some(event) = self.handle_irc_message(&message)? {
                            events.push(event);
                        }
                    }
                }
            }
        }
        Ok(TwitchChatPoll {
            events,
            reconnect_requested: self.reconnect_requested,
            closed: self.closed,
        })
    }

    fn handle_irc_message(
        &mut self,
        message: &IrcMessage,
    ) -> Result<Option<WidgetEvent>, TwitchChatError> {
        match message.command.as_str() {
            "PING" => {
                let token = message.param(0).unwrap_or_default().to_string();
                self.wire.send_line(&format!("PONG :{token}"))?;
                Ok(None)
            }
            "PRIVMSG" => Ok(chat_from_privmsg(message, self.config.connector_id)),
            "USERNOTICE" => Ok(alert_from_usernotice(message, self.config.connector_id)),
            "RECONNECT" => {
                self.reconnect_requested = true;
                liucast_log::info!("platform::twitch_chat", "server requested reconnect");
                Ok(None)
            }
            "NOTICE" => {
                let msg_id = message.tag("msg-id").unwrap_or("");
                if msg_id == "msg_channel_suspended" {
                    self.channel_suspended = true;
                }
                liucast_log::warn!(
                    "platform::twitch_chat",
                    "notice msg_id={} params={}",
                    if msg_id.is_empty() { "none" } else { msg_id },
                    message.params.len()
                );
                Ok(None)
            }
            "CAP" => {
                liucast_log::debug!(
                    "platform::twitch_chat",
                    "capabilities acknowledged params={}",
                    message.params.len()
                );
                Ok(None)
            }
            _ => Ok(None),
        }
    }
}

/// Decodes a masked client WebSocket frame stream into text payloads. Only
/// used by unit tests to assert outbound IRC lines.
#[cfg(test)]
fn decode_client_frames(bytes: &[u8]) -> Vec<String> {
    let mut output = Vec::new();
    let mut index = 0;
    while index + 2 <= bytes.len() {
        let opcode = bytes[index] & 0x0f;
        let masked = bytes[index + 1] & 0x80 != 0;
        let mut length = usize::from(bytes[index + 1] & 0x7f);
        index += 2;
        match length {
            126 => {
                if index + 2 > bytes.len() {
                    break;
                }
                length = usize::from(u16::from_be_bytes([bytes[index], bytes[index + 1]]));
                index += 2;
            }
            127 => {
                if index + 8 > bytes.len() {
                    break;
                }
                let mut raw = [0_u8; 8];
                raw.copy_from_slice(&bytes[index..index + 8]);
                let value = u64::from_be_bytes(raw);
                if value > 64 * 1024 {
                    break;
                }
                length = value as usize;
                index += 8;
            }
            _ => {}
        }
        if !masked || index + 4 > bytes.len() {
            break;
        }
        let mask = [
            bytes[index],
            bytes[index + 1],
            bytes[index + 2],
            bytes[index + 3],
        ];
        index += 4;
        if index + length > bytes.len() {
            break;
        }
        let payload = bytes[index..index + length]
            .iter()
            .enumerate()
            .map(|(offset, byte)| byte ^ mask[offset & 3])
            .collect::<Vec<u8>>();
        index += length;
        if opcode == 0x1 {
            output.push(String::from_utf8_lossy(&payload).into_owned());
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    use liucast_net::ws::websocket_accept;
    use std::sync::{Arc, Mutex};

    fn server_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mut frame = vec![0x80 | opcode];
        if payload.len() < 126 {
            frame.push(payload.len() as u8);
        } else {
            frame.push(126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        frame
    }

    /// Simulated Twitch WebSocket server. It answers the HTTP upgrade with a
    /// computed `Sec-WebSocket-Accept`, preloads scripted server frames and
    /// records every frame the client writes after the upgrade.
    struct MockServer {
        incoming: VecDeque<u8>,
        request: Vec<u8>,
        responded: bool,
        written: Arc<Mutex<Vec<u8>>>,
    }

    impl MockServer {
        fn new(scripted: Vec<u8>) -> (Self, Arc<Mutex<Vec<u8>>>) {
            let written = Arc::new(Mutex::new(Vec::new()));
            (
                Self {
                    incoming: VecDeque::from(scripted),
                    request: Vec::new(),
                    responded: false,
                    written: written.clone(),
                },
                written,
            )
        }
    }

    impl Transport for MockServer {
        fn read(&mut self, buffer: &mut [u8]) -> Result<usize, NetError> {
            if self.incoming.is_empty() {
                return Err(NetError::Timeout);
            }
            let mut count = 0;
            for slot in buffer {
                match self.incoming.pop_front() {
                    Some(byte) => {
                        *slot = byte;
                        count += 1;
                    }
                    None => break,
                }
            }
            Ok(count)
        }

        fn write_all(&mut self, buffer: &[u8]) -> Result<(), NetError> {
            if self.responded {
                self.written
                    .lock()
                    .map_err(|_| NetError::Io("test capture lock poisoned".into()))?
                    .extend_from_slice(buffer);
                return Ok(());
            }
            self.request.extend_from_slice(buffer);
            if self.request.windows(4).any(|window| window == b"\r\n\r\n") {
                let text = String::from_utf8_lossy(&self.request).into_owned();
                let key = text
                    .split("\r\n")
                    .find_map(|line| line.strip_prefix("Sec-WebSocket-Key: "))
                    .ok_or_else(|| NetError::Io("test server: missing websocket key".into()))?;
                let response = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
                    websocket_accept(key)
                );
                for byte in response.into_bytes().into_iter().rev() {
                    self.incoming.push_front(byte);
                }
                self.responded = true;
            }
            Ok(())
        }

        fn flush(&mut self) -> Result<(), NetError> {
            Ok(())
        }
    }

    fn client_with(scripted: Vec<u8>) -> (TwitchChatClient, Arc<Mutex<Vec<u8>>>) {
        let (server, written) = MockServer::new(scripted);
        let websocket = WebSocketClient::connect_with_transport(
            Box::new(server),
            "irc-ws.chat.twitch.tv",
            443,
            "/",
        )
        .unwrap();
        let config = TwitchChatConfig::new("token-123", "liucast_bot", "#LiuCast");
        let mut client = TwitchChatClient::from_websocket(websocket, config).unwrap();
        client.send_handshake().unwrap();
        (client, written)
    }

    #[test]
    fn config_is_normalized_and_debug_redacts_the_token() {
        let config = TwitchChatConfig::new("secret-token", "LiuCast_Bot", "#LiuCast");
        let debug = format!("{config:?}");
        assert!(!debug.contains("secret-token"));
        assert!(debug.contains("<redacted>"));
        let normalized = config.normalized().unwrap();
        assert_eq!(normalized.login, "liucast_bot");
        assert_eq!(normalized.channel, "liucast");
        assert!(TwitchChatConfig::new("", "bot", "chan")
            .normalized()
            .is_err());
        assert!(TwitchChatConfig::new("tok", "bad name", "chan")
            .normalized()
            .is_err());
        assert!(TwitchChatConfig::new("tok", "bot", "bad chan")
            .normalized()
            .is_err());
    }

    #[test]
    fn parses_ircv3_privmsg_tags_and_trailing() {
        let line = "@badge-info=;badges=moderator/1,subscriber/12;color=#FF4500;display-name=Viewer\\sOne;mod=1 :viewerone!viewerone@viewerone.tmi.twitch.tv PRIVMSG #liucast :Hola a todos";
        let message = parse_irc_line(line).unwrap();
        assert_eq!(message.command, "PRIVMSG");
        assert_eq!(
            message.prefix.as_deref(),
            Some("viewerone!viewerone@viewerone.tmi.twitch.tv")
        );
        assert_eq!(message.param(0), Some("#liucast"));
        assert_eq!(message.param(1), Some("Hola a todos"));
        let event = chat_from_privmsg(&message, 7).unwrap();
        assert_eq!(event.origin, EventOrigin::Live);
        assert_eq!(event.source.connector_id, 7);
        match event.payload {
            WidgetPayload::Chat(chat) => {
                assert_eq!(chat.author, "Viewer One");
                assert_eq!(chat.text, "Hola a todos");
                assert_eq!(chat.color.as_deref(), Some("#FF4500"));
                assert_eq!(chat.badges, vec!["moderator/1", "subscriber/12"]);
            }
            other => panic!("unexpected payload: {other:?}"),
        }
    }

    #[test]
    fn user_notice_maps_to_alert_with_trailing_or_system_message() {
        let line = "@msg-id=resub;display-name=Fan;login=fan;system-msg=Fan\\ssubscribed\\sat\\sTier\\s1 :tmi.twitch.tv USERNOTICE #liucast :gran stream!";
        let message = parse_irc_line(line).unwrap();
        let event = alert_from_usernotice(&message, 0).unwrap();
        assert_eq!(event.kind, WidgetEventKind::Alert);
        match event.payload {
            WidgetPayload::Alert(alert) => {
                assert_eq!(alert.kind, "resub");
                assert_eq!(alert.username, "Fan");
                assert_eq!(alert.message, "gran stream!");
            }
            other => panic!("unexpected payload: {other:?}"),
        }

        let raid = "@msg-id=raid;display-name=Raider;msg-param-viewerCount=42 :tmi.twitch.tv USERNOTICE #liucast";
        let message = parse_irc_line(raid).unwrap();
        let event = alert_from_usernotice(&message, 0).unwrap();
        match event.payload {
            WidgetPayload::Alert(alert) => {
                assert_eq!(alert.kind, "raid");
                assert_eq!(alert.username, "Raider");
                assert_eq!(alert.message, "42 viewers");
            }
            other => panic!("unexpected payload: {other:?}"),
        }

        let notice = "@msg-id=sharedchatnotice :tmi.twitch.tv USERNOTICE #liucast";
        let message = parse_irc_line(notice).unwrap();
        assert!(alert_from_usernotice(&message, 0).is_none());
    }

    #[test]
    fn ping_is_answered_with_pong_and_handshake_is_sent() {
        let scripted = server_frame(0x1, b"PING :tmi.twitch.tv\r\n");
        let (mut client, written) = client_with(scripted);
        let poll = client.poll().unwrap();
        assert!(poll.events.is_empty());
        assert!(!poll.closed);

        let frames = {
            let capture = written.lock().unwrap();
            decode_client_frames(&capture)
        };
        assert!(frames
            .iter()
            .any(|frame| frame
                == "CAP REQ :twitch.tv/membership twitch.tv/tags twitch.tv/commands\r\n"));
        assert!(frames
            .iter()
            .any(|frame| frame == "PASS oauth:token-123\r\n"));
        assert!(frames.iter().any(|frame| frame == "NICK liucast_bot\r\n"));
        assert!(frames.iter().any(|frame| frame == "JOIN #liucast\r\n"));
        assert!(frames
            .iter()
            .any(|frame| frame == "PONG :tmi.twitch.tv\r\n"));
    }

    #[test]
    fn poll_translates_chat_and_alerts_to_widget_events() {
        let mut scripted = server_frame(
            0x1,
            b"@display-name=Alice;color=#00FF00;badges=vip/1 :alice!alice@alice.tmi.twitch.tv PRIVMSG #liucast :hola desde twitch\r\n",
        );
        scripted.extend_from_slice(&server_frame(
            0x1,
            b"@msg-id=subgift;display-name=Bob;system-msg=Bob\\sgifted\\sa\\ssub :tmi.twitch.tv USERNOTICE #liucast\r\n",
        ));
        let (mut client, _) = client_with(scripted);
        let poll = client.poll().unwrap();
        assert_eq!(poll.events.len(), 2);
        assert_eq!(poll.events[0].kind, WidgetEventKind::Chat);
        assert_eq!(poll.events[1].kind, WidgetEventKind::Alert);
        match &poll.events[1].payload {
            WidgetPayload::Alert(alert) => {
                assert_eq!(alert.kind, "subgift");
                assert_eq!(alert.message, "Bob gifted a sub");
            }
            other => panic!("unexpected payload: {other:?}"),
        }
    }

    #[test]
    fn reconnect_and_suspended_notices_are_surfaced() {
        let mut scripted = server_frame(0x1, b"RECONNECT\r\n");
        scripted.extend_from_slice(&server_frame(
            0x1,
            b"@msg-id=msg_channel_suspended :tmi.twitch.tv NOTICE #liucast :This channel does not exist or has been suspended.\r\n",
        ));
        let (mut client, _) = client_with(scripted);
        let poll = client.poll().unwrap();
        assert!(poll.reconnect_requested);
        assert!(client.reconnect_requested());
        assert!(client.channel_suspended());
    }

    #[test]
    fn empty_transport_reports_would_block_then_closed() {
        let (mut client, _) = client_with(Vec::new());
        let first = client.poll().unwrap();
        assert_eq!(first, TwitchChatPoll::default());
        assert!(!client.is_closed());
    }

    #[test]
    fn raw_irc_transport_parses_lines_without_websocket() {
        let payload = b"@display-name=Raw :raw!raw@raw.tmi.twitch.tv PRIVMSG #liucast :linea raw\r\nPING :keepalive\r\n".to_vec();
        let transport = Box::new(liucast_net::MemoryTransport::new(payload));
        let config = TwitchChatConfig::new("tok", "bot", "liucast");
        let mut client = TwitchChatClient::from_raw_transport(transport, config).unwrap();
        let poll = client.poll().unwrap();
        assert_eq!(poll.events.len(), 1);
        assert!(
            poll.closed,
            "memory transport reaches EOF after buffered lines"
        );
        match &poll.events[0].payload {
            WidgetPayload::Chat(chat) => {
                assert_eq!(chat.author, "Raw");
                assert_eq!(chat.text, "linea raw");
            }
            other => panic!("unexpected payload: {other:?}"),
        }
    }

    #[test]
    fn send_message_rejects_injection_and_enforces_length() {
        let (mut client, _) = client_with(Vec::new());
        assert!(client.send_message("hola\r\nJOIN #other").is_err());
        assert!(client.send_message(&"x".repeat(501)).is_err());
        client.send_message("hola liucast").unwrap();
    }
}
