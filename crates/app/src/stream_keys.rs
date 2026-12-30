//! Private manual input; only target, length and worker state reach the UI.
use liucast_secrets::{SecretError, SecretKey, SecretStore, SystemSecretStore};
use liucast_ui::{StreamKeyTarget, StreamKeyView, UiEvent};
use liucast_ui_core::UiCore;
use std::thread::JoinHandle;

const MAX_KEY_BYTES: usize = 4096;

struct Entry {
    target: StreamKeyTarget,
    value: String,
}

#[derive(Default)]
pub(super) struct NativeStreamKeys {
    entry: Option<Entry>,
    worker: Option<JoinHandle<Result<(), SecretError>>>,
    input_pending: bool,
}

impl NativeStreamKeys {
    pub(super) fn view(&self) -> Option<StreamKeyView> {
        self.entry.as_ref().map(|entry| StreamKeyView {
            target: entry.target,
            characters: entry.value.len(),
            busy: self.worker.is_some(),
        })
    }

    pub(super) fn modal_open(&self) -> bool {
        self.entry.is_some()
    }
    pub(super) fn owns_input(&self) -> bool {
        self.modal_open() || self.input_pending
    }
    pub(super) fn mark_requested(&mut self) {
        self.input_pending = true;
    }
    pub(super) fn end_input_batch(&mut self) {
        self.input_pending = false;
    }
    pub(super) fn blocks_event(&self, event: &UiEvent) -> bool {
        self.modal_open() && !matches!(event, UiEvent::Quit)
    }

    pub(super) fn character(&mut self, ch: char) -> Result<(), String> {
        if self.worker.is_some() {
            return Err("CLAVES: espera el guardado; no es cancelable".into());
        }
        let entry = self
            .entry
            .as_mut()
            .ok_or("CLAVES: entrada residual descartada")?;
        if !ch.is_ascii_graphic() || entry.value.len() >= MAX_KEY_BYTES {
            return Err("CLAVES: solo ASCII sin espacios/control, maximo 4096 caracteres".into());
        }
        entry.value.push(ch);
        Ok(())
    }

    pub(super) fn backspace(&mut self) -> Result<(), String> {
        if self.worker.is_some() {
            return Err("CLAVES: espera el guardado; no es cancelable".into());
        }
        self.entry
            .as_mut()
            .ok_or("CLAVES: entrada residual descartada")?
            .value
            .pop();
        Ok(())
    }

    pub(super) fn action(
        &mut self,
        core: &mut UiCore,
        state: &mut [u32; 8],
        action: u32,
        available: bool,
    ) -> Result<bool, String> {
        self.action_with(core, state, action, available, |key, value| {
            SystemSecretStore::new(crate::preflight::DEFAULT_KEYRING_SERVICE).set(key, value)
        })
    }

    fn action_with(
        &mut self,
        core: &mut UiCore,
        state: &mut [u32; 8],
        action: u32,
        available: bool,
        save: impl FnOnce(SecretKey, &str) -> Result<(), SecretError> + Send + 'static,
    ) -> Result<bool, String> {
        if action == 21 {
            self.mark_requested();
            if !available || self.modal_open() || self.worker.is_some() {
                return Err("CLAVES: cierra el otro modal y espera su trabajo".into());
            }
            self.entry = Some(Entry {
                target: StreamKeyTarget::Twitch,
                value: String::new(),
            });
            state[4] = 9;
            core.set_status("CLAVES: entrada manual enmascarada; no se leen claves existentes. EMITIR bloqueado.");
            return Ok(true);
        }
        if !self.modal_open() {
            return Ok(false);
        }
        if self.worker.is_some() {
            return Err("CLAVES: guardado en curso; Esc no lo deshace".into());
        }
        match action {
            24 => {
                self.mark_requested();
                self.entry = None;
                state[4] = 0;
                core.set_status("CLAVES: entrada descartada, sin guardar.");
            }
            261..=265 => {
                let entry = self.entry.as_mut().expect("open key entry");
                if action != 264 {
                    let target = match action {
                        261 => StreamKeyTarget::Twitch,
                        262 => StreamKeyTarget::YouTube,
                        263 => StreamKeyTarget::Generic,
                        _ => match entry.target {
                            StreamKeyTarget::Twitch => StreamKeyTarget::YouTube,
                            StreamKeyTarget::YouTube => StreamKeyTarget::Generic,
                            StreamKeyTarget::Generic => StreamKeyTarget::Twitch,
                        },
                    };
                    if target == entry.target {
                        core.set_status("CLAVES: destino sin cambios; campo conservado.");
                        return Ok(true);
                    }
                    entry.target = target;
                }
                entry.value.clear();
                core.set_status(
                    "CLAVES: campo vaciado; cambiar destino nunca reutiliza su contenido.",
                );
            }
            266 => {}
            260 => {
                let entry = self.entry.as_mut().expect("open key entry");
                if entry.value.is_empty() {
                    return Err("CLAVES: escribe una clave antes de guardar".into());
                }
                let key = match entry.target {
                    StreamKeyTarget::Twitch => SecretKey::TwitchStreamKey,
                    StreamKeyTarget::YouTube => SecretKey::YouTubeStreamKey,
                    StreamKeyTarget::Generic => SecretKey::GenericStreamKey,
                };
                let value = std::mem::take(&mut entry.value);
                self.worker = Some(
                    std::thread::Builder::new()
                        .name("liucast-stream-key".into())
                        .spawn(move || save(key, &value))
                        .map_err(|_| "CLAVES: no se pudo iniciar guardado; reintroduce la clave")?,
                );
                core.set_status(
                    "CLAVES: guardando fuera del hilo UI; no cancelable. No valida ni emite.",
                );
            }
            _ => return Err("CLAVES: guarda o cancela el modal antes de otro control".into()),
        }
        Ok(true)
    }

    pub(super) fn poll(&mut self, core: &mut UiCore) -> bool {
        if !self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.is_finished())
        {
            return false;
        }
        let result = self
            .worker
            .take()
            .expect("finished key worker")
            .join()
            .unwrap_or_else(|_| Err(SecretError::Backend("key worker failed".into())));
        core.set_status(if result.is_ok() {
            "CLAVES: guardada localmente, no validada. EMITIR bloqueado."
        } else {
            "CLAVES: fallo de guardado; no se confirma. Reintroduce la clave para reintentar."
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_secrets::MemorySecretStore;
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    fn finish(keys: &mut NativeStreamKeys, core: &mut UiCore) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !keys.worker.as_ref().unwrap().is_finished() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(keys.poll(core));
    }

    #[test]
    fn saves_only_selected_key_in_worker_and_keeps_secret_out_of_snapshots() {
        for (action, target) in [
            (261, SecretKey::TwitchStreamKey),
            (262, SecretKey::YouTubeStreamKey),
            (263, SecretKey::GenericStreamKey),
        ] {
            let memory = Arc::new(MemorySecretStore::default());
            for key in [
                SecretKey::TwitchStreamKey,
                SecretKey::YouTubeStreamKey,
                SecretKey::GenericStreamKey,
                SecretKey::TwitchOAuthSession,
            ] {
                memory.set(key, "fixture-previous").unwrap();
            }
            let mut keys = NativeStreamKeys::default();
            let mut core = UiCore::default();
            let preview = core.snapshot().graph;
            let program = core.snapshot().workspace.program_graph;
            let mut state = [0; 8];
            keys.action_with(&mut core, &mut state, 21, true, |_, _| {
                panic!("open must not save")
            })
            .unwrap();
            keys.action_with(&mut core, &mut state, action, true, |_, _| {
                panic!("selection must not save")
            })
            .unwrap();
            for ch in "fixture-Stream_Private+1/=".chars() {
                keys.character(ch).unwrap();
            }
            let mut snapshot = liucast_ui::UiSnapshot::from_core(&core);
            snapshot.design_stream_keys = keys.view();
            assert!(!format!("{snapshot:?}").contains("fixture-Stream_Private+1/="));
            assert_eq!(
                keys.view().unwrap().characters,
                "fixture-Stream_Private+1/=".len()
            );
            let thread = std::thread::current().id();
            let worker_memory = Arc::clone(&memory);
            keys.action_with(&mut core, &mut state, 260, true, move |key, value| {
                assert_ne!(std::thread::current().id(), thread);
                assert_eq!(key, target);
                assert_eq!(value, "fixture-Stream_Private+1/=");
                worker_memory.set(key, value)
            })
            .unwrap();
            assert_eq!(keys.view().unwrap().characters, 0);
            assert!(keys.view().unwrap().busy);
            finish(&mut keys, &mut core);
            assert!(core
                .snapshot()
                .status
                .contains("guardada localmente, no validada"));
            assert!(!core
                .snapshot()
                .status
                .contains("fixture-Stream_Private+1/="));
            assert_eq!(
                memory.get(target).unwrap().as_deref(),
                Some("fixture-Stream_Private+1/=")
            );
            for key in [
                SecretKey::TwitchStreamKey,
                SecretKey::YouTubeStreamKey,
                SecretKey::GenericStreamKey,
                SecretKey::TwitchOAuthSession,
            ] {
                if key != target {
                    assert_eq!(
                        memory.get(key).unwrap().as_deref(),
                        Some("fixture-previous")
                    );
                }
            }
            assert_eq!(core.snapshot().graph, preview);
            assert_eq!(core.snapshot().workspace.program_graph, program);
        }
    }

    #[test]
    fn input_is_bounded_and_provider_changes_clear_draft_without_store_access() {
        let mut keys = NativeStreamKeys::default();
        let mut core = UiCore::default();
        let mut state = [0; 8];
        keys.action_with(&mut core, &mut state, 21, true, |_, _| {
            panic!("no store access")
        })
        .unwrap();
        assert!(keys
            .action_with(&mut core, &mut state, 260, true, |_, _| panic!(
                "empty must not save"
            ))
            .is_err());
        for ch in [' ', '\n', '\0', '\u{e9}'] {
            assert!(keys.character(ch).is_err());
        }
        for _ in 0..MAX_KEY_BYTES {
            keys.character('x').unwrap();
        }
        assert!(keys.character('y').is_err());
        keys.backspace().unwrap();
        assert_eq!(keys.view().unwrap().characters, MAX_KEY_BYTES - 1);
        keys.action_with(&mut core, &mut state, 261, true, |_, _| {
            panic!("no store access")
        })
        .unwrap();
        assert_eq!(keys.view().unwrap().characters, MAX_KEY_BYTES - 1);
        keys.action_with(&mut core, &mut state, 265, true, |_, _| {
            panic!("no store access")
        })
        .unwrap();
        assert_eq!(keys.view().unwrap().target, StreamKeyTarget::YouTube);
        assert_eq!(keys.view().unwrap().characters, 0);
        keys.character('z').unwrap();
        keys.action_with(&mut core, &mut state, 264, true, |_, _| {
            panic!("no store access")
        })
        .unwrap();
        assert_eq!(keys.view().unwrap().characters, 0);
        assert!(keys.blocks_event(&UiEvent::StartRecording));
        assert!(!keys.blocks_event(&UiEvent::Quit));
        keys.end_input_batch();
        keys.action_with(&mut core, &mut state, 24, true, |_, _| {
            panic!("cancel must not save")
        })
        .unwrap();
        assert_eq!(state[4], 0);
        assert!(keys.owns_input());
        assert!(keys.character('q').is_err());
        assert!(keys.backspace().is_err());
        keys.end_input_batch();
        assert!(!keys.owns_input());
        assert!(keys.view().is_none());
    }

    #[test]
    fn confirmed_save_is_single_worker_and_failure_requires_explicit_reentry() {
        let mut keys = NativeStreamKeys::default();
        let mut core = UiCore::default();
        let mut state = [0; 8];
        keys.action_with(&mut core, &mut state, 21, true, |_, _| {
            panic!("open must not save")
        })
        .unwrap();
        keys.character('x').unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        keys.action_with(&mut core, &mut state, 260, true, move |_, _| {
            started_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            Err(SecretError::Backend("fixture-private-backend-error".into()))
        })
        .unwrap();
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        for action in [21, 24, 260, 262, 264] {
            assert!(keys
                .action_with(&mut core, &mut state, action, true, |_, _| panic!(
                    "one worker"
                ))
                .is_err());
        }
        assert!(keys.character('y').is_err());
        assert!(keys.backspace().is_err());
        assert!(!keys.poll(&mut core));
        release_tx.send(()).unwrap();
        finish(&mut keys, &mut core);
        assert!(core.snapshot().status.contains("fallo de guardado"));
        assert!(!core.snapshot().status.contains("fixture-private"));
        assert_eq!(keys.view().unwrap().characters, 0);
        assert!(keys
            .action_with(&mut core, &mut state, 260, true, |_, _| panic!(
                "explicit reentry required"
            ))
            .is_err());
    }

    #[test]
    fn denied_opening_latches_residual_input_without_a_form_or_side_effects() {
        let mut keys = NativeStreamKeys::default();
        let mut core = UiCore::default();
        let mut state = [0; 8];
        assert!(keys
            .action_with(&mut core, &mut state, 21, false, |_, _| panic!(
                "denied must not save"
            ))
            .is_err());
        assert!(keys.owns_input());
        assert!(keys.character('x').is_err());
        assert!(keys.view().is_none());
        assert_eq!(state[4], 0);
        keys.end_input_batch();
        assert!(!keys.owns_input());
    }
}
