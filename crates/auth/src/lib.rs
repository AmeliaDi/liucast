use std::fmt;
mod callback;
mod native_identity;
pub use native_identity::validate_native_identity;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum OAuthProvider {
    Twitch,
    YouTube,
    TikTok,
}

impl OAuthProvider {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Twitch => "twitch",
            Self::YouTube => "youtube",
            Self::TikTok => "tiktok",
        }
    }

    pub const fn requires_approved_live_scope(self) -> bool {
        matches!(self, Self::TikTok)
    }

    pub fn config(
        self,
        client_id: impl Into<String>,
        redirect_uri: impl Into<String>,
        scopes: Vec<String>,
    ) -> ProviderConfig {
        let (authorization_url, token_url) = match self {
            Self::Twitch => (
                "https://id.twitch.tv/oauth2/authorize",
                "https://id.twitch.tv/oauth2/token",
            ),
            Self::YouTube => (
                "https://accounts.google.com/o/oauth2/v2/auth",
                "https://oauth2.googleapis.com/token",
            ),
            Self::TikTok => (
                "https://www.tiktok.com/v2/auth/authorize/",
                "https://open.tiktokapis.com/v2/oauth/token/",
            ),
        };
        ProviderConfig {
            provider: self,
            client_id: client_id.into(),
            redirect_uri: redirect_uri.into(),
            scopes,
            authorization_url: authorization_url.into(),
            token_url: token_url.into(),
            extra_authorization_params: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderConfig {
    pub provider: OAuthProvider,
    pub client_id: String,
    pub redirect_uri: String,
    pub scopes: Vec<String>,
    pub authorization_url: String,
    pub token_url: String,
    pub extra_authorization_params: Vec<(String, String)>,
}

#[derive(Clone, Eq, PartialEq)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
}

impl fmt::Debug for PkcePair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PkcePair")
            .field("verifier", &"<redacted>")
            .field("challenge", &self.challenge)
            .finish()
    }
}

impl PkcePair {
    pub fn generate() -> Result<Self, AuthError> {
        let verifier = base64_url(&random_bytes(32)?);
        let challenge = base64_url(&sha256::digest(verifier.as_bytes()));
        Ok(Self {
            verifier,
            challenge,
        })
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct OAuthTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub token_type: String,
    pub expires_in: Option<u64>,
    pub scope: Option<String>,
}

impl fmt::Debug for OAuthTokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthTokens")
            .field("access_token", &"<redacted>")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "<redacted>"),
            )
            .field("token_type", &self.token_type)
            .field("expires_in", &self.expires_in)
            .field("scope", &self.scope)
            .finish()
    }
}

#[derive(Debug)]
pub enum AuthError {
    InvalidConfig(String),
    Random(String),
    Io(String),
    Http(String),
    Json(String),
    MissingField(&'static str),
    Tls(String),
    TlsUnavailable,
    Unsupported(&'static str),
    Cancelled,
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(f, "invalid OAuth configuration: {message}"),
            Self::Random(message) => write!(f, "secure random source failed: {message}"),
            Self::Io(message) => write!(f, "OAuth I/O error: {message}"),
            Self::Http(message) => write!(f, "OAuth HTTP error: {message}"),
            Self::Json(message) => write!(f, "OAuth JSON error: {message}"),
            Self::MissingField(field) => write!(f, "OAuth response is missing `{field}`"),
            Self::Tls(message) => write!(f, "OAuth TLS error: {message}"),
            Self::TlsUnavailable => write!(
                f,
                "OAuth token exchange requires an unavailable TLS transport"
            ),
            Self::Unsupported(feature) => write!(f, "unsupported OAuth feature: {feature}"),
            Self::Cancelled => write!(f, "OAuth authorization cancelled"),
        }
    }
}

impl std::error::Error for AuthError {}

pub fn generate_state() -> Result<String, AuthError> {
    Ok(base64_url(&random_bytes(16)?))
}

pub struct AuthorizationRequest {
    pub url: String,
    pub state: String,
    pub pkce: PkcePair,
}

pub struct OAuthClient<T> {
    transport: T,
    config: ProviderConfig,
}

impl<T: liucast_net::Transport> OAuthClient<T> {
    pub fn new(transport: T, config: ProviderConfig) -> Self {
        Self { transport, config }
    }

    pub fn authorization_url(&self, state: &str, challenge: &str) -> Result<String, AuthError> {
        build_authorization_url(&self.config, state, challenge)
    }

    pub fn exchange_code(&mut self, code: &str, verifier: &str) -> Result<OAuthTokens, AuthError> {
        let parameters = exchange_parameters(&self.config, code, verifier)?;
        Self::token_request(&mut self.transport, &self.config, &parameters)
    }

    pub fn refresh(&mut self, refresh_token: &str) -> Result<OAuthTokens, AuthError> {
        let parameters = refresh_parameters(&self.config, refresh_token)?;
        Self::token_request(&mut self.transport, &self.config, &parameters).map(|mut tokens| {
            tokens
                .refresh_token
                .get_or_insert_with(|| refresh_token.to_string());
            tokens
        })
    }

    fn token_request(
        transport: &mut T,
        config: &ProviderConfig,
        parameters: &[(&str, String)],
    ) -> Result<OAuthTokens, AuthError> {
        let body = encode_form(parameters);
        let response = http::post_form(
            transport,
            &config.token_url,
            &[("Accept", "application/json")],
            &body,
        )?;
        parse_token_response(response)
    }
}

/// OAuth client that creates a fresh URL-appropriate system transport for every
/// token request. HTTPS uses SystemTls; plaintext HTTP is limited to loopback.
pub struct SystemOAuthClient {
    config: ProviderConfig,
    timeout: std::time::Duration,
}

impl SystemOAuthClient {
    pub fn new(config: ProviderConfig, timeout: std::time::Duration) -> Result<Self, AuthError> {
        http::validate_system_url(&config.authorization_url)?;
        http::validate_system_url(&config.token_url)?;
        Ok(Self { config, timeout })
    }

    pub fn config(&self) -> &ProviderConfig {
        &self.config
    }

    pub fn authorization_url(&self, state: &str, challenge: &str) -> Result<String, AuthError> {
        build_authorization_url(&self.config, state, challenge)
    }

    pub fn exchange_code(&self, code: &str, verifier: &str) -> Result<OAuthTokens, AuthError> {
        let parameters = exchange_parameters(&self.config, code, verifier)?;
        self.token_request(&parameters)
    }

    pub fn refresh(&self, refresh_token: &str) -> Result<OAuthTokens, AuthError> {
        let parameters = refresh_parameters(&self.config, refresh_token)?;
        self.token_request(&parameters).map(|mut tokens| {
            tokens
                .refresh_token
                .get_or_insert_with(|| refresh_token.to_string());
            tokens
        })
    }

    fn token_request(&self, parameters: &[(&str, String)]) -> Result<OAuthTokens, AuthError> {
        let body = encode_form(parameters);
        let response = http::post_form_system(
            &self.config.token_url,
            &[("Accept", "application/json")],
            &body,
            self.timeout,
        )?;
        parse_token_response(response)
    }
}

fn build_authorization_url(
    config: &ProviderConfig,
    state: &str,
    challenge: &str,
) -> Result<String, AuthError> {
    if config.client_id.trim().is_empty() {
        return Err(AuthError::InvalidConfig("client id is required".into()));
    }
    if config.redirect_uri.trim().is_empty() {
        return Err(AuthError::InvalidConfig("redirect URI is required".into()));
    }
    let mut parameters = vec![
        ("response_type".to_string(), "code".to_string()),
        ("client_id".to_string(), config.client_id.clone()),
        ("redirect_uri".to_string(), config.redirect_uri.clone()),
        ("state".to_string(), state.to_string()),
        ("code_challenge".to_string(), challenge.to_string()),
        ("code_challenge_method".to_string(), "S256".to_string()),
    ];
    if !config.scopes.is_empty() || config.provider == OAuthProvider::Twitch {
        parameters.push(("scope".into(), config.scopes.join(" ")));
    }
    parameters.extend(config.extra_authorization_params.clone());
    let query = parameters
        .iter()
        .map(|(name, value)| {
            format!(
                "{}={}",
                liucast_encoding::percent_encode(name),
                liucast_encoding::percent_encode(value)
            )
        })
        .collect::<Vec<_>>()
        .join("&");
    let separator = if config.authorization_url.contains('?') {
        '&'
    } else {
        '?'
    };
    Ok(format!("{}{separator}{query}", config.authorization_url))
}

fn exchange_parameters<'a>(
    config: &'a ProviderConfig,
    code: &str,
    verifier: &str,
) -> Result<Vec<(&'a str, String)>, AuthError> {
    if code.trim().is_empty() || verifier.trim().is_empty() {
        return Err(AuthError::InvalidConfig(
            "authorization code and PKCE verifier are required".into(),
        ));
    }
    let mut parameters = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code.to_string()),
        ("redirect_uri", config.redirect_uri.clone()),
        ("client_id", config.client_id.clone()),
        ("code_verifier", verifier.to_string()),
    ];
    for (name, value) in &config.extra_authorization_params {
        parameters.push((name.as_str(), value.clone()));
    }
    Ok(parameters)
}

fn refresh_parameters<'a>(
    config: &'a ProviderConfig,
    refresh_token: &str,
) -> Result<Vec<(&'a str, String)>, AuthError> {
    if refresh_token.is_empty() {
        return Err(AuthError::InvalidConfig("refresh token is required".into()));
    }
    Ok(vec![
        ("grant_type", "refresh_token".to_string()),
        ("refresh_token", refresh_token.to_string()),
        ("client_id", config.client_id.clone()),
    ])
}

fn encode_form(parameters: &[(&str, String)]) -> String {
    parameters
        .iter()
        .map(|(name, value)| {
            format!(
                "{}={}",
                liucast_encoding::percent_encode(name),
                liucast_encoding::percent_encode(value)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn parse_token_response(response: http::HttpResponse) -> Result<OAuthTokens, AuthError> {
    if !(200..300).contains(&response.status) {
        return Err(AuthError::Http(format!(
            "token endpoint returned HTTP {}",
            response.status
        )));
    }
    let text = std::str::from_utf8(&response.body)
        .map_err(|_| AuthError::Json("token response is not UTF-8".into()))?;
    let json =
        liucast_encoding::parse_json(text).map_err(|error| AuthError::Json(error.to_string()))?;
    let access_token = json
        .get("access_token")
        .and_then(|value| value.as_str())
        .ok_or(AuthError::MissingField("access_token"))?
        .to_string();
    let refresh_token = json
        .get("refresh_token")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    let token_type = json
        .get("token_type")
        .and_then(|value| value.as_str())
        .unwrap_or("bearer")
        .to_string();
    let expires_in = json
        .get("expires_in")
        .and_then(|value| value.as_f64())
        .map(|value| value.max(0.0) as u64);
    let scope = match json.get("scope") {
        None | Some(liucast_encoding::JsonValue::Null) => None,
        Some(liucast_encoding::JsonValue::String(value)) => Some(value.clone()),
        Some(liucast_encoding::JsonValue::Array(values)) => {
            let scopes: Result<Vec<_>, _> = values
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .ok_or_else(|| AuthError::Json("scope array must contain strings".into()))
                })
                .collect();
            Some(scopes?.join(" "))
        }
        Some(_) => return Err(AuthError::Json("scope must be a string or array".into())),
    };
    Ok(OAuthTokens {
        access_token,
        refresh_token,
        token_type,
        expires_in,
        scope,
    })
}

pub struct LoopbackReceiver {
    listener: std::net::TcpListener,
    port: u16,
}

impl LoopbackReceiver {
    pub fn bind() -> Result<Self, AuthError> {
        Self::bind_port(0)
    }

    /// A fixed port is useful for providers requiring an exact registered URI.
    pub fn bind_port(port: u16) -> Result<Self, AuthError> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", port))
            .map_err(|error| AuthError::Io(error.to_string()))?;
        let port = listener
            .local_addr()
            .map_err(|error| AuthError::Io(error.to_string()))?
            .port();
        Ok(Self { listener, port })
    }

    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}/callback", self.port)
    }

    pub fn wait_for_code(
        &self,
        expected_state: &str,
        timeout: std::time::Duration,
    ) -> Result<String, AuthError> {
        self.wait_for_code_cancellable(
            expected_state,
            timeout,
            &std::sync::atomic::AtomicBool::new(false),
        )
    }

    /// Cancellation and the deadline cover accept, header reads and reply writes.
    pub fn wait_for_code_cancellable(
        &self,
        expected_state: &str,
        timeout: std::time::Duration,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<String, AuthError> {
        callback::wait(&self.listener, expected_state, timeout, cancelled)
    }
}

pub struct OAuthTokenStore<S> {
    store: S,
    service: String,
    access_key: liucast_secrets::SecretKey,
    refresh_key: liucast_secrets::SecretKey,
    session_key: liucast_secrets::SecretKey,
}

impl<S: liucast_secrets::SecretStore> OAuthTokenStore<S> {
    pub fn new(store: S, provider: OAuthProvider) -> Self {
        let (access_key, refresh_key) = match provider {
            OAuthProvider::Twitch => (
                liucast_secrets::SecretKey::TwitchOAuthAccessToken,
                liucast_secrets::SecretKey::TwitchOAuthRefreshToken,
            ),
            OAuthProvider::YouTube => (
                liucast_secrets::SecretKey::YouTubeOAuthAccessToken,
                liucast_secrets::SecretKey::YouTubeOAuthRefreshToken,
            ),
            OAuthProvider::TikTok => (
                liucast_secrets::SecretKey::TikTokOAuthAccessToken,
                liucast_secrets::SecretKey::TikTokOAuthRefreshToken,
            ),
        };
        Self {
            store,
            service: format!("org.liucast.oauth.{}", provider.name()),
            access_key,
            refresh_key,
            session_key: match provider {
                OAuthProvider::Twitch => liucast_secrets::SecretKey::TwitchOAuthSession,
                OAuthProvider::YouTube => liucast_secrets::SecretKey::YouTubeOAuthSession,
                OAuthProvider::TikTok => liucast_secrets::SecretKey::TikTokOAuthSession,
            },
        }
    }

    pub fn service(&self) -> &str {
        &self.service
    }

    pub fn save(&self, tokens: &OAuthTokens) -> Result<(), AuthError> {
        use liucast_encoding::JsonValue;
        let mut fields = vec![(
            "access_token".into(),
            JsonValue::String(tokens.access_token.clone()),
        )];
        if let Some(refresh) = &tokens.refresh_token {
            fields.push(("refresh_token".into(), JsonValue::String(refresh.clone())));
        }
        let value = liucast_encoding::to_json(&JsonValue::Object(fields))
            .map_err(|_| AuthError::Json("cannot encode OAuth session".into()))?;
        self.store.set(self.session_key, &value).map_err(|_| {
            AuthError::Io("cannot save OAuth session in system credential store".into())
        })
    }

    pub fn load(&self) -> Result<Option<OAuthTokens>, AuthError> {
        if let Some(value) = self
            .store
            .get(self.session_key)
            .map_err(|_| AuthError::Io("cannot read OAuth session from credential store".into()))?
        {
            return parse_token_response(http::HttpResponse {
                status: 200,
                headers: Default::default(),
                body: value.into_bytes(),
            })
            .map(Some);
        }
        let access = self
            .store
            .get(self.access_key)
            .map_err(|error| AuthError::InvalidConfig(error.to_string()))?;
        let Some(access_token) = access else {
            return Ok(None);
        };
        let refresh_token = self
            .store
            .get(self.refresh_key)
            .map_err(|error| AuthError::InvalidConfig(error.to_string()))?;
        Ok(Some(OAuthTokens {
            access_token,
            refresh_token,
            token_type: "bearer".into(),
            expires_in: None,
            scope: None,
        }))
    }

    pub fn clear(&self) -> Result<(), AuthError> {
        self.store.delete(self.session_key).map_err(|_| {
            AuthError::Io("cannot delete OAuth session from credential store".into())
        })?;
        self.store
            .delete(self.access_key)
            .map_err(|error| AuthError::InvalidConfig(error.to_string()))?;
        self.store
            .delete(self.refresh_key)
            .map_err(|error| AuthError::InvalidConfig(error.to_string()))?;
        Ok(())
    }
}

fn base64_url(data: &[u8]) -> String {
    liucast_encoding::base64_encode(data)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

fn random_bytes(length: usize) -> Result<Vec<u8>, AuthError> {
    #[cfg(target_os = "linux")]
    {
        use std::io::Read;
        let mut bytes = vec![0_u8; length];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut bytes))
            .map_err(|error| AuthError::Random(error.to_string()))?;
        Ok(bytes)
    }
    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;

        #[link(name = "bcrypt")]
        unsafe extern "system" {
            fn BCryptGenRandom(
                algorithm: *mut c_void,
                buffer: *mut u8,
                length: u32,
                flags: u32,
            ) -> i32;
        }

        let mut bytes = vec![0_u8; length];
        // SAFETY: the buffer is writable for its full length and the system
        // preferred RNG flag is documented to allow a null algorithm handle.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                bytes.as_mut_ptr(),
                bytes.len() as u32,
                0x0000_0002,
            )
        };
        if status < 0 {
            return Err(AuthError::Random(format!(
                "BCryptGenRandom failed with 0x{status:08x}"
            )));
        }
        Ok(bytes)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = length;
        Err(AuthError::Unsupported("secure random source on this OS"))
    }
}

pub mod http {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use liucast_net::{NetError, SystemTls, TcpTransport, Transport};

    use super::AuthError;

    const MAX_URL_LENGTH: usize = 8 * 1024;
    const MAX_REQUEST_BODY: usize = 64 * 1024;
    const MAX_RESPONSE_HEADERS: usize = 32 * 1024;
    const MAX_RESPONSE_BODY: usize = 1024 * 1024;
    const MAX_RESPONSE_TOTAL: usize = MAX_RESPONSE_HEADERS + MAX_RESPONSE_BODY;

    pub struct HttpResponse {
        pub status: u16,
        pub headers: BTreeMap<String, String>,
        pub body: Vec<u8>,
    }

    /// Uses an injected transport for loopback HTTP contract tests. HTTPS is
    /// rejected because an arbitrary injected transport cannot prove TLS use.
    pub fn post_form<T: Transport>(
        transport: &mut T,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, AuthError> {
        let url = HttpUrl::parse(url)?;
        if url.https {
            return Err(AuthError::TlsUnavailable);
        }
        require_loopback(&url)?;
        post_form_on(transport, &url, headers, body, false)
    }

    /// Creates the transport from the URL. HTTPS always uses SystemTls and
    /// never falls back to TCP; plaintext HTTP is accepted only for loopback.
    pub fn post_form_system(
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
        timeout: Duration,
    ) -> Result<HttpResponse, AuthError> {
        let url = HttpUrl::parse(url)?;
        if url.https {
            let mut transport = SystemTls::new()
                .connect(&url.host, url.port, timeout)
                .map_err(map_net_error)?;
            post_form_on(&mut transport, &url, headers, body, true)
        } else {
            require_loopback(&url)?;
            let mut transport =
                TcpTransport::connect(&url.host, url.port, timeout).map_err(map_net_error)?;
            post_form_on(&mut transport, &url, headers, body, false)
        }
    }

    /// Read-only GET over an injected transport (loopback contract tests).
    /// HTTPS is rejected because an injected transport cannot prove TLS use.
    pub fn get<T: Transport>(
        transport: &mut T,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<HttpResponse, AuthError> {
        let url = HttpUrl::parse(url)?;
        if url.https {
            return Err(AuthError::TlsUnavailable);
        }
        require_loopback(&url)?;
        send_request_on(transport, &url, "GET", headers, None, false)
    }

    /// GET with a transport chosen from the URL scheme. HTTPS always uses the
    /// fail-closed TLS 1.3 client; plaintext HTTP is accepted only for loopback.
    pub fn get_system(
        url: &str,
        headers: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<HttpResponse, AuthError> {
        let url = HttpUrl::parse(url)?;
        if url.https {
            let mut transport = SystemTls::new()
                .connect(&url.host, url.port, timeout)
                .map_err(map_net_error)?;
            send_request_on(&mut transport, &url, "GET", headers, None, true)
        } else {
            require_loopback(&url)?;
            let mut transport =
                TcpTransport::connect(&url.host, url.port, timeout).map_err(map_net_error)?;
            send_request_on(&mut transport, &url, "GET", headers, None, false)
        }
    }

    pub(super) fn validate_system_url(url: &str) -> Result<(), AuthError> {
        let url = HttpUrl::parse(url)?;
        if !url.https {
            require_loopback(&url)?;
        }
        Ok(())
    }

    fn require_loopback(url: &HttpUrl) -> Result<(), AuthError> {
        let loopback = url.host.eq_ignore_ascii_case("localhost")
            || url
                .host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback());
        if loopback {
            Ok(())
        } else {
            Err(AuthError::InvalidConfig(
                "plaintext OAuth HTTP is restricted to loopback hosts".into(),
            ))
        }
    }

    fn map_net_error(error: NetError) -> AuthError {
        match error {
            NetError::Io(message) => AuthError::Io(message),
            NetError::InvalidAddress(message) => AuthError::InvalidConfig(message),
            NetError::Tls(message) => AuthError::Tls(message),
            NetError::Unsupported(feature) => AuthError::Unsupported(feature),
            NetError::Closed => AuthError::Io("connection closed".into()),
            NetError::Timeout => AuthError::Io("network timeout".into()),
        }
    }

    fn post_form_on<T: Transport>(
        transport: &mut T,
        url: &HttpUrl,
        headers: &[(&str, &str)],
        body: &str,
        authenticated_https: bool,
    ) -> Result<HttpResponse, AuthError> {
        send_request_on(
            transport,
            url,
            "POST",
            headers,
            Some(body),
            authenticated_https,
        )
    }

    fn send_request_on<T: Transport>(
        transport: &mut T,
        url: &HttpUrl,
        method: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
        authenticated_https: bool,
    ) -> Result<HttpResponse, AuthError> {
        if url.https && !authenticated_https {
            return Err(AuthError::TlsUnavailable);
        }
        let body = body.unwrap_or("");
        if body.len() > MAX_REQUEST_BODY {
            return Err(AuthError::Http("OAuth form body exceeds 64 KiB".into()));
        }
        let host_header = url.host_header();
        let mut request = format!("{method} {} HTTP/1.1\r\nHost: {host_header}\r\n", url.path);
        if method == "POST" {
            request.push_str("Content-Type: application/x-www-form-urlencoded\r\n");
            request.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        request.push_str("Connection: close\r\n");
        for (name, value) in headers {
            if !valid_header_name(name)
                || value
                    .bytes()
                    .any(|byte| byte == b'\r' || byte == b'\n' || byte == 0)
            {
                return Err(AuthError::InvalidConfig("invalid HTTP header".into()));
            }
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        if request.len() > MAX_RESPONSE_HEADERS {
            return Err(AuthError::Http("HTTP request headers exceed 32 KiB".into()));
        }
        request.push_str(body);
        transport
            .write_all(request.as_bytes())
            .map_err(map_net_error)?;
        transport.flush().map_err(map_net_error)?;

        let mut response = Vec::new();
        let mut buffer = [0_u8; 4096];
        let mut eof = false;
        loop {
            if let Some(parsed) = parse_response_head(&response)? {
                let body = &response[parsed.body_offset..];
                if body.len() > MAX_RESPONSE_BODY {
                    return Err(AuthError::Http("HTTP response body exceeds 1 MiB".into()));
                }
                match parsed.body_mode {
                    BodyMode::ContentLength(length) if body.len() == length => {
                        return Ok(parsed.into_response(body.to_vec()));
                    }
                    BodyMode::ContentLength(length) if body.len() > length => {
                        return Err(AuthError::Http(
                            "HTTP response exceeds its Content-Length".into(),
                        ));
                    }
                    BodyMode::Chunked => {
                        if let Some(body) = parse_chunked_body(body)? {
                            return Ok(parsed.into_response(body));
                        }
                    }
                    _ => {}
                }
            }
            if eof {
                break;
            }
            let read = transport.read(&mut buffer).map_err(map_net_error)?;
            if read == 0 {
                eof = true;
                continue;
            }
            if response.len().saturating_add(read) > MAX_RESPONSE_TOTAL {
                return Err(AuthError::Http(
                    "HTTP response exceeds its size limit".into(),
                ));
            }
            response.extend_from_slice(&buffer[..read]);
        }

        let parsed = parse_response_head(&response)?
            .ok_or_else(|| AuthError::Http("incomplete HTTP response headers".into()))?;
        let body = &response[parsed.body_offset..];
        match parsed.body_mode {
            BodyMode::UntilClose => Ok(parsed.into_response(body.to_vec())),
            BodyMode::ContentLength(_) => {
                Err(AuthError::Http("truncated HTTP response body".into()))
            }
            BodyMode::Chunked => Err(AuthError::Http("truncated chunked HTTP body".into())),
        }
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct HttpUrl {
        https: bool,
        host: String,
        port: u16,
        path: String,
    }

    impl HttpUrl {
        fn parse(url: &str) -> Result<Self, AuthError> {
            if url.is_empty() || url.len() > MAX_URL_LENGTH || !url.is_ascii() {
                return Err(AuthError::InvalidConfig(
                    "OAuth URL must be nonempty ASCII of at most 8 KiB".into(),
                ));
            }
            let (https, rest) = if let Some(rest) = url.strip_prefix("https://") {
                (true, rest)
            } else if let Some(rest) = url.strip_prefix("http://") {
                (false, rest)
            } else {
                return Err(AuthError::InvalidConfig(
                    "OAuth URL must use http:// or https://".into(),
                ));
            };
            if rest.contains('#') || rest.contains('@') || rest.contains('\\') {
                return Err(AuthError::InvalidConfig(
                    "OAuth URL credentials, fragments, and backslashes are forbidden".into(),
                ));
            }
            let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
            let authority = &rest[..authority_end];
            let suffix = &rest[authority_end..];
            let path = if suffix.is_empty() {
                "/".to_string()
            } else if suffix.starts_with('?') {
                format!("/{suffix}")
            } else {
                suffix.to_string()
            };
            if path.bytes().any(|byte| byte <= 0x20 || byte == 0x7f) {
                return Err(AuthError::InvalidConfig(
                    "OAuth URL contains invalid request-target characters".into(),
                ));
            }
            let default_port = if https { 443 } else { 80 };
            let (host, port) = if authority.starts_with('[') {
                let close = authority
                    .find(']')
                    .ok_or_else(|| AuthError::InvalidConfig("unterminated IPv6 URL host".into()))?;
                let host = &authority[1..close];
                host.parse::<std::net::Ipv6Addr>().map_err(|_| {
                    AuthError::InvalidConfig("invalid bracketed IPv6 URL host".into())
                })?;
                let trailing = &authority[close + 1..];
                let port = if trailing.is_empty() {
                    default_port
                } else {
                    parse_port(trailing.strip_prefix(':').ok_or_else(|| {
                        AuthError::InvalidConfig("invalid IPv6 URL authority".into())
                    })?)?
                };
                (host.to_string(), port)
            } else {
                if authority.matches(':').count() > 1 {
                    return Err(AuthError::InvalidConfig(
                        "IPv6 URL hosts must use brackets".into(),
                    ));
                }
                match authority.rsplit_once(':') {
                    Some((host, port)) => (host.to_string(), parse_port(port)?),
                    None => (authority.to_string(), default_port),
                }
            };
            let dns_host = host.strip_suffix('.').unwrap_or(&host);
            let valid_dns_host = !dns_host.is_empty()
                && dns_host.len() <= 253
                && dns_host.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && label
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                });
            if host.parse::<std::net::IpAddr>().is_err() && !valid_dns_host {
                return Err(AuthError::InvalidConfig(
                    "OAuth URL host must be a valid DNS name or IP address".into(),
                ));
            }
            Ok(Self {
                https,
                host,
                port,
                path,
            })
        }

        fn host_header(&self) -> String {
            let host = if self.host.contains(':') {
                format!("[{}]", self.host)
            } else {
                self.host.clone()
            };
            if self.port == if self.https { 443 } else { 80 } {
                host
            } else {
                format!("{host}:{}", self.port)
            }
        }
    }

    fn parse_port(port: &str) -> Result<u16, AuthError> {
        let port = port
            .parse::<u16>()
            .map_err(|_| AuthError::InvalidConfig("invalid OAuth URL port".into()))?;
        if port == 0 {
            return Err(AuthError::InvalidConfig("OAuth URL port is zero".into()));
        }
        Ok(port)
    }

    #[derive(Clone, Copy)]
    enum BodyMode {
        ContentLength(usize),
        Chunked,
        UntilClose,
    }

    struct ParsedResponse {
        status: u16,
        headers: BTreeMap<String, String>,
        body_mode: BodyMode,
        body_offset: usize,
    }

    impl ParsedResponse {
        fn into_response(self, body: Vec<u8>) -> HttpResponse {
            HttpResponse {
                status: self.status,
                headers: self.headers,
                body,
            }
        }
    }

    fn parse_response_head(data: &[u8]) -> Result<Option<ParsedResponse>, AuthError> {
        let Some(header_position) = data.windows(4).position(|window| window == b"\r\n\r\n") else {
            if data.len() > MAX_RESPONSE_HEADERS {
                return Err(AuthError::Http(
                    "HTTP response headers exceed 32 KiB".into(),
                ));
            }
            return Ok(None);
        };
        let body_offset = header_position + 4;
        if body_offset > MAX_RESPONSE_HEADERS {
            return Err(AuthError::Http(
                "HTTP response headers exceed 32 KiB".into(),
            ));
        }
        let text = std::str::from_utf8(&data[..body_offset])
            .map_err(|_| AuthError::Http("HTTP response headers are not UTF-8".into()))?;
        let mut lines = text[..text.len() - 4].split("\r\n");
        let status_line = lines
            .next()
            .ok_or_else(|| AuthError::Http("missing HTTP status line".into()))?;
        let mut status_parts = status_line.split_whitespace();
        let version = status_parts.next().unwrap_or_default();
        if version != "HTTP/1.1" && version != "HTTP/1.0" {
            return Err(AuthError::Http("unsupported HTTP response version".into()));
        }
        let status_text = status_parts.next().unwrap_or_default();
        if status_text.len() != 3 || !status_text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(AuthError::Http("invalid HTTP status code".into()));
        }
        let status = status_text
            .parse::<u16>()
            .map_err(|_| AuthError::Http("invalid HTTP status code".into()))?;
        if (100..200).contains(&status) {
            return Err(AuthError::Unsupported("interim HTTP responses"));
        }

        let mut headers = BTreeMap::new();
        for line in lines {
            if line.starts_with([' ', '\t']) {
                return Err(AuthError::Http("folded HTTP headers are forbidden".into()));
            }
            let (name, value) = line
                .split_once(':')
                .ok_or_else(|| AuthError::Http("malformed HTTP header".into()))?;
            if !valid_header_name(name) || value.bytes().any(|byte| byte == 0) {
                return Err(AuthError::Http("invalid HTTP header".into()));
            }
            let name = name.to_ascii_lowercase();
            let value = value.trim_matches([' ', '\t']).to_string();
            if headers.insert(name, value).is_some() {
                return Err(AuthError::Http("duplicate HTTP response header".into()));
            }
            if headers.len() > 100 {
                return Err(AuthError::Http("too many HTTP response headers".into()));
            }
        }
        let content_length = headers
            .get("content-length")
            .map(|value| {
                value
                    .parse::<usize>()
                    .map_err(|_| AuthError::Http("invalid HTTP Content-Length".into()))
            })
            .transpose()?;
        if content_length.is_some_and(|length| length > MAX_RESPONSE_BODY) {
            return Err(AuthError::Http("HTTP response body exceeds 1 MiB".into()));
        }
        let transfer_encoding = headers.get("transfer-encoding");
        if transfer_encoding.is_some() && content_length.is_some() {
            return Err(AuthError::Http(
                "HTTP response has both Transfer-Encoding and Content-Length".into(),
            ));
        }
        let chunked = transfer_encoding
            .map(|value| {
                if value.eq_ignore_ascii_case("chunked") {
                    Ok(true)
                } else {
                    Err(AuthError::Unsupported("HTTP transfer coding"))
                }
            })
            .transpose()?
            .unwrap_or(false);
        if headers
            .get("content-encoding")
            .is_some_and(|value| !value.eq_ignore_ascii_case("identity"))
        {
            return Err(AuthError::Unsupported("compressed HTTP responses"));
        }
        let body_mode = if chunked {
            BodyMode::Chunked
        } else if let Some(length) = content_length {
            BodyMode::ContentLength(length)
        } else {
            BodyMode::UntilClose
        };
        Ok(Some(ParsedResponse {
            status,
            headers,
            body_mode,
            body_offset,
        }))
    }

    fn parse_chunked_body(data: &[u8]) -> Result<Option<Vec<u8>>, AuthError> {
        let mut position = 0_usize;
        let mut output = Vec::new();
        loop {
            let Some(line_length) = data[position..]
                .windows(2)
                .position(|window| window == b"\r\n")
            else {
                return Ok(None);
            };
            if line_length == 0 || line_length > 16 {
                return Err(AuthError::Http("invalid HTTP chunk size line".into()));
            }
            let size_text = std::str::from_utf8(&data[position..position + line_length])
                .map_err(|_| AuthError::Http("invalid HTTP chunk size".into()))?;
            if !size_text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(AuthError::Unsupported("HTTP chunk extensions"));
            }
            let size = usize::from_str_radix(size_text, 16)
                .map_err(|_| AuthError::Http("invalid HTTP chunk size".into()))?;
            position += line_length + 2;
            if size == 0 {
                if data.len() < position + 2 {
                    return Ok(None);
                }
                if &data[position..position + 2] != b"\r\n" {
                    return Err(AuthError::Unsupported("HTTP chunk trailers"));
                }
                position += 2;
                if position != data.len() {
                    return Err(AuthError::Http("data follows the final HTTP chunk".into()));
                }
                return Ok(Some(output));
            }
            if output.len().saturating_add(size) > MAX_RESPONSE_BODY {
                return Err(AuthError::Http("HTTP response body exceeds 1 MiB".into()));
            }
            let end = position
                .checked_add(size)
                .ok_or_else(|| AuthError::Http("HTTP chunk size overflow".into()))?;
            let record_end = end
                .checked_add(2)
                .ok_or_else(|| AuthError::Http("HTTP chunk size overflow".into()))?;
            if data.len() < record_end {
                return Ok(None);
            }
            if &data[end..record_end] != b"\r\n" {
                return Err(AuthError::Http(
                    "HTTP chunk is missing its terminator".into(),
                ));
            }
            output.extend_from_slice(&data[position..end]);
            position = record_end;
        }
    }

    fn valid_header_name(name: &str) -> bool {
        !name.is_empty()
            && name.bytes().all(|byte| {
                byte.is_ascii_alphanumeric()
                    || matches!(
                        byte,
                        b'!' | b'#'
                            | b'$'
                            | b'%'
                            | b'&'
                            | b'\''
                            | b'*'
                            | b'+'
                            | b'-'
                            | b'.'
                            | b'^'
                            | b'_'
                            | b'`'
                            | b'|'
                            | b'~'
                    )
            })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn system_urls_are_https_or_loopback_only() {
            assert!(validate_system_url("https://id.twitch.tv/oauth2/token").is_ok());
            assert!(validate_system_url("http://127.0.0.1:8080/token").is_ok());
            assert!(validate_system_url("http://[::1]:8080/token").is_ok());
            assert!(validate_system_url("http://localhost/token").is_ok());
            assert!(validate_system_url("http://example.com/token").is_err());
            assert!(validate_system_url("https://user@example.com/token").is_err());
            assert!(validate_system_url("https://example.com/token#fragment").is_err());
            assert!(validate_system_url("https://::1/token").is_err());
            assert!(validate_system_url("https://exa mple.com/token").is_err());
            assert!(validate_system_url("https://example..com/token").is_err());
            assert!(validate_system_url("https://bad_host.example/token").is_err());
        }

        #[test]
        fn injected_https_never_writes_plaintext() {
            let mut transport = liucast_net::MemoryTransport::default();
            assert!(matches!(
                post_form(
                    &mut transport,
                    "https://id.twitch.tv/oauth2/token",
                    &[],
                    "secret=value"
                ),
                Err(AuthError::TlsUnavailable)
            ));
            assert!(transport.written().is_empty());
        }

        #[test]
        fn response_framing_is_strict_and_bounded() {
            let response = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
            let parsed = parse_response_head(response).unwrap().unwrap();
            assert_eq!(parsed.status, 200);
            assert!(matches!(parsed.body_mode, BodyMode::ContentLength(2)));
            assert!(
                parse_response_head(b"HTTP/1.1 200 OK\r\nContent-Length: nope\r\n\r\n").is_err()
            );
            assert!(parse_response_head(
                b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n"
            )
            .is_err());
            assert!(
                parse_response_head(b"HTTP/1.1 200 OK\r\nContent-Length: 1048577\r\n\r\n").is_err()
            );

            let mut close_delimited = b"HTTP/1.1 200 OK\r\n\r\n".to_vec();
            close_delimited.resize(close_delimited.len() + MAX_RESPONSE_BODY + 1, b'x');
            let mut transport = liucast_net::MemoryTransport::new(close_delimited);
            assert!(post_form(&mut transport, "http://localhost/token", &[], "").is_err());
        }

        #[test]
        fn chunked_response_decoding_is_bounded_and_rejects_trailing_data() {
            assert_eq!(
                parse_chunked_body(b"4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n").unwrap(),
                Some(b"Wikipedia".to_vec())
            );
            assert!(parse_chunked_body(b"4\r\nWiki").unwrap().is_none());
            assert!(parse_chunked_body(b"0\r\n\r\ntrailing").is_err());
            assert!(parse_chunked_body(b"1;x=y\r\na\r\n0\r\n\r\n").is_err());
        }

        #[test]
        fn get_sends_a_read_only_request_and_parses_json() {
            let body = r#"{"items":[]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            let mut transport = liucast_net::MemoryTransport::new(response.into_bytes());
            let parsed = get(
                &mut transport,
                "http://localhost/liveChat/messages?liveChatId=abc&maxResults=200",
                &[("Authorization", "Bearer token")],
            )
            .unwrap();
            assert_eq!(parsed.status, 200);
            assert_eq!(parsed.body, body.as_bytes());
            let written = String::from_utf8(transport.written().to_vec()).unwrap();
            assert!(written
                .starts_with("GET /liveChat/messages?liveChatId=abc&maxResults=200 HTTP/1.1\r\n"));
            assert!(written.contains("Authorization: Bearer token\r\n"));
            assert!(!written.contains("Content-Length"));
        }

        #[test]
        fn get_rejects_https_on_injected_transport_and_non_loopback_http() {
            let mut transport = liucast_net::MemoryTransport::default();
            assert!(matches!(
                get(
                    &mut transport,
                    "https://youtube.googleapis.com/youtube/v3/liveChat/messages",
                    &[]
                ),
                Err(AuthError::TlsUnavailable)
            ));
            assert!(transport.written().is_empty());
            let mut transport = liucast_net::MemoryTransport::default();
            assert!(matches!(
                get(&mut transport, "http://example.com/messages", &[]),
                Err(AuthError::InvalidConfig(_))
            ));
        }
    }
}

pub mod sha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    pub fn digest(data: &[u8]) -> [u8; 32] {
        // TODO(opt-hw): scalar SHA-256 is used for PKCE and OAuth integrity checks.
        // Evaluate SHA-NI/AVX2 on x64 and ARMv8 crypto extensions on aarch64.
        let mut state = [
            0x6a09e667_u32,
            0xbb67ae85,
            0x3c6ef372,
            0xa54ff53a,
            0x510e527f,
            0x9b05688c,
            0x1f83d9ab,
            0x5be0cd19,
        ];
        let bit_len = (data.len() as u64).wrapping_mul(8);
        let mut padded = data.to_vec();
        padded.push(0x80);
        while padded.len() % 64 != 56 {
            padded.push(0);
        }
        padded.extend_from_slice(&bit_len.to_be_bytes());
        for chunk in padded.as_chunks::<64>().0 {
            let mut schedule = [0_u32; 64];
            for (index, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
                schedule[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
            }
            for index in 16..64 {
                let s0 = schedule[index - 15].rotate_right(7)
                    ^ schedule[index - 15].rotate_right(18)
                    ^ (schedule[index - 15] >> 3);
                let s1 = schedule[index - 2].rotate_right(17)
                    ^ schedule[index - 2].rotate_right(19)
                    ^ (schedule[index - 2] >> 10);
                schedule[index] = schedule[index - 16]
                    .wrapping_add(s0)
                    .wrapping_add(schedule[index - 7])
                    .wrapping_add(s1);
            }
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
            for index in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let choose = (e & f) ^ ((!e) & g);
                let temp1 = h
                    .wrapping_add(s1)
                    .wrapping_add(choose)
                    .wrapping_add(K[index])
                    .wrapping_add(schedule[index]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let majority = (a & b) ^ (a & c) ^ (b & c);
                let temp2 = s0.wrapping_add(majority);
                h = g;
                g = f;
                f = e;
                e = d.wrapping_add(temp1);
                d = c;
                c = b;
                b = a;
                a = temp1.wrapping_add(temp2);
            }
            for (slot, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
                *slot = slot.wrapping_add(value);
            }
        }
        let mut output = [0_u8; 32];
        for (chunk, value) in output.as_chunks_mut::<4>().0.iter_mut().zip(state) {
            chunk.copy_from_slice(&value.to_be_bytes());
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_secrets::MemorySecretStore;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn sha256_matches_standard_vectors() {
        assert_eq!(
            hex(&sha256::digest(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256::digest(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn pkce_and_authorization_url_are_well_formed() {
        let pkce = PkcePair::generate().unwrap();
        assert_eq!(pkce.verifier.len(), 43);
        assert_eq!(pkce.challenge.len(), 43);
        let config = OAuthProvider::Twitch.config(
            "client",
            "http://127.0.0.1:1234/callback",
            vec!["chat:read".into()],
        );
        let client = OAuthClient::new(liucast_net::MemoryTransport::default(), config);
        let url = client.authorization_url("state", &pkce.challenge).unwrap();
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("state=state"));
        assert!(url.contains("chat%3Aread"));
        let config = OAuthProvider::Twitch.config("client", "http://127.0.0.1/callback", vec![]);
        let client = OAuthClient::new(liucast_net::MemoryTransport::default(), config);
        assert!(client
            .authorization_url("state", &pkce.challenge)
            .unwrap()
            .contains("scope="));
    }

    #[test]
    fn token_response_supports_provider_scopes_and_redacts_error_bodies_and_pkce() {
        let make = |status, body: &str| http::HttpResponse {
            status,
            headers: std::collections::BTreeMap::new(),
            body: body.as_bytes().to_vec(),
        };
        for (scope, expected) in [
            (
                r#"["channel:read:stream_key","chat:read"]"#,
                "channel:read:stream_key chat:read",
            ),
            (r#""youtube.readonly""#, "youtube.readonly"),
        ] {
            let body = format!(r#"{{"access_token":"fixture-private","scope":{scope}}}"#);
            assert_eq!(
                parse_token_response(make(200, &body))
                    .unwrap()
                    .scope
                    .as_deref(),
                Some(expected)
            );
        }
        assert!(parse_token_response(make(
            200,
            r#"{"access_token":"fixture-private","scope":[123]}"#
        ))
        .is_err());
        let error = parse_token_response(make(400, "fixture-private"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("400"));
        assert!(!error.contains("fixture-private"));
        let pkce = PkcePair {
            verifier: "fixture-private".into(),
            challenge: "public-challenge".into(),
        };
        assert!(!format!("{pkce:?}").contains("fixture-private"));
    }

    #[test]
    fn token_exchange_works_against_a_local_http_contract() {
        let body = r#"{"access_token":"access","refresh_token":"refresh","token_type":"bearer","expires_in":3600}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let transport = liucast_net::MemoryTransport::new(response.into_bytes());
        let mut config =
            OAuthProvider::Twitch.config("client", "http://127.0.0.1/callback", vec![]);
        config.token_url = "http://localhost/token".into();
        let mut client = OAuthClient::new(transport, config);
        let tokens = client.exchange_code("code", "verifier").unwrap();
        assert_eq!(tokens.access_token, "access");
        assert_eq!(tokens.refresh_token.as_deref(), Some("refresh"));
        assert_eq!(tokens.expires_in, Some(3600));
        assert!(!format!("{tokens:?}").contains("\"access\""));
    }

    #[test]
    fn system_oauth_uses_loopback_tcp_and_fresh_connections() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for request_index in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buffer = [0_u8; 1024];
                loop {
                    let count = stream.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&buffer[..count]);
                    let Some(header_end) = request
                        .windows(4)
                        .position(|window| window == b"\r\n\r\n")
                        .map(|position| position + 4)
                    else {
                        continue;
                    };
                    let headers = std::str::from_utf8(&request[..header_end]).unwrap();
                    let content_length = headers
                        .split("\r\n")
                        .find_map(|line| line.strip_prefix("Content-Length: "))
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    if request.len() >= header_end + content_length {
                        break;
                    }
                }
                let request = String::from_utf8(request).unwrap();
                assert!(request.starts_with("POST /token HTTP/1.1\r\n"));
                if request_index == 0 {
                    assert!(request.contains("grant_type=authorization_code"));
                    assert!(request.contains("code_verifier=verifier"));
                } else {
                    assert!(request.contains("grant_type=refresh_token"));
                    assert!(request.contains("refresh_token=refresh"));
                }
                let body = if request_index == 0 {
                    r#"{"access_token":"access","refresh_token":"refresh"}"#
                } else {
                    r#"{"access_token":"access"}"#
                };
                let split = body.len() / 2;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{split:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
                    &body[..split],
                    body.len() - split,
                    &body[split..]
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
        });

        let mut config =
            OAuthProvider::Twitch.config("client", "http://127.0.0.1/callback", vec![]);
        config.token_url = format!("http://{address}/token");
        let client = SystemOAuthClient::new(config, std::time::Duration::from_secs(2)).unwrap();
        let exchanged = client.exchange_code("code", "verifier").unwrap();
        assert_eq!(exchanged.access_token, "access");
        let refreshed = client.refresh("refresh").unwrap();
        assert_eq!(refreshed.access_token, "access");
        assert_eq!(refreshed.refresh_token.as_deref(), Some("refresh"));
        server.join().unwrap();
    }

    #[test]
    fn token_store_uses_secret_store_without_plaintext_debug() {
        let store = MemorySecretStore::default();
        let tokens = OAuthTokens {
            access_token: "access-secret".into(),
            refresh_token: Some("refresh-secret".into()),
            token_type: "bearer".into(),
            expires_in: Some(60),
            scope: None,
        };
        let oauth_store = OAuthTokenStore::new(store, OAuthProvider::YouTube);
        assert_eq!(oauth_store.service(), "org.liucast.oauth.youtube");
        oauth_store.save(&tokens).unwrap();
        let loaded = oauth_store.load().unwrap().unwrap();
        assert_eq!(loaded.access_token, "access-secret");
        assert_eq!(loaded.refresh_token.as_deref(), Some("refresh-secret"));
        assert!(!format!("{tokens:?}").contains("access-secret"));
        oauth_store.clear().unwrap();
        assert!(oauth_store.load().unwrap().is_none());
    }

    #[test]
    fn tiktok_scope_is_marked_as_requiring_approval() {
        assert!(OAuthProvider::TikTok.requires_approved_live_scope());
        assert!(!OAuthProvider::Twitch.requires_approved_live_scope());
    }

    #[test]
    fn session_save_uses_one_credential_and_does_not_mix_old_refresh_tokens() {
        use liucast_secrets::{SecretKey, SecretStore};
        let memory = MemorySecretStore::default();
        memory
            .set(SecretKey::TwitchOAuthAccessToken, "legacy-access")
            .unwrap();
        memory
            .set(SecretKey::TwitchOAuthRefreshToken, "legacy-refresh")
            .unwrap();
        let store = OAuthTokenStore::new(&memory, OAuthProvider::Twitch);
        assert_eq!(store.load().unwrap().unwrap().access_token, "legacy-access");
        store
            .save(&OAuthTokens {
                access_token: "new-access".into(),
                refresh_token: None,
                token_type: "bearer".into(),
                expires_in: None,
                scope: None,
            })
            .unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.access_token, "new-access");
        assert_eq!(loaded.refresh_token, None);
        assert_eq!(
            memory
                .get(SecretKey::TwitchOAuthAccessToken)
                .unwrap()
                .as_deref(),
            Some("legacy-access")
        );
        store.clear().unwrap();
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn failed_single_credential_save_preserves_previous_session() {
        use liucast_secrets::{SecretError, SecretKey, SecretStore};
        struct FailingStore {
            memory: MemorySecretStore,
            fail: std::sync::atomic::AtomicBool,
        }
        impl SecretStore for FailingStore {
            fn get(&self, key: SecretKey) -> Result<Option<String>, SecretError> {
                self.memory.get(key)
            }
            fn set(&self, key: SecretKey, value: &str) -> Result<(), SecretError> {
                if self.fail.load(std::sync::atomic::Ordering::Relaxed) {
                    return Err(SecretError::Backend("fixture-private".into()));
                }
                self.memory.set(key, value)
            }
            fn delete(&self, key: SecretKey) -> Result<(), SecretError> {
                self.memory.delete(key)
            }
        }
        let backend = FailingStore {
            memory: MemorySecretStore::default(),
            fail: std::sync::atomic::AtomicBool::new(false),
        };
        let store = OAuthTokenStore::new(&backend, OAuthProvider::YouTube);
        let mut tokens = OAuthTokens {
            access_token: "previous".into(),
            refresh_token: Some("previous-refresh".into()),
            token_type: "bearer".into(),
            expires_in: None,
            scope: None,
        };
        store.save(&tokens).unwrap();
        backend
            .fail
            .store(true, std::sync::atomic::Ordering::Relaxed);
        tokens.access_token = "new".into();
        tokens.refresh_token = Some("new-refresh".into());
        assert!(!store
            .save(&tokens)
            .unwrap_err()
            .to_string()
            .contains("fixture-private"));
        let previous = store.load().unwrap().unwrap();
        assert_eq!(previous.access_token, "previous");
        assert_eq!(previous.refresh_token.as_deref(), Some("previous-refresh"));
    }

    #[test]
    fn refresh_without_rotated_token_retains_original_refresh() {
        let body = r#"{"access_token":"new-access"}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut config =
            OAuthProvider::Twitch.config("client", "http://127.0.0.1/callback", vec![]);
        config.token_url = "http://127.0.0.1/token".into();
        let mut client = OAuthClient::new(
            liucast_net::MemoryTransport::new(response.into_bytes()),
            config,
        );
        assert_eq!(
            client
                .refresh("old-refresh")
                .unwrap()
                .refresh_token
                .as_deref(),
            Some("old-refresh")
        );
    }

    #[test]
    fn loopback_rejects_state_mismatch() {
        let receiver = LoopbackReceiver::bind().unwrap();
        let address = format!("127.0.0.1:{}", receiver.port);
        let handle = std::thread::spawn(move || {
            use std::io::Write;
            let mut stream = std::net::TcpStream::connect(address).unwrap();
            stream
                .write_all(
                    b"GET /callback?code=code&state=wrong HTTP/1.1\r\nHost: localhost\r\n\r\n",
                )
                .unwrap();
        });
        let result = receiver.wait_for_code("expected", std::time::Duration::from_secs(1));
        handle.join().unwrap();
        assert!(matches!(result, Err(AuthError::InvalidConfig(_))));
    }
}
