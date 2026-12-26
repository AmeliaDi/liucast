use std::fmt;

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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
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
    TlsUnavailable,
    Unsupported(&'static str),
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
            Self::TlsUnavailable => write!(
                f,
                "OAuth token exchange requires an unavailable TLS transport"
            ),
            Self::Unsupported(feature) => write!(f, "unsupported OAuth feature: {feature}"),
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
        if self.config.client_id.trim().is_empty() {
            return Err(AuthError::InvalidConfig("client id is required".into()));
        }
        if self.config.redirect_uri.trim().is_empty() {
            return Err(AuthError::InvalidConfig("redirect URI is required".into()));
        }
        let mut parameters = vec![
            ("response_type".to_string(), "code".to_string()),
            ("client_id".to_string(), self.config.client_id.clone()),
            ("redirect_uri".to_string(), self.config.redirect_uri.clone()),
            ("state".to_string(), state.to_string()),
            ("code_challenge".to_string(), challenge.to_string()),
            ("code_challenge_method".to_string(), "S256".to_string()),
        ];
        if !self.config.scopes.is_empty() {
            parameters.push(("scope".into(), self.config.scopes.join(" ")));
        }
        parameters.extend(self.config.extra_authorization_params.clone());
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
        let separator = if self.config.authorization_url.contains('?') {
            '&'
        } else {
            '?'
        };
        Ok(format!(
            "{}{separator}{query}",
            self.config.authorization_url
        ))
    }

    pub fn exchange_code(&mut self, code: &str, verifier: &str) -> Result<OAuthTokens, AuthError> {
        if code.trim().is_empty() || verifier.trim().is_empty() {
            return Err(AuthError::InvalidConfig(
                "authorization code and PKCE verifier are required".into(),
            ));
        }
        let mut parameters = vec![
            ("grant_type", "authorization_code".to_string()),
            ("code", code.to_string()),
            ("redirect_uri", self.config.redirect_uri.clone()),
            ("client_id", self.config.client_id.clone()),
            ("code_verifier", verifier.to_string()),
        ];
        let extra = self.config.extra_authorization_params.clone();
        for (name, value) in &extra {
            parameters.push((name.as_str(), value.clone()));
        }
        self.token_request(&parameters)
    }

    pub fn refresh(&mut self, refresh_token: &str) -> Result<OAuthTokens, AuthError> {
        if refresh_token.is_empty() {
            return Err(AuthError::InvalidConfig("refresh token is required".into()));
        }
        self.token_request(&[
            ("grant_type", "refresh_token".to_string()),
            ("refresh_token", refresh_token.to_string()),
            ("client_id", self.config.client_id.clone()),
        ])
    }

    fn token_request(&mut self, parameters: &[(&str, String)]) -> Result<OAuthTokens, AuthError> {
        let body = parameters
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
        let response = http::post_form(
            &mut self.transport,
            &self.config.token_url,
            &[("Accept", "application/json")],
            &body,
        )?;
        if !(200..300).contains(&response.status) {
            return Err(AuthError::Http(format!(
                "token endpoint returned HTTP {}: {}",
                response.status,
                String::from_utf8_lossy(&response.body)
            )));
        }
        let text = std::str::from_utf8(&response.body)
            .map_err(|_| AuthError::Json("token response is not UTF-8".into()))?;
        let json = liucast_encoding::parse_json(text)
            .map_err(|error| AuthError::Json(error.to_string()))?;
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
        let scope = json
            .get("scope")
            .and_then(|value| value.as_str())
            .map(str::to_string);
        Ok(OAuthTokens {
            access_token,
            refresh_token,
            token_type,
            expires_in,
            scope,
        })
    }
}

pub struct LoopbackReceiver {
    listener: std::net::TcpListener,
    port: u16,
}

impl LoopbackReceiver {
    pub fn bind() -> Result<Self, AuthError> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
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
        self.listener
            .set_nonblocking(true)
            .map_err(|error| AuthError::Io(error.to_string()))?;
        let deadline = std::time::Instant::now() + timeout;
        let (mut stream, _) = loop {
            match self.listener.accept() {
                Ok(connection) => break connection,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if std::time::Instant::now() >= deadline {
                        return Err(AuthError::Io(
                            "timed out waiting for the OAuth redirect".into(),
                        ));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(error) => return Err(AuthError::Io(error.to_string())),
            }
        };
        stream
            .set_nonblocking(false)
            .map_err(|error| AuthError::Io(error.to_string()))?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|error| AuthError::Io(error.to_string()))?;
        let mut request = Vec::new();
        let mut buffer = [0_u8; 1024];
        use std::io::Read;
        loop {
            let read = stream
                .read(&mut buffer)
                .map_err(|error| AuthError::Io(error.to_string()))?;
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        let text = String::from_utf8_lossy(&request);
        let first_line = text.lines().next().unwrap_or_default();
        let path = first_line.split_whitespace().nth(1).unwrap_or_default();
        let query = path.split_once('?').map(|(_, query)| query).unwrap_or("");
        let mut code = None;
        let mut state = None;
        for pair in query.split('&') {
            if let Some((name, value)) = pair.split_once('=') {
                let value = liucast_encoding::percent_decode(value)
                    .map_err(|error| AuthError::InvalidConfig(error.to_string()))?;
                match name {
                    "code" => code = Some(value),
                    "state" => state = Some(value),
                    "error" => {
                        return Err(AuthError::Http(format!("authorization failed: {value}")))
                    }
                    _ => {}
                }
            }
        }
        let response = if state.as_deref() == Some(expected_state) && code.is_some() {
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 32\r\nConnection: close\r\n\r\nLiuCast: authorization received."
        } else {
            "HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain\r\nContent-Length: 32\r\nConnection: close\r\n\r\nLiuCast: invalid OAuth callback."
        };
        use std::io::Write;
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
        if state.as_deref() != Some(expected_state) {
            return Err(AuthError::InvalidConfig(
                "OAuth state mismatch; possible CSRF".into(),
            ));
        }
        code.ok_or(AuthError::MissingField("code"))
    }
}

pub struct OAuthTokenStore<S> {
    store: S,
    service: String,
    access_key: liucast_secrets::SecretKey,
    refresh_key: liucast_secrets::SecretKey,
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
        }
    }

    pub fn service(&self) -> &str {
        &self.service
    }

    pub fn save(&self, tokens: &OAuthTokens) -> Result<(), AuthError> {
        self.store
            .set(self.access_key, &tokens.access_token)
            .map_err(|error| AuthError::InvalidConfig(error.to_string()))?;
        if let Some(refresh) = &tokens.refresh_token {
            self.store
                .set(self.refresh_key, refresh)
                .map_err(|error| AuthError::InvalidConfig(error.to_string()))?;
        }
        Ok(())
    }

    pub fn load(&self) -> Result<Option<OAuthTokens>, AuthError> {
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
    use super::AuthError;

    pub struct HttpResponse {
        pub status: u16,
        pub headers: std::collections::BTreeMap<String, String>,
        pub body: Vec<u8>,
    }

    pub fn post_form<T: liucast_net::Transport>(
        transport: &mut T,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, AuthError> {
        let (tls, host, port, path) = parse_http_url(url)?;
        if tls {
            return Err(AuthError::TlsUnavailable);
        }
        let host_header = if port == 80 {
            host
        } else {
            format!("{host}:{port}")
        };
        let mut request = format!(
            "POST {path} HTTP/1.1\r\nHost: {host_header}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        request.push_str(body);
        transport
            .write_all(request.as_bytes())
            .map_err(|error| AuthError::Io(error.to_string()))?;
        transport
            .flush()
            .map_err(|error| AuthError::Io(error.to_string()))?;
        let mut response = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let read = transport
                .read(&mut buffer)
                .map_err(|error| AuthError::Io(error.to_string()))?;
            if read == 0 {
                break;
            }
            response.extend_from_slice(&buffer[..read]);
            if let Some(parsed) = parse_http_response(&response) {
                if response.len() >= parsed.body_offset + parsed.content_length {
                    break;
                }
            }
        }
        let parsed = parse_http_response(&response)
            .ok_or_else(|| AuthError::Http("incomplete HTTP response".into()))?;
        Ok(HttpResponse {
            status: parsed.status,
            headers: parsed.headers,
            body: response[parsed.body_offset..].to_vec(),
        })
    }

    fn parse_http_url(url: &str) -> Result<(bool, String, u16, String), AuthError> {
        let (tls, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (false, rest)
        } else {
            return Err(AuthError::InvalidConfig(
                "token URL must use http:// or https://".into(),
            ));
        };
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() => {
                let port = port
                    .parse::<u16>()
                    .map_err(|_| AuthError::InvalidConfig("invalid token port".into()))?;
                (host.to_string(), port)
            }
            _ => (authority.to_string(), if tls { 443 } else { 80 }),
        };
        if host.is_empty() {
            return Err(AuthError::InvalidConfig("token URL is missing host".into()));
        }
        Ok((tls, host, port, format!("/{path}")))
    }

    struct ParsedResponse {
        status: u16,
        headers: std::collections::BTreeMap<String, String>,
        content_length: usize,
        body_offset: usize,
    }

    fn parse_http_response(data: &[u8]) -> Option<ParsedResponse> {
        let header_end = data.windows(4).position(|window| window == b"\r\n\r\n")? + 4;
        let text = std::str::from_utf8(&data[..header_end]).ok()?;
        let mut lines = text.split("\r\n");
        let status = lines
            .next()?
            .split_whitespace()
            .nth(1)?
            .parse::<u16>()
            .ok()?;
        let mut headers = std::collections::BTreeMap::new();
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
