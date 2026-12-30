//! One native OAuth attempt; credentials never enter snapshots or Blood messages.
use crate::oauth_vigilance::Session;
use liucast_auth::{
    validate_native_identity as validate_identity, AuthError, LoopbackReceiver, OAuthProvider,
    OAuthTokens, ProviderConfig, SystemOAuthClient,
};
use liucast_ui::{OAuthConfigView, OAuthView};
use liucast_ui_core::UiCore;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
enum AttemptKind {
    Login,
    Revalidate,
    Restore,
    Renew,
}

struct Completed {
    tokens: OAuthTokens,
    at: Instant,
}

struct Attempt {
    provider: OAuthProvider,
    kind: AttemptKind,
    cancelled: Arc<AtomicBool>,
    handle: JoinHandle<Result<Completed, AuthError>>,
}

struct Removal {
    provider: OAuthProvider,
    handle: JoinHandle<Result<(), AuthError>>,
}

pub(super) struct NativeOAuth {
    clients: [Option<String>; 2],
    attempt: Option<Attempt>,
    configuration: Option<OAuthConfigView>,
    sessions: [Option<Session>; 2],
    removal: Option<Removal>,
    confirm_removal: Option<OAuthProvider>,
}

impl NativeOAuth {
    pub(super) fn new(twitch: Option<String>, youtube: Option<String>) -> Result<Self, String> {
        let clients = [twitch, youtube];
        validate_clients(&clients)?;
        Ok(Self {
            clients,
            attempt: None,
            configuration: None,
            sessions: [None, None],
            removal: None,
            confirm_removal: None,
        })
    }

    pub(super) fn view(&self) -> OAuthView {
        let now = Instant::now();
        let validated = |index: usize| {
            self.sessions[index]
                .as_ref()
                .is_some_and(|session| session.fresh(now))
                && !self.attempt.as_ref().is_some_and(|attempt| {
                    provider_index(attempt.provider) == index
                        && attempt.cancelled.load(Ordering::Acquire)
                })
        };
        OAuthView {
            twitch_ready: self.clients[0].is_some(),
            youtube_ready: self.clients[1].is_some(),
            busy: self.busy(),
            twitch_validated: validated(0),
            youtube_validated: validated(1),
            configuration: self.configuration.clone(),
            forget_youtube: self.confirm_removal == Some(OAuthProvider::YouTube),
        }
    }

    pub(super) fn editing(&self) -> bool {
        self.configuration.is_some()
    }

    pub(super) fn modal_open(&self) -> bool {
        self.editing() || self.confirm_removal.is_some()
    }

    pub(super) fn blocks_event(&self, event: &liucast_ui::UiEvent) -> bool {
        use liucast_ui::UiEvent;
        self.modal_open()
            && !matches!(event, UiEvent::DesignAction { .. } | UiEvent::Quit)
            && !(self.editing()
                && matches!(
                    event,
                    UiEvent::InspectorChar(_) | UiEvent::InspectorBackspace
                ))
    }

    fn busy(&self) -> bool {
        self.attempt.is_some() || self.removal.is_some()
    }

    pub(super) fn character(&mut self, ch: char) -> Result<(), String> {
        let draft = self
            .configuration
            .as_mut()
            .ok_or("OAuth: formulario cerrado")?;
        if !ch.is_ascii() || !valid_client_character(ch as u8) {
            return Err("OAuth: solo letras ASCII, numeros, guion, punto y guion bajo".into());
        }
        let value = &mut draft.client_ids[draft.selected];
        if value.len() >= 256 {
            return Err("OAuth: Client ID limitado a 256 caracteres".into());
        }
        value.push(ch);
        Ok(())
    }

    pub(super) fn backspace(&mut self) -> Result<(), String> {
        let draft = self
            .configuration
            .as_mut()
            .ok_or("OAuth: formulario cerrado")?;
        draft.client_ids[draft.selected].pop();
        Ok(())
    }

    pub(super) fn cancel(&self) {
        if let Some(attempt) = &self.attempt {
            attempt.cancelled.store(true, Ordering::Release);
        }
    }

    pub(super) fn action(
        &mut self,
        core: &mut UiCore,
        state: &mut [u32; 8],
        action: u32,
    ) -> Result<bool, String> {
        if matches!(action, 230 | 231 | 240 | 241) {
            return self.stored_with(
                core,
                state,
                action,
                |provider| {
                    liucast_auth::OAuthTokenStore::new(
                        liucast_secrets::SystemSecretStore::new(format!(
                            "org.liucast.oauth.{}",
                            provider.name()
                        )),
                        provider,
                    )
                    .load()
                },
                move |config, tokens, cancelled| {
                    if matches!(action, 240 | 241) {
                        crate::oauth_renewal::renew(config, tokens, cancelled, checked_tokens)
                    } else {
                        checked_tokens(config, tokens, cancelled)
                    }
                },
            );
        }
        self.action_with(core, state, action, |provider| {
            liucast_auth::OAuthTokenStore::new(
                liucast_secrets::SystemSecretStore::new(format!(
                    "org.liucast.oauth.{}",
                    provider.name()
                )),
                provider,
            )
            .clear()
        })
    }

    fn stored_with(
        &mut self,
        core: &mut UiCore,
        state: &mut [u32; 8],
        action: u32,
        load: impl FnOnce(OAuthProvider) -> Result<Option<OAuthTokens>, AuthError> + Send + 'static,
        check: impl FnOnce(ProviderConfig, OAuthTokens, Arc<AtomicBool>) -> Result<OAuthTokens, AuthError>
            + Send
            + 'static,
    ) -> Result<bool, String> {
        if !matches!(action, 230 | 231 | 240 | 241) || self.modal_open() || self.busy() {
            return Err(
                "OAuth: cierra el modal y espera el trabajo antes de restaurar/renovar".into(),
            );
        }
        let renewing = matches!(action, 240 | 241);
        let index = (action - if renewing { 240 } else { 230 }) as usize;
        let client = self.clients[index]
            .clone()
            .ok_or("OAuth: configura el Client ID publico antes de restaurar/renovar")?;
        let provider = if index == 0 {
            OAuthProvider::Twitch
        } else {
            OAuthProvider::YouTube
        };
        let config = provider.config(client, "http://127.0.0.1/callback", vec![]);
        self.spawn(
            provider,
            if renewing {
                AttemptKind::Renew
            } else {
                AttemptKind::Restore
            },
            move |cancelled| {
                if cancelled.load(Ordering::Acquire) {
                    return Err(AuthError::Cancelled);
                }
                let mut tokens =
                    load(provider)?.ok_or(AuthError::MissingField("local_credentials"))?;
                if cancelled.load(Ordering::Acquire) {
                    return Err(AuthError::Cancelled);
                }
                tokens.expires_in = None;
                check(config, tokens, cancelled)
            },
        )?;
        self.sessions[index] = None;
        state[4] = 1;
        core.set_status(if renewing {
            "OAuth: renovacion y validacion en curso. Esc descarta; no deshace rotacion remota."
        } else {
            "OAuth: lectura y validacion local en curso; sin navegador ni renovacion. Esc cancela."
        });
        Ok(true)
    }

    fn action_with(
        &mut self,
        core: &mut UiCore,
        state: &mut [u32; 8],
        action: u32,
        clear: impl FnOnce(OAuthProvider) -> Result<(), AuthError> + Send + 'static,
    ) -> Result<bool, String> {
        if let Some(provider) = self.confirm_removal {
            match action {
                24 => {
                    self.confirm_removal = None;
                    state[4] = 1;
                    core.set_status(
                        "OAuth: borrado local cancelado; no se eliminaron credenciales.",
                    );
                }
                223 => {
                    self.start_removal(provider, clear)?;
                    self.sessions[provider_index(provider)] = None;
                    self.confirm_removal = None;
                    state[4] = 1;
                    core.set_status("OAuth: borrado local en curso; no se puede deshacer. No revoca al proveedor.");
                }
                _ => {
                    return Err(
                        "OAuth: confirma o cancela el borrado local antes de otro control".into(),
                    )
                }
            }
            return Ok(true);
        }
        if action == 223 {
            return Err(
                "OAuth: el borrado requiere una confirmacion activa; no se inicia otro trabajo"
                    .into(),
            );
        }
        let busy = self.busy();
        if let Some(draft) = &mut self.configuration {
            match action {
                24 => {
                    self.configuration = None;
                    state[4] = 1;
                    core.set_status(
                        "OAuth: configuracion cancelada; Client IDs anteriores conservados.",
                    );
                }
                206 | 207 => draft.selected = (action - 206) as usize,
                208 => {
                    if busy {
                        return Err("OAuth: espera o cancela la revision antes de aplicar".into());
                    }
                    let clients = [
                        (!draft.client_ids[0].is_empty()).then(|| draft.client_ids[0].clone()),
                        (!draft.client_ids[1].is_empty()).then(|| draft.client_ids[1].clone()),
                    ];
                    validate_clients(&clients)?;
                    for (index, client) in clients.iter().enumerate() {
                        if client != &self.clients[index] {
                            self.sessions[index] = None;
                        }
                    }
                    self.clients = clients;
                    self.configuration = None;
                    state[4] = 1;
                    core.set_status("OAuth: Client IDs publicos aplicados a esta sesion; selecciona proveedor. No se inicia login.");
                }
                209 => draft.client_ids[draft.selected].clear(),
                210 => draft.selected = 1 - draft.selected,
                _ => {
                    return Err(
                        "OAuth: aplica o cancela el formulario antes de otro control".into(),
                    )
                }
            }
            return Ok(true);
        }
        if matches!(action, 221 | 222) {
            if self.busy() {
                return Err("OAuth: espera el trabajo pendiente antes de borrar".into());
            }
            self.confirm_removal = Some(if action == 221 {
                OAuthProvider::Twitch
            } else {
                OAuthProvider::YouTube
            });
            state[4] = 8;
            return Ok(true);
        }
        if action == 62 {
            if self.busy() {
                return Err("OAuth: espera el trabajo pendiente antes de configurar".into());
            }
            self.configuration = Some(OAuthConfigView {
                client_ids: self.clients.clone().map(|id| id.unwrap_or_default()),
                selected: 0,
            });
            state[4] = 7;
            core.set_status("OAuth: registra tus apps. Solo Client IDs PUBLICOS; no pegues client secrets, tokens ni stream keys.");
            return Ok(true);
        }
        if action == 20 {
            state[4] = 1;
            core.set_status(if self.removal.is_some() {
                "OAuth: borrado local pendiente; Esc no cancela ni revoca la cuenta remota."
            } else {
                "OAuth: usa un Client ID publico registrado; Esc cancela. EMITIR sigue bloqueado."
            });
            return Ok(true);
        }
        if !matches!(action, 60 | 61) {
            return Ok(false);
        }
        if self.busy() {
            return Err("OAuth: hay un trabajo pendiente; espera su finalizacion".into());
        }
        let index = (action - 60) as usize;
        let client_id = self.clients[index]
            .clone()
            .ok_or("OAuth: falta configurar el Client ID publico")?;
        let provider = if index == 0 {
            OAuthProvider::Twitch
        } else {
            OAuthProvider::YouTube
        };
        self.spawn(provider, AttemptKind::Login, move |cancelled| {
            run(provider, client_id, &cancelled)
        })?;
        state[4] = 1;
        core.set_status("OAuth: autoriza en el navegador del sistema; Esc cancela. No se emite.");
        Ok(true)
    }

    fn spawn(
        &mut self,
        provider: OAuthProvider,
        kind: AttemptKind,
        work: impl FnOnce(Arc<AtomicBool>) -> Result<OAuthTokens, AuthError> + Send + 'static,
    ) -> Result<(), String> {
        if provider == OAuthProvider::TikTok {
            return Err("OAuth: proveedor nativo no soportado".into());
        }
        if self.busy() {
            return Err("OAuth: solo un worker permitido".into());
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let handle = std::thread::Builder::new()
            .name("liucast-oauth".into())
            .spawn(move || {
                work(flag).map(|tokens| Completed {
                    tokens,
                    at: Instant::now(),
                })
            })
            .map_err(|_| "OAuth: no se pudo iniciar el worker")?;
        self.attempt = Some(Attempt {
            provider,
            kind,
            cancelled,
            handle,
        });
        Ok(())
    }

    pub(super) fn poll(&mut self, core: &mut UiCore) -> bool {
        let scheduled = self.schedule_with(core, Instant::now(), checked_tokens);
        let completed = self.poll_with(core, |provider, tokens| {
            liucast_auth::OAuthTokenStore::new(
                liucast_secrets::SystemSecretStore::new(format!(
                    "org.liucast.oauth.{}",
                    provider.name()
                )),
                provider,
            )
            .save(tokens)
        });
        let removed = self.poll_removal(core);
        scheduled || completed || removed
    }

    fn start_removal(
        &mut self,
        provider: OAuthProvider,
        clear: impl FnOnce(OAuthProvider) -> Result<(), AuthError> + Send + 'static,
    ) -> Result<(), String> {
        if provider == OAuthProvider::TikTok {
            return Err("OAuth: proveedor nativo no soportado".into());
        }
        if self.busy() {
            return Err("OAuth: espera el trabajo pendiente antes de borrar".into());
        }
        let handle = std::thread::Builder::new()
            .name("liucast-oauth-clear".into())
            .spawn(move || clear(provider))
            .map_err(|_| "OAuth: no se pudo iniciar el borrado local")?;
        self.removal = Some(Removal { provider, handle });
        Ok(())
    }

    fn poll_removal(&mut self, core: &mut UiCore) -> bool {
        if !self
            .removal
            .as_ref()
            .is_some_and(|removal| removal.handle.is_finished())
        {
            return false;
        }
        let removal = self.removal.take().expect("finished credential removal");
        match removal.handle.join() {
            Ok(Ok(())) => core.set_status(format!("OAuth {}: credenciales locales eliminadas o no presentes. Cuenta remota NO revocada.", removal.provider.name())),
            Ok(Err(error)) => {
                let category = match error {
                    AuthError::Io(_) | AuthError::InvalidConfig(_) => "almacen no confirmo las eliminaciones",
                    AuthError::Cancelled => "backend interrumpido",
                    _ => "backend no disponible",
                };
                core.set_status(format!("OAuth: borrado local incompleto; {category}. Reintenta. Cuenta remota NO revocada."));
            }
            Err(_) => core.set_status("OAuth: worker de borrado fallo; eliminacion incompleta, reintenta. Cuenta remota NO revocada."),
        }
        true
    }

    fn schedule_with(
        &mut self,
        core: &mut UiCore,
        now: Instant,
        validate: impl FnOnce(ProviderConfig, OAuthTokens, Arc<AtomicBool>) -> Result<OAuthTokens, AuthError>
            + Send
            + 'static,
    ) -> bool {
        if self.busy() {
            return false;
        }
        let mut changed = false;
        for session in &mut self.sessions {
            if session.as_ref().is_some_and(|session| session.expired(now)) {
                *session = None;
                core.set_status("OAuth: sesion caducada; reautoriza. Credencial del sistema conservada; EMITIR bloqueado.");
                changed = true;
            }
        }
        let Some(index) = self
            .sessions
            .iter()
            .position(|session| session.as_ref().is_some_and(|session| session.due(now)))
        else {
            return changed;
        };
        let provider = if index == 0 {
            OAuthProvider::Twitch
        } else {
            OAuthProvider::YouTube
        };
        let Some(client_id) = self.clients[index].clone() else {
            self.sessions[index] = None;
            core.set_status("OAuth: falta Client ID para revisar la sesion; reautoriza.");
            return true;
        };
        let config = provider.config(client_id, "http://127.0.0.1/callback", vec![]);
        let tokens = self.sessions[index]
            .as_ref()
            .expect("due session")
            .tokens
            .clone();
        match self.spawn(provider, AttemptKind::Revalidate, move |cancelled| {
            validate(config, tokens, cancelled)
        }) {
            Ok(()) => core.set_status(format!(
                "OAuth {}: revalidacion en curso; EMITIR bloqueado.",
                provider.name()
            )),
            Err(error) => {
                self.sessions[index] = None;
                core.set_status(error);
            }
        }
        true
    }

    fn poll_with(
        &mut self,
        core: &mut UiCore,
        save: impl FnOnce(OAuthProvider, &OAuthTokens) -> Result<(), AuthError>,
    ) -> bool {
        if !self
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.handle.is_finished())
        {
            return false;
        }
        let attempt = self.attempt.take().expect("finished OAuth attempt");
        let index = provider_index(attempt.provider);
        let result = attempt
            .handle
            .join()
            .unwrap_or_else(|_| Err(AuthError::Io("OAuth worker failed".into())));
        if attempt.cancelled.load(Ordering::Acquire) {
            if attempt.kind != AttemptKind::Login {
                self.sessions[index] = None;
                core.set_status(if attempt.kind == AttemptKind::Renew {
                    "OAuth: renovacion descartada, sin guardar; una rotacion remota puede exigir OAUTH."
                } else if attempt.kind == AttemptKind::Restore {
                    "OAuth: restauracion cancelada; sesion sin verificar, credencial conservada."
                } else {
                    "OAuth: revision cancelada; sesion sin verificar, credencial conservada."
                });
            } else {
                core.set_status("OAuth: intento cancelado; no se guardaron credenciales.");
            }
            return true;
        }
        let now = Instant::now();
        let result = result.and_then(|completed| {
            if attempt.kind != AttemptKind::Revalidate {
                let session = Session::new(completed.tokens, completed.at)?;
                if !session.fresh(now) {
                    return Err(AuthError::InvalidConfig(
                        "OAuth result expired before publication".into(),
                    ));
                }
                if matches!(attempt.kind, AttemptKind::Login | AttemptKind::Renew) {
                    save(attempt.provider, &session.tokens)?;
                }
                self.sessions[index] = Some(session);
            } else {
                let session = self.sessions[index].as_mut().ok_or(AuthError::Cancelled)?;
                session.checked(completed.at, completed.tokens.expires_in)?;
                if !session.fresh(now) {
                    return Err(AuthError::InvalidConfig(
                        "OAuth validation expired before publication".into(),
                    ));
                }
            }
            Ok(())
        });
        match result {
            Ok(()) if attempt.kind == AttemptKind::Renew => core.set_status(format!(
                "OAuth {}: tokens renovados, validados y guardados; EMITIR bloqueado.", attempt.provider.name()
            )),
            Ok(()) if attempt.kind == AttemptKind::Restore => core.set_status(format!(
                "OAuth {}: sesion local restaurada y validada; credencial sin reescribir. EMITIR bloqueado.", attempt.provider.name()
            )),
            Ok(()) if attempt.kind == AttemptKind::Revalidate => core.set_status(format!(
                "OAuth {}: sesion revalidada; EMITIR bloqueado.",
                attempt.provider.name()
            )),
            Ok(()) => core.set_status(format!(
                "OAuth {}: tokens validados y guardados; EMITIR bloqueado.",
                attempt.provider.name()
            )),
            Err(error) => {
                if attempt.kind != AttemptKind::Login {
                    self.sessions[index] = None;
                    core.set_status(format!(
                        "{} {}",
                        if attempt.kind == AttemptKind::Renew {
                            "Renovacion sin verificar; una rotacion remota puede exigir OAUTH."
                        } else {
                            "Sesion sin verificar; reautoriza. Credencial conservada."
                        },
                        public_error(&error)
                    ));
                } else {
                    core.set_status(public_error(&error));
                }
            }
        }
        true
    }
}

impl Drop for NativeOAuth {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn valid_client_character(ch: u8) -> bool {
    ch.is_ascii_alphanumeric() || b"-_.".contains(&ch)
}

fn provider_index(provider: OAuthProvider) -> usize {
    match provider {
        OAuthProvider::Twitch => 0,
        OAuthProvider::YouTube => 1,
        OAuthProvider::TikTok => unreachable!("native OAuth supports only Twitch/YouTube"),
    }
}

fn validate_clients(clients: &[Option<String>; 2]) -> Result<(), String> {
    for value in clients.iter().flatten() {
        if value.is_empty() || value.len() > 256 || !value.bytes().all(valid_client_character) {
            return Err("OAuth: Client ID publico invalido".into());
        }
    }
    Ok(())
}

fn public_error(error: &AuthError) -> &'static str {
    match error {
        AuthError::MissingField("local_credentials") => "OAuth: no hay credenciales locales; selecciona OAUTH para autorizar.",
        AuthError::MissingField("refresh_token") => "OAuth: falta refresh token; selecciona OAUTH para autorizar.",
        AuthError::Cancelled => "OAuth: intento cancelado.",
        AuthError::Tls(_) | AuthError::TlsUnavailable => "OAuth: fallo TLS; no se guardaron credenciales.",
        AuthError::Http(_) => "OAuth: autorizacion o validacion rechazada; no se guardaron credenciales.",
        AuthError::InvalidConfig(_) | AuthError::MissingField(_) | AuthError::Json(_) => "OAuth: configuracion o respuesta invalida; no se guardaron credenciales.",
        AuthError::Random(_) => "OAuth: fallo de aleatoriedad segura; intento abortado.",
        AuthError::Io(_) | AuthError::Unsupported(_) => "OAuth: fallo de navegador, retorno, red o almacen seguro; no se guardaron credenciales.",
    }
}

fn run(
    provider: OAuthProvider,
    client_id: String,
    cancelled: &AtomicBool,
) -> Result<OAuthTokens, AuthError> {
    let receiver = if provider == OAuthProvider::Twitch {
        LoopbackReceiver::bind_port(53682)?
    } else {
        LoopbackReceiver::bind()?
    };
    let scopes = if provider == OAuthProvider::YouTube {
        vec!["https://www.googleapis.com/auth/youtube.readonly".into()]
    } else {
        Vec::new()
    };
    let config = provider.config(client_id, receiver.redirect_uri(), scopes);
    authorize(
        config,
        &receiver,
        cancelled,
        open_browser,
        |config, code, verifier| {
            let client = SystemOAuthClient::new(config.clone(), Duration::from_secs(30))?;
            let started = Instant::now();
            let mut tokens = client.exchange_code(code, verifier)?;
            if let Some(lifetime) = validate_token_identity(config, &tokens)? {
                tokens.expires_in = Some(
                    tokens
                        .expires_in
                        .map_or(lifetime, |previous| previous.min(lifetime)),
                );
            }
            if let Some(seconds) = &mut tokens.expires_in {
                *seconds = seconds.saturating_sub(started.elapsed().as_secs().saturating_add(1));
            }
            Ok(tokens)
        },
    )
}

fn checked_tokens(
    config: ProviderConfig,
    tokens: OAuthTokens,
    cancelled: Arc<AtomicBool>,
) -> Result<OAuthTokens, AuthError> {
    checked_tokens_with(config, tokens, cancelled, validate_token_identity)
}

fn checked_tokens_with(
    config: ProviderConfig,
    mut tokens: OAuthTokens,
    cancelled: Arc<AtomicBool>,
    validate: impl FnOnce(&ProviderConfig, &OAuthTokens) -> Result<Option<u64>, AuthError>,
) -> Result<OAuthTokens, AuthError> {
    if cancelled.load(Ordering::Acquire) {
        return Err(AuthError::Cancelled);
    }
    if tokens.access_token.is_empty() {
        return Err(AuthError::MissingField("access_token"));
    }
    let started = Instant::now();
    let lifetime = validate(&config, &tokens)?;
    tokens.expires_in = lifetime
        .map(|seconds| seconds.saturating_sub(started.elapsed().as_secs().saturating_add(1)));
    if cancelled.load(Ordering::Acquire) {
        return Err(AuthError::Cancelled);
    }
    Ok(tokens)
}

fn validate_token_identity(
    config: &ProviderConfig,
    tokens: &OAuthTokens,
) -> Result<Option<u64>, AuthError> {
    let (url, authorization) = match config.provider {
        OAuthProvider::Twitch => (
            "https://id.twitch.tv/oauth2/validate",
            format!("OAuth {}", tokens.access_token),
        ),
        OAuthProvider::YouTube => (
            "https://www.googleapis.com/youtube/v3/channels?part=id&mine=true",
            format!("Bearer {}", tokens.access_token),
        ),
        OAuthProvider::TikTok => return Err(AuthError::Unsupported("TikTok native login")),
    };
    let response = liucast_auth::http::get_system(
        url,
        &[("Authorization", &authorization)],
        Duration::from_secs(30),
    )?;
    validate_identity(config, response.status, &response.body)
}

fn authorize(
    config: ProviderConfig,
    receiver: &LoopbackReceiver,
    cancelled: &AtomicBool,
    open: impl FnOnce(&str) -> Result<(), AuthError>,
    exchange: impl FnOnce(&ProviderConfig, &str, &str) -> Result<OAuthTokens, AuthError>,
) -> Result<OAuthTokens, AuthError> {
    if cancelled.load(Ordering::Acquire) {
        return Err(AuthError::Cancelled);
    }
    let pkce = liucast_auth::PkcePair::generate()?;
    let state = liucast_auth::generate_state()?;
    let client = SystemOAuthClient::new(config.clone(), Duration::from_secs(30))?;
    let mut url = client.authorization_url(&state, &pkce.challenge)?;
    if config.provider == OAuthProvider::YouTube {
        url.push_str("&access_type=offline");
    }
    open(&url)?;
    let code = receiver.wait_for_code_cancellable(&state, Duration::from_secs(180), cancelled)?;
    let tokens = exchange(&config, &code, &pkce.verifier)?;
    if cancelled.load(Ordering::Acquire) {
        return Err(AuthError::Cancelled);
    }
    Ok(tokens)
}

fn open_browser(url: &str) -> Result<(), AuthError> {
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut command = std::process::Command::new("gio");
        command.args(["open", url]);
        command
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("rundll32.exe");
        command.args(["url.dll,FileProtocolHandler", url]);
        command
    };
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    return Err(AuthError::Unsupported("system browser"));
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        let mut child = command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|_| AuthError::Io("cannot launch system browser".into()))?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child
                .try_wait()
                .map_err(|_| AuthError::Io("browser launcher failed".into()))?
            {
                return if status.success() {
                    Ok(())
                } else {
                    Err(AuthError::Io("browser launcher rejected request".into()))
                };
            }
            if Instant::now() >= deadline {
                child
                    .kill()
                    .map_err(|_| AuthError::Io("cannot stop browser launcher".into()))?;
                child
                    .wait()
                    .map_err(|_| AuthError::Io("cannot reap browser launcher".into()))?;
                return Err(AuthError::Io("browser launcher timed out".into()));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens() -> OAuthTokens {
        OAuthTokens {
            access_token: "fixture-private".into(),
            refresh_token: Some("fixture-refresh".into()),
            token_type: "bearer".into(),
            expires_in: Some(60),
            scope: None,
        }
    }

    #[test]
    fn authorization_uses_real_loopback_pkce_and_keeps_credentials_out_of_ui() {
        use std::io::{Read, Write};
        let receiver = LoopbackReceiver::bind().unwrap();
        let address = receiver
            .redirect_uri()
            .trim_start_matches("http://")
            .trim_end_matches("/callback")
            .to_string();
        let config =
            OAuthProvider::YouTube.config("fixture-client", receiver.redirect_uri(), vec![]);
        let mut browser = None;
        let result = authorize(config, &receiver, &AtomicBool::new(false), |url| {
                assert!(url.contains("code_challenge_method=S256"));
                assert!(url.contains("access_type=offline"));
                assert!(!url.contains("code_verifier"));
                let state = url.split('?').nth(1).unwrap().split('&').find_map(|pair| pair.strip_prefix("state=")).unwrap().to_string();
                browser = Some(std::thread::spawn(move || {
                    let mut stream = std::net::TcpStream::connect(address).unwrap();
                    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                    stream.write_all(format!("GET /callback?state={state}&code=fixture-code HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes()).unwrap();
                    let mut reply = String::new();
                    stream.read_to_string(&mut reply).unwrap();
                    assert!(!reply.contains("fixture-code"));
                }));
                Ok(())
            }, |_, code, verifier| {
                assert_eq!(code, "fixture-code");
                assert_eq!(verifier.len(), 43);
                Ok(tokens())
            }).unwrap();
        browser.unwrap().join().unwrap();
        assert_eq!(result.access_token, "fixture-private");
    }

    #[test]
    fn validation_rejects_wrong_client_expired_tokens_and_missing_channel() {
        let twitch = OAuthProvider::Twitch.config("client", "http://127.0.0.1/callback", vec![]);
        assert_eq!(
            validate_identity(
                &twitch,
                200,
                br#"{"client_id":"client","user_id":"user","expires_in":60}"#
            )
            .unwrap(),
            Some(60)
        );
        for body in [
            br#"{"client_id":"other","user_id":"user","expires_in":60}"#.as_slice(),
            br#"{"client_id":"client","user_id":"user","expires_in":0}"#,
            br#"{"client_id":"client","user_id":"user","expires_in":1.5}"#,
            br#"{"client_id":"client","user_id":"user","expires_in":1e300}"#,
        ] {
            assert!(validate_identity(&twitch, 200, body).is_err());
        }
        let youtube = OAuthProvider::YouTube.config("client", "http://127.0.0.1/callback", vec![]);
        assert!(validate_identity(&youtube, 200, br#"{"items":[{"id":"channel"}]}"#).is_ok());
        assert!(validate_identity(&youtube, 200, br#"{"items":[]}"#).is_err());
        assert!(validate_identity(&youtube, 401, b"fixture-private").is_err());
    }

    fn finish(
        oauth: &mut NativeOAuth,
        core: &mut UiCore,
        save: impl FnOnce(OAuthProvider, &OAuthTokens) -> Result<(), AuthError>,
    ) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !oauth.attempt.as_ref().unwrap().handle.is_finished() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(oauth.poll_with(core, save));
        assert!(!oauth.view().busy);
    }

    #[test]
    fn cancelled_attempt_is_bounded_and_cannot_publish_stale_tokens() {
        let mut oauth = NativeOAuth::new(Some("client".into()), None).unwrap();
        let mut core = UiCore::default();
        let program = core.snapshot().workspace.program_graph;
        oauth
            .spawn(OAuthProvider::Twitch, AttemptKind::Login, |flag| {
                while !flag.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(tokens())
            })
            .unwrap();
        assert!(oauth.view().busy);
        assert!(oauth
            .spawn(OAuthProvider::YouTube, AttemptKind::Login, |_| Ok(tokens()))
            .is_err());
        assert!(oauth.action(&mut core, &mut [0; 8], 62).is_err());
        assert!(!oauth.editing());
        oauth.cancel();
        finish(&mut oauth, &mut core, |_, _| {
            panic!("cancelled tokens must not reach store")
        });
        assert!(core.snapshot().status.contains("cancelado"));
        assert_eq!(core.snapshot().workspace.program_graph, program);
    }

    #[test]
    fn completed_attempt_saves_once_and_failures_do_not_claim_login() {
        let mut oauth = NativeOAuth::new(None, Some("client".into())).unwrap();
        let mut core = UiCore::default();
        let memory = liucast_secrets::MemorySecretStore::default();
        oauth
            .spawn(OAuthProvider::YouTube, AttemptKind::Login, |_| Ok(tokens()))
            .unwrap();
        finish(&mut oauth, &mut core, |provider, tokens| {
            liucast_auth::OAuthTokenStore::new(&memory, provider).save(tokens)
        });
        assert!(core.snapshot().status.contains("validados y guardados"));
        assert!(
            !format!("{:?}", liucast_ui::UiSnapshot::from_core(&core)).contains("fixture-private")
        );
        oauth
            .spawn(OAuthProvider::YouTube, AttemptKind::Login, |_| {
                Err(AuthError::Http("fixture-private".into()))
            })
            .unwrap();
        finish(&mut oauth, &mut core, |_, _| {
            panic!("failed attempt must not save")
        });
        assert!(core.snapshot().status.contains("rechazada"));
        assert!(!core.snapshot().status.contains("fixture-private"));
        oauth
            .spawn(OAuthProvider::YouTube, AttemptKind::Login, |_| Ok(tokens()))
            .unwrap();
        finish(&mut oauth, &mut core, |_, _| {
            Err(AuthError::Io("fixture-private".into()))
        });
        assert!(!core.snapshot().status.contains("validados y guardados"));
    }

    #[test]
    fn periodic_validation_is_single_worker_never_saves_and_preserves_program() {
        let mut oauth = due_oauth();
        let mut core = UiCore::default();
        let program = core.snapshot().workspace.program_graph;
        let mut state = [0; 8];
        oauth.action(&mut core, &mut state, 62).unwrap();
        assert!(
            oauth.schedule_with(&mut core, Instant::now(), |config, tokens, _| {
                assert_eq!(config.client_id, "client");
                assert_eq!(tokens.access_token, "fixture-private");
                validate_identity(&config, 200, br#"{"items":[{"id":"channel"}]}"#)?;
                Ok(tokens)
            })
        );
        assert!(
            !oauth.schedule_with(&mut core, Instant::now(), |_, _, _| panic!(
                "one worker only"
            ))
        );
        assert!(oauth.action(&mut core, &mut state, 208).is_err());
        finish(&mut oauth, &mut core, |_, _| {
            panic!("revalidation must not save credentials")
        });
        assert!(oauth.view().youtube_validated);
        assert!(core.snapshot().status.contains("revalidada"));
        assert_eq!(core.snapshot().workspace.program_graph, program);
        assert!(!format!("{:?}", oauth.view()).contains("fixture-private"));
        assert!(oauth.editing());
    }

    #[test]
    fn failed_cancelled_and_expired_sessions_stop_without_deleting_credentials() {
        let mut oauth = due_oauth();
        let mut core = UiCore::default();
        let memory = liucast_secrets::MemorySecretStore::default();
        let store = liucast_auth::OAuthTokenStore::new(&memory, OAuthProvider::YouTube);
        store.save(&tokens()).unwrap();
        assert!(
            oauth.schedule_with(&mut core, Instant::now(), |_, _, _| Err(AuthError::Http(
                "fixture-private".into()
            )))
        );
        finish(&mut oauth, &mut core, |_, _| {
            panic!("failed validation must not save")
        });
        assert!(!oauth.view().youtube_validated);
        assert!(core.snapshot().status.contains("sin verificar"));
        assert!(!core.snapshot().status.contains("fixture-private"));
        assert!(!oauth.schedule_with(&mut core, Instant::now(), |_, _, _| panic!("no retry loop")));
        oauth = due_oauth();
        assert!(
            oauth.schedule_with(&mut core, Instant::now(), |_, tokens, flag| {
                while !flag.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(tokens)
            })
        );
        oauth.cancel();
        assert!(!oauth.view().youtube_validated);
        finish(&mut oauth, &mut core, |_, _| {
            panic!("cancelled validation must not save")
        });
        assert!(oauth.sessions[1].is_none());
        oauth.sessions[1] =
            Some(Session::new(tokens(), Instant::now() - Duration::from_secs(61)).unwrap());
        assert!(
            oauth.schedule_with(&mut core, Instant::now(), |_, _, _| panic!(
                "expired token must not use network"
            ))
        );
        assert!(oauth.attempt.is_none() && oauth.sessions[1].is_none());
        assert!(core.snapshot().status.contains("caducada"));
        assert_eq!(
            store.load().unwrap().unwrap().access_token,
            "fixture-private"
        );
    }

    #[test]
    fn changed_client_and_late_login_result_cannot_revive_an_old_session() {
        let mut oauth = NativeOAuth::new(Some("client".into()), Some("client".into())).unwrap();
        oauth.sessions[0] = Some(Session::new(tokens(), Instant::now()).unwrap());
        oauth.sessions[1] = Some(Session::new(tokens(), Instant::now()).unwrap());
        let mut core = UiCore::default();
        let mut state = [0; 8];
        oauth.action(&mut core, &mut state, 62).unwrap();
        oauth.action(&mut core, &mut state, 209).unwrap();
        oauth.character('x').unwrap();
        oauth.action(&mut core, &mut state, 208).unwrap();
        assert!(!oauth.view().twitch_validated && oauth.view().youtube_validated);
        oauth.attempt = Some(Attempt {
            provider: OAuthProvider::Twitch,
            kind: AttemptKind::Login,
            cancelled: Arc::new(AtomicBool::new(false)),
            handle: std::thread::spawn(|| {
                Ok(Completed {
                    tokens: tokens(),
                    at: Instant::now() - Duration::from_secs(61),
                })
            }),
        });
        finish(&mut oauth, &mut core, |_, _| {
            panic!("expired result must not reach store")
        });
        assert!(!oauth.view().twitch_validated);
        assert!(!core.snapshot().status.contains("validados y guardados"));
    }

    #[test]
    fn removal_requires_confirmation_and_cancel_never_touches_credentials() {
        let mut oauth = NativeOAuth::new(None, None).unwrap();
        let mut core = UiCore::default();
        let program = core.snapshot().workspace.program_graph;
        let mut state = [0; 8];
        for action in [221, 222] {
            oauth
                .action_with(&mut core, &mut state, action, |_| {
                    panic!("opening must not delete")
                })
                .unwrap();
            assert_eq!(state[4], 8);
            assert!(oauth.modal_open() && !oauth.editing() && !oauth.busy());
            assert!(oauth.blocks_event(&liucast_ui::UiEvent::InspectorChar('x')));
            assert!(oauth.blocks_event(&liucast_ui::UiEvent::SelectNode(1)));
            assert!(!oauth.blocks_event(&liucast_ui::UiEvent::Quit));
            assert_eq!(oauth.view().forget_youtube, action == 222);
            assert!(oauth
                .action_with(&mut core, &mut state, 22, |_| panic!(
                    "other controls must not delete"
                ))
                .is_err());
            oauth
                .action_with(&mut core, &mut state, 24, |_| {
                    panic!("cancel must not delete")
                })
                .unwrap();
            assert!(!oauth.modal_open() && oauth.removal.is_none());
            assert!(!oauth.blocks_event(&liucast_ui::UiEvent::SelectNode(1)));
            assert!(oauth
                .action_with(&mut core, &mut state, 223, |_| panic!(
                    "unconfirmed action must not delete"
                ))
                .is_err());
        }
        assert!(oauth
            .start_removal(OAuthProvider::TikTok, |_| panic!(
                "unsupported provider must not delete"
            ))
            .is_err());
        oauth
            .action_with(&mut core, &mut state, 221, |_| {
                panic!("opening must not delete")
            })
            .unwrap();
        oauth
            .spawn(OAuthProvider::Twitch, AttemptKind::Revalidate, |_| {
                Err(AuthError::Cancelled)
            })
            .unwrap();
        assert!(oauth
            .action_with(&mut core, &mut state, 223, |_| panic!(
                "busy confirmation must not delete"
            ))
            .is_err());
        assert_eq!(state[4], 8);
        oauth.cancel();
        oauth
            .action_with(&mut core, &mut state, 24, |_| {
                panic!("cancel must not delete")
            })
            .unwrap();
        finish(&mut oauth, &mut core, |_, _| {
            panic!("revalidation must not save")
        });
        assert_eq!(core.snapshot().workspace.program_graph, program);
    }

    #[test]
    fn confirmed_removal_is_single_worker_irreversible_and_provider_scoped() {
        use liucast_secrets::{MemorySecretStore, SecretKey, SecretStore};
        let memory = Arc::new(MemorySecretStore::default());
        for provider in [OAuthProvider::Twitch, OAuthProvider::YouTube] {
            liucast_auth::OAuthTokenStore::new(memory.as_ref(), provider)
                .save(&tokens())
                .unwrap();
        }
        for key in [
            SecretKey::YouTubeOAuthAccessToken,
            SecretKey::YouTubeOAuthRefreshToken,
            SecretKey::YouTubeStreamKey,
            SecretKey::TwitchStreamKey,
        ] {
            memory.set(key, "fixture-only").unwrap();
        }
        let mut oauth = NativeOAuth::new(None, None).unwrap();
        oauth.sessions[0] = Some(Session::new(tokens(), Instant::now()).unwrap());
        oauth.sessions[1] = Some(Session::new(tokens(), Instant::now()).unwrap());
        let mut core = UiCore::default();
        let program = core.snapshot().workspace.program_graph;
        let preview = core.snapshot().graph;
        let mut state = [0; 8];
        oauth
            .action_with(&mut core, &mut state, 222, |_| {
                panic!("opening must not delete")
            })
            .unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker_memory = Arc::clone(&memory);
        oauth
            .action_with(&mut core, &mut state, 223, move |provider| {
                started_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                liucast_auth::OAuthTokenStore::new(worker_memory.as_ref(), provider).clear()
            })
            .unwrap();
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            oauth.view().busy && oauth.view().twitch_validated && !oauth.view().youtube_validated
        );
        oauth
            .action_with(&mut core, &mut state, 20, |_| {
                panic!("opening accounts must not delete")
            })
            .unwrap();
        assert!(core.snapshot().status.contains("Esc no cancela"));
        assert!(oauth
            .action_with(&mut core, &mut state, 221, |_| panic!("duplicate job"))
            .is_err());
        assert!(oauth
            .action_with(&mut core, &mut state, 223, |_| panic!(
                "duplicate confirmation must not delete"
            ))
            .is_err());
        assert!(oauth
            .spawn(OAuthProvider::Twitch, AttemptKind::Login, |_| panic!(
                "one worker only"
            ))
            .is_err());
        assert!(
            !oauth.schedule_with(&mut core, Instant::now(), |_, _, _| panic!(
                "one worker only"
            ))
        );
        oauth.cancel();
        assert!(oauth.removal.is_some());
        release_tx.send(()).unwrap();
        finish_removal(&mut oauth, &mut core);
        for key in [
            SecretKey::YouTubeOAuthSession,
            SecretKey::YouTubeOAuthAccessToken,
            SecretKey::YouTubeOAuthRefreshToken,
        ] {
            assert!(memory.get(key).unwrap().is_none());
        }
        assert!(memory.get(SecretKey::TwitchOAuthSession).unwrap().is_some());
        for key in [SecretKey::YouTubeStreamKey, SecretKey::TwitchStreamKey] {
            assert_eq!(memory.get(key).unwrap().as_deref(), Some("fixture-only"));
        }
        assert!(core.snapshot().status.contains("NO revocada"));
        assert!(!oauth.busy() && oauth.view().twitch_validated);
        assert_eq!(core.snapshot().workspace.program_graph, program);
        assert_eq!(core.snapshot().graph, preview);
        oauth
            .action_with(&mut core, &mut state, 222, |_| {
                panic!("opening must not delete")
            })
            .unwrap();
        oauth
            .action_with(&mut core, &mut state, 223, move |provider| {
                liucast_auth::OAuthTokenStore::new(memory.as_ref(), provider).clear()
            })
            .unwrap();
        finish_removal(&mut oauth, &mut core);
        assert!(core.snapshot().status.contains("eliminadas o no presentes"));
    }

    #[test]
    fn partial_removal_reports_failure_without_secrets_and_can_be_retried() {
        use liucast_secrets::{MemorySecretStore, SecretError, SecretKey, SecretStore};
        struct Fault(Arc<MemorySecretStore>);
        impl SecretStore for Fault {
            fn get(&self, key: SecretKey) -> Result<Option<String>, SecretError> {
                self.0.get(key)
            }
            fn set(&self, key: SecretKey, value: &str) -> Result<(), SecretError> {
                self.0.set(key, value)
            }
            fn delete(&self, key: SecretKey) -> Result<(), SecretError> {
                if key == SecretKey::YouTubeOAuthAccessToken {
                    Err(SecretError::Backend("fixture-private".into()))
                } else {
                    self.0.delete(key)
                }
            }
        }
        let memory = Arc::new(MemorySecretStore::default());
        liucast_auth::OAuthTokenStore::new(memory.as_ref(), OAuthProvider::YouTube)
            .save(&tokens())
            .unwrap();
        memory
            .set(SecretKey::YouTubeOAuthAccessToken, "fixture-only")
            .unwrap();
        memory
            .set(SecretKey::YouTubeOAuthRefreshToken, "fixture-only")
            .unwrap();
        let mut oauth = NativeOAuth::new(None, None).unwrap();
        oauth.sessions[1] = Some(Session::new(tokens(), Instant::now()).unwrap());
        let mut core = UiCore::default();
        let mut state = [0; 8];
        oauth
            .action_with(&mut core, &mut state, 222, |_| {
                panic!("opening must not delete")
            })
            .unwrap();
        let faulty = Arc::clone(&memory);
        oauth
            .action_with(&mut core, &mut state, 223, move |provider| {
                liucast_auth::OAuthTokenStore::new(Fault(faulty), provider).clear()
            })
            .unwrap();
        finish_removal(&mut oauth, &mut core);
        assert!(memory
            .get(SecretKey::YouTubeOAuthSession)
            .unwrap()
            .is_none());
        assert!(memory
            .get(SecretKey::YouTubeOAuthAccessToken)
            .unwrap()
            .is_some());
        assert!(memory
            .get(SecretKey::YouTubeOAuthRefreshToken)
            .unwrap()
            .is_some());
        assert!(!oauth.view().youtube_validated);
        assert!(core.snapshot().status.contains("incompleto"));
        assert!(!core.snapshot().status.contains("fixture-private"));
        oauth
            .action_with(&mut core, &mut state, 222, |_| {
                panic!("opening must not delete")
            })
            .unwrap();
        oauth
            .action_with(&mut core, &mut state, 223, move |provider| {
                liucast_auth::OAuthTokenStore::new(memory.as_ref(), provider).clear()
            })
            .unwrap();
        finish_removal(&mut oauth, &mut core);
        assert!(core.snapshot().status.contains("eliminadas o no presentes"));
    }

    fn finish_removal(oauth: &mut NativeOAuth, core: &mut UiCore) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !oauth.removal.as_ref().unwrap().handle.is_finished() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(oauth.poll(core));
    }

    #[test]
    fn restoration_validates_joint_and_legacy_credentials_without_writes() {
        use liucast_secrets::{MemorySecretStore, SecretKey, SecretStore};
        for (action, provider, access, refresh) in [
            (
                230,
                OAuthProvider::Twitch,
                SecretKey::TwitchOAuthAccessToken,
                SecretKey::TwitchOAuthRefreshToken,
            ),
            (
                231,
                OAuthProvider::YouTube,
                SecretKey::YouTubeOAuthAccessToken,
                SecretKey::YouTubeOAuthRefreshToken,
            ),
        ] {
            for legacy in [false, true] {
                let memory = Arc::new(MemorySecretStore::default());
                let store = liucast_auth::OAuthTokenStore::new(memory.as_ref(), provider);
                if legacy {
                    memory.set(access, "fixture-private").unwrap();
                    memory.set(refresh, "fixture-refresh").unwrap();
                } else {
                    store.save(&tokens()).unwrap();
                }
                memory
                    .set(SecretKey::GenericStreamKey, "fixture-stream")
                    .unwrap();
                let mut oauth =
                    NativeOAuth::new(Some("client".into()), Some("client".into())).unwrap();
                let index = (action - 230) as usize;
                oauth.sessions[1 - index] = Some(Session::new(tokens(), Instant::now()).unwrap());
                let mut core = UiCore::default();
                let program = core.snapshot().workspace.program_graph;
                let preview = core.snapshot().graph;
                let worker_memory = Arc::clone(&memory);
                let mut state = [0; 8];
                oauth.stored_with(&mut core, &mut state, action, move |requested| {
                    assert_eq!(requested, provider);
                    liucast_auth::OAuthTokenStore::new(worker_memory.as_ref(), requested).load()
                }, |config, tokens, flag| {
                    assert!(tokens.expires_in.is_none());
                    checked_tokens_with(config, tokens, flag, |config, _| validate_identity(config, 200,
                        if config.provider == OAuthProvider::Twitch {
                            br#"{"client_id":"client","user_id":"fixture-user","expires_in":60}"#
                        } else { br#"{"items":[{"id":"fixture-channel"}]}"# }))
                }).unwrap();
                assert_eq!(state[4], 1);
                assert!(oauth.view().busy);
                finish(&mut oauth, &mut core, |_, _| {
                    panic!("restoration must not write")
                });
                assert!(oauth.view().twitch_validated && oauth.view().youtube_validated);
                assert!(core.snapshot().status.contains("restaurada y validada"));
                assert!(!core.snapshot().status.contains("fixture"));
                assert!(!format!("{:?}", oauth.view()).contains("fixture-private"));
                assert_eq!(
                    store.load().unwrap().unwrap().refresh_token.as_deref(),
                    Some("fixture-refresh")
                );
                assert_eq!(
                    memory.get(SecretKey::GenericStreamKey).unwrap().as_deref(),
                    Some("fixture-stream")
                );
                assert_eq!(core.snapshot().workspace.program_graph, program);
                assert_eq!(core.snapshot().graph, preview);
                if provider == OAuthProvider::YouTube {
                    assert!(oauth.sessions[index]
                        .as_ref()
                        .unwrap()
                        .tokens
                        .expires_in
                        .is_none());
                } else {
                    assert!(oauth.sessions[index]
                        .as_ref()
                        .unwrap()
                        .tokens
                        .expires_in
                        .is_some_and(|ttl| ttl > 0 && ttl < 60));
                }
            }
        }
    }

    #[test]
    fn restoration_reports_missing_rejected_and_empty_tokens_without_retry() {
        let mut core = UiCore::default();
        let mut state = [0; 8];
        let mut oauth = NativeOAuth::new(None, None).unwrap();
        assert!(oauth
            .stored_with(
                &mut core,
                &mut state,
                230,
                |_| panic!("unconfigured must not read"),
                |_, _, _| panic!("unconfigured must not validate")
            )
            .is_err());
        oauth = NativeOAuth::new(Some("client".into()), None).unwrap();
        for failure in [false, true] {
            oauth
                .stored_with(
                    &mut core,
                    &mut state,
                    230,
                    move |_| {
                        if failure {
                            Err(AuthError::Io("fixture-private".into()))
                        } else {
                            Ok(None)
                        }
                    },
                    |_, _, _| panic!("missing/read failure must not validate"),
                )
                .unwrap();
            finish(&mut oauth, &mut core, |_, _| {
                panic!("restoration must not write")
            });
            assert!(!oauth.view().twitch_validated);
            assert!(!core.snapshot().status.contains("fixture-private"));
            if !failure {
                assert!(core
                    .snapshot()
                    .status
                    .contains("no hay credenciales locales"));
            }
            assert!(
                !oauth.schedule_with(&mut core, Instant::now(), |_, _, _| panic!("no retry loop"))
            );
        }
        for empty in [false, true] {
            oauth.sessions[0] = Some(Session::new(tokens(), Instant::now()).unwrap());
            oauth
                .stored_with(
                    &mut core,
                    &mut state,
                    230,
                    move |_| {
                        let mut token = tokens();
                        if empty {
                            token.access_token.clear();
                        }
                        Ok(Some(token))
                    },
                    move |config, tokens, flag| {
                        checked_tokens_with(config, tokens, flag, |config, _| {
                            assert!(!empty, "empty access token must not reach HTTP");
                            validate_identity(config, 401, b"fixture-private")
                        })
                    },
                )
                .unwrap();
            finish(&mut oauth, &mut core, |_, _| {
                panic!("rejected tokens must not write")
            });
            assert!(!oauth.view().twitch_validated);
            assert!(!core.snapshot().status.contains("restaurada y validada"));
            assert!(!core.snapshot().status.contains("fixture-private"));
        }
    }

    #[test]
    fn restoration_is_single_worker_cancellable_and_rejects_late_publication() {
        let mut oauth = NativeOAuth::new(Some("client".into()), Some("client".into())).unwrap();
        let mut core = UiCore::default();
        let mut state = [0; 8];
        oauth.action(&mut core, &mut state, 62).unwrap();
        assert!(oauth
            .stored_with(
                &mut core,
                &mut state,
                230,
                |_| panic!("modal must not read"),
                |_, _, _| panic!("modal must not validate")
            )
            .is_err());
        oauth.action(&mut core, &mut state, 24).unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        oauth
            .stored_with(
                &mut core,
                &mut state,
                230,
                move |_| {
                    started_tx.send(()).unwrap();
                    release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                    Ok(Some(tokens()))
                },
                |_, _, _| panic!("cancelled read must not reach HTTP"),
            )
            .unwrap();
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(oauth
            .stored_with(
                &mut core,
                &mut state,
                231,
                |_| panic!("one worker only"),
                |_, _, _| panic!("one worker only")
            )
            .is_err());
        assert!(oauth
            .start_removal(OAuthProvider::Twitch, |_| panic!("one worker only"))
            .is_err());
        assert!(oauth
            .spawn(OAuthProvider::YouTube, AttemptKind::Login, |_| panic!(
                "one worker only"
            ))
            .is_err());
        oauth.cancel();
        release_tx.send(()).unwrap();
        finish(&mut oauth, &mut core, |_, _| {
            panic!("cancel must not write")
        });
        assert!(core.snapshot().status.contains("restauracion cancelada"));
        assert!(!oauth.view().twitch_validated);
        oauth.attempt = Some(Attempt {
            provider: OAuthProvider::YouTube,
            kind: AttemptKind::Restore,
            cancelled: Arc::new(AtomicBool::new(false)),
            handle: std::thread::spawn(|| {
                let mut tokens = tokens();
                tokens.expires_in = None;
                Ok(Completed {
                    tokens,
                    at: Instant::now() - Duration::from_secs(3001),
                })
            }),
        });
        finish(&mut oauth, &mut core, |_, _| {
            panic!("late restoration must not write")
        });
        assert!(!oauth.view().youtube_validated);
        assert!(!core.snapshot().status.contains("restaurada y validada"));
    }

    #[test]
    fn renewal_validates_and_saves_one_rotated_credential_without_changing_studio() {
        use liucast_secrets::{MemorySecretStore, SecretKey, SecretStore};
        for (action, provider) in [(240, OAuthProvider::Twitch), (241, OAuthProvider::YouTube)] {
            for legacy in [false, true] {
                let memory = Arc::new(MemorySecretStore::default());
                let store = liucast_auth::OAuthTokenStore::new(memory.as_ref(), provider);
                if legacy {
                    let (access, refresh) = if provider == OAuthProvider::Twitch {
                        (
                            SecretKey::TwitchOAuthAccessToken,
                            SecretKey::TwitchOAuthRefreshToken,
                        )
                    } else {
                        (
                            SecretKey::YouTubeOAuthAccessToken,
                            SecretKey::YouTubeOAuthRefreshToken,
                        )
                    };
                    memory.set(access, "fixture-private").unwrap();
                    memory.set(refresh, "fixture-refresh").unwrap();
                } else {
                    store.save(&tokens()).unwrap();
                }
                memory
                    .set(SecretKey::GenericStreamKey, "fixture-stream")
                    .unwrap();
                let other = if provider == OAuthProvider::Twitch {
                    OAuthProvider::YouTube
                } else {
                    OAuthProvider::Twitch
                };
                liucast_auth::OAuthTokenStore::new(memory.as_ref(), other)
                    .save(&tokens())
                    .unwrap();
                let mut oauth =
                    NativeOAuth::new(Some("client".into()), Some("client".into())).unwrap();
                let index = provider_index(provider);
                oauth.sessions[1 - index] = Some(Session::new(tokens(), Instant::now()).unwrap());
                let mut core = UiCore::default();
                let preview = core.snapshot().graph;
                let program = core.snapshot().workspace.program_graph;
                let worker_memory = Arc::clone(&memory);
                oauth.stored_with(&mut core, &mut [0; 8], action, move |requested| {
                    assert_eq!(requested, provider);
                    liucast_auth::OAuthTokenStore::new(worker_memory.as_ref(), requested).load()
                }, |config, previous, flag| {
                    crate::oauth_renewal::renew_with(config, previous, flag, |_, refresh| {
                        assert_eq!(refresh, "fixture-refresh");
                        let mut renewed = tokens();
                        renewed.access_token = "fixture-renewed".into();
                        renewed.refresh_token = Some("fixture-rotated".into());
                        renewed.expires_in = Some(120);
                        Ok(renewed)
                    }, |config, tokens, flag| checked_tokens_with(config, tokens, flag, |config, tokens| {
                        assert_eq!(tokens.access_token, "fixture-renewed");
                        validate_identity(config, 200, if config.provider == OAuthProvider::Twitch {
                            br#"{"client_id":"client","user_id":"fixture-user","expires_in":60}"#
                        } else { br#"{"items":[{"id":"fixture-channel"}]}"# })
                    }))
                }).unwrap();
                finish(&mut oauth, &mut core, |requested, tokens| {
                    assert_eq!(requested, provider);
                    store.save(tokens)
                });
                let renewed = store.load().unwrap().unwrap();
                assert_eq!(renewed.access_token, "fixture-renewed");
                assert_eq!(renewed.refresh_token.as_deref(), Some("fixture-rotated"));
                assert!(oauth.view().twitch_validated && oauth.view().youtube_validated);
                assert!(oauth.sessions[index]
                    .as_ref()
                    .unwrap()
                    .tokens
                    .expires_in
                    .is_some_and(|ttl| ttl > 0 && ttl <= 119));
                assert!(core
                    .snapshot()
                    .status
                    .contains("renovados, validados y guardados"));
                assert!(!core.snapshot().status.contains("fixture"));
                assert!(!format!("{:?}", oauth.view()).contains("fixture"));
                assert_eq!(
                    liucast_auth::OAuthTokenStore::new(memory.as_ref(), other)
                        .load()
                        .unwrap()
                        .unwrap()
                        .access_token,
                    "fixture-private"
                );
                assert_eq!(
                    memory.get(SecretKey::GenericStreamKey).unwrap().as_deref(),
                    Some("fixture-stream")
                );
                assert_eq!(core.snapshot().graph, preview);
                assert_eq!(core.snapshot().workspace.program_graph, program);
            }
        }
    }

    #[test]
    fn renewal_failures_cancellation_and_late_results_preserve_local_credentials() {
        use liucast_secrets::MemorySecretStore;
        for failure in 0..5 {
            let memory = Arc::new(MemorySecretStore::default());
            let store = liucast_auth::OAuthTokenStore::new(memory.as_ref(), OAuthProvider::Twitch);
            let mut original = tokens();
            if failure == 4 {
                original.refresh_token = None;
            }
            store.save(&original).unwrap();
            let mut oauth = NativeOAuth::new(Some("client".into()), None).unwrap();
            let mut core = UiCore::default();
            let worker_memory = Arc::clone(&memory);
            oauth
                .stored_with(
                    &mut core,
                    &mut [0; 8],
                    240,
                    move |provider| {
                        liucast_auth::OAuthTokenStore::new(worker_memory.as_ref(), provider).load()
                    },
                    move |config, previous, flag| {
                        crate::oauth_renewal::renew_with(
                            config,
                            previous,
                            flag,
                            |_, _| {
                                let mut renewed = tokens();
                                renewed.access_token = "fixture-renewed".into();
                                Ok(renewed)
                            },
                            |config, tokens, flag| {
                                checked_tokens_with(config, tokens, flag, |_, _| {
                                    if failure == 0 {
                                        Err(AuthError::Http("fixture-private-rejection".into()))
                                    } else {
                                        Ok(Some(60))
                                    }
                                })
                            },
                        )
                    },
                )
                .unwrap();
            assert!(oauth
                .stored_with(
                    &mut core,
                    &mut [0; 8],
                    241,
                    |_| panic!("one worker"),
                    |_, _, _| panic!("one worker")
                )
                .is_err());
            assert!(oauth
                .start_removal(OAuthProvider::Twitch, |_| panic!("one worker"))
                .is_err());
            if failure == 2 {
                oauth.cancel();
            }
            if failure == 3 {
                let deadline = Instant::now() + Duration::from_secs(2);
                while !oauth.attempt.as_ref().unwrap().handle.is_finished() {
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
                oauth
                    .attempt
                    .take()
                    .unwrap()
                    .handle
                    .join()
                    .unwrap()
                    .unwrap();
                oauth.attempt = Some(Attempt {
                    provider: OAuthProvider::Twitch,
                    kind: AttemptKind::Renew,
                    cancelled: Arc::new(AtomicBool::new(false)),
                    handle: std::thread::spawn(|| {
                        Ok(Completed {
                            tokens: tokens(),
                            at: Instant::now() - Duration::from_secs(3001),
                        })
                    }),
                });
            }
            finish(&mut oauth, &mut core, |_, _| {
                assert_eq!(failure, 1, "only validated renewal reaches save");
                Err(AuthError::Io("fixture-private-save-error".into()))
            });
            assert!(!oauth.view().twitch_validated);
            assert_eq!(
                store.load().unwrap().unwrap().access_token,
                "fixture-private"
            );
            assert_eq!(
                store.load().unwrap().unwrap().refresh_token,
                original.refresh_token
            );
            assert!(!core.snapshot().status.contains("fixture-private"));
            assert!(!core
                .snapshot()
                .status
                .contains("renovados, validados y guardados"));
            if failure == 4 {
                assert!(core.snapshot().status.contains("falta refresh token"));
            }
        }
    }

    fn due_oauth() -> NativeOAuth {
        let mut oauth = NativeOAuth::new(None, Some("client".into())).unwrap();
        let mut tokens = tokens();
        tokens.expires_in = Some(3600);
        oauth.sessions[1] =
            Some(Session::new(tokens, Instant::now() - Duration::from_secs(3001)).unwrap());
        oauth
    }

    #[test]
    fn public_config_applies_both_fields_without_login_and_cancel_preserves_clients() {
        let mut oauth = NativeOAuth::new(Some("old-client".into()), None).unwrap();
        let mut core = UiCore::default();
        let program = core.snapshot().workspace.program_graph;
        let mut state = [0; 8];
        oauth.action(&mut core, &mut state, 62).unwrap();
        assert!(!oauth.blocks_event(&liucast_ui::UiEvent::InspectorChar('x')));
        assert!(oauth.blocks_event(&liucast_ui::UiEvent::SelectNode(1)));
        assert_eq!(state[4], 7);
        oauth.action(&mut core, &mut state, 209).unwrap();
        for ch in "new-client".chars() {
            oauth.character(ch).unwrap();
        }
        oauth.action(&mut core, &mut state, 210).unwrap();
        for ch in "google.apps.googleusercontent.com".chars() {
            oauth.character(ch).unwrap();
        }
        oauth.backspace().unwrap();
        oauth.character('m').unwrap();
        assert!(!oauth.view().youtube_ready);
        assert!(oauth.action(&mut core, &mut state, 22).is_err());
        oauth.action(&mut core, &mut state, 208).unwrap();
        assert_eq!(state[4], 1);
        assert!(oauth.view().twitch_ready && oauth.view().youtube_ready);
        assert!(!oauth.editing() && oauth.attempt.is_none());
        assert_eq!(oauth.clients[0].as_deref(), Some("new-client"));
        assert_eq!(core.snapshot().workspace.program_graph, program);
        oauth.action(&mut core, &mut state, 62).unwrap();
        oauth.action(&mut core, &mut state, 209).unwrap();
        oauth.action(&mut core, &mut state, 24).unwrap();
        assert_eq!(oauth.clients[0].as_deref(), Some("new-client"));
        assert_eq!(state[4], 1);
        assert!(oauth.attempt.is_none());
    }

    #[test]
    fn config_input_is_bounded_and_invalid_second_field_cannot_partially_apply() {
        let mut oauth = NativeOAuth::new(Some("old-client".into()), None).unwrap();
        let mut core = UiCore::default();
        let mut state = [0; 8];
        oauth.action(&mut core, &mut state, 62).unwrap();
        oauth.action(&mut core, &mut state, 209).unwrap();
        for _ in 0..256 {
            oauth.character('a').unwrap();
        }
        for ch in ['a', ' ', '\n', '\0', '\u{e9}'] {
            assert!(oauth.character(ch).is_err());
        }
        assert_eq!(
            oauth.configuration.as_ref().unwrap().client_ids[0].len(),
            256
        );
        oauth.configuration.as_mut().unwrap().client_ids[1] = "invalid client".into();
        assert!(oauth.action(&mut core, &mut state, 208).is_err());
        assert_eq!(oauth.clients[0].as_deref(), Some("old-client"));
        assert!(!oauth.view().youtube_ready && oauth.editing());
        oauth.action(&mut core, &mut state, 207).unwrap();
        oauth.action(&mut core, &mut state, 209).unwrap();
        oauth.action(&mut core, &mut state, 206).unwrap();
        oauth.backspace().unwrap();
        oauth.action(&mut core, &mut state, 208).unwrap();
        assert_eq!(oauth.clients[0].as_ref().unwrap().len(), 255);
        assert!(!oauth.view().youtube_ready && !oauth.view().busy);
    }

    #[test]
    fn unconfigured_provider_and_invalid_public_id_fail_without_workers() {
        assert!(NativeOAuth::new(Some("not a client id".into()), None).is_err());
        let mut oauth = NativeOAuth::new(None, None).unwrap();
        let mut state = [0; 8];
        let mut core = UiCore::default();
        assert!(oauth.action(&mut core, &mut state, 20).unwrap());
        assert_eq!(state[4], 1);
        assert!(oauth.action(&mut core, &mut state, 60).is_err());
        assert!(oauth.attempt.is_none());
    }
}
