//! Unified inline SideCars catalog & Create/Edit/Delete mutation state for both local host and
//! browsed remote servers inside the Home Browse card.
use super::{Launcher, remote_sidecars};
use crate::{State, backend::Backend, settings::ServerOwner, strings::t};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    sidecars::{self, MutationError, PrefixMode, SideCar, SideCarInput},
};
use rune::{TextEdit, Tx};

pub(crate) struct FormState {
    pub(crate) editing_id: Option<String>,
    pub(crate) name: TextEdit,
    pub(crate) port: TextEdit,
    pub(crate) insecure: bool,
    pub(crate) prefix_mode: PrefixMode,
    pub(crate) prefix_help_open: bool,
    pub(crate) error: Option<String>,
}

impl FormState {
    fn new_create() -> Self {
        Self {
            editing_id: None,
            name: TextEdit::new(""),
            port: TextEdit::new(""),
            insecure: false,
            prefix_mode: PrefixMode::Strip,
            prefix_help_open: false,
            error: None,
        }
    }

    fn from_sidecar(sidecar: &SideCar) -> Self {
        Self {
            editing_id: Some(sidecar.id.clone()),
            name: TextEdit::new(&sidecar.name),
            port: TextEdit::new(sidecar.port.to_string()),
            insecure: sidecar.insecure,
            prefix_mode: sidecar.prefix_mode,
            prefix_help_open: false,
            error: None,
        }
    }
}

enum RemoteMutationOutcome {
    Saved(SideCar),
    Deleted(String),
    Failed(MutationError),
}

struct RemoteMutationFlight {
    client_id: String,
    generation: u64,
    is_form: bool,
    rx: Receiver<RemoteMutationOutcome>,
}

#[derive(Default)]
pub(crate) struct SideCarCatalog {
    pub(crate) form: Option<FormState>,
    pub(crate) action_error: Option<String>,
    pub(crate) busy_id: Option<String>,
    flight: Option<RemoteMutationFlight>,
}

impl SideCarCatalog {
    pub(crate) fn is_busy(&self) -> bool {
        self.flight.is_some()
    }

    pub(crate) fn is_composing(&self) -> bool {
        self.form
            .as_ref()
            .is_some_and(|form| form.name.is_composing() || form.port.is_composing())
    }

    fn has_state(&self) -> bool {
        self.form.is_some()
            || self.action_error.is_some()
            || self.busy_id.is_some()
            || self.flight.is_some()
    }

    pub(crate) fn reset(&mut self) {
        self.form = None;
        self.action_error = None;
        self.busy_id = None;
        self.flight = None;
    }

    pub(crate) fn toggle_create(&mut self, in_flight: bool) -> bool {
        if self.flight.is_some() || in_flight {
            return false;
        }
        self.action_error = None;
        if self
            .form
            .as_ref()
            .is_some_and(|form| form.editing_id.is_none())
        {
            self.form = None;
            false
        } else {
            self.form = Some(FormState::new_create());
            true
        }
    }

    pub(crate) fn open_edit(&mut self, sidecar: &SideCar, in_flight: bool) -> bool {
        if self.flight.is_some() || in_flight {
            return false;
        }
        self.action_error = None;
        self.form = Some(FormState::from_sidecar(sidecar));
        true
    }

    pub(crate) fn close_form(&mut self, in_flight: bool) -> bool {
        if self.flight.is_some() || in_flight || self.form.is_none() {
            return false;
        }
        self.form = None;
        true
    }
}

pub(crate) fn is_in_flight(s: &State) -> bool {
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    if l.saved_server.is_some() {
        l.sidecar_catalog.is_busy()
    } else {
        crate::settings::local_sidecar_mutation_in_flight(s)
    }
}

pub(crate) fn is_mutation_blocked(s: &State) -> bool {
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    if l.saved_server.is_some() {
        l.sidecar_catalog.is_busy()
    } else {
        crate::settings::local_sidecar_mutation_blocked(s)
    }
}

/// Returns the active SideCars target `(backend, is_remote)` for either a connected relayed saved
/// server or the local host.
pub(crate) fn target_backend(l: &Launcher) -> Option<(Backend, bool)> {
    if l.saved_server.is_some() {
        remote_sidecars::browsed_server(l)
            .cloned()
            .map(|backend| (backend, true))
    } else if super::sidecars_supported(l) {
        l.connection.clone().map(|backend| (backend, false))
    } else {
        None
    }
}

pub(crate) fn supported(l: &Launcher) -> bool {
    target_backend(l).is_some()
}

pub(crate) fn submit(s: &mut State, _tx: &mut Tx) {
    if is_mutation_blocked(s) {
        return;
    }
    let (backend, is_remote, generation, wake, edit_id, input) = {
        let Some(l) = s.screen.launcher_mut() else {
            return;
        };
        if !l.browse_sidecars {
            return;
        }
        let Some(form) = l.sidecar_catalog.form.as_mut() else {
            return;
        };
        let name = form.name.text.trim().to_owned();
        let port = form.port.text.trim().parse::<u16>().ok().filter(|p| *p > 0);
        if name.is_empty()
            || port.is_none()
            || (form.editing_id.is_none() && sidecars::derive_id(&name).is_none())
        {
            form.error = Some(t("sidecars.form.validation").to_owned());
            return;
        }
        let input = SideCarInput {
            name,
            port: port.unwrap(),
            insecure: form.insecure,
            prefix_mode: form.prefix_mode,
        };
        let edit_id = form.editing_id.clone();

        let Some((backend, is_remote)) = target_backend(l).filter(|(backend, _)| {
            !l.authentication_required && ServerOwner::backend_verified(backend)
        }) else {
            if let Some(form) = l.sidecar_catalog.form.as_mut() {
                form.error = Some(t("rune.connect_error").to_owned());
            }
            return;
        };

        if let Some(form) = l.sidecar_catalog.form.as_mut() {
            form.error = None;
        }
        l.sidecar_catalog.action_error = None;
        (
            backend,
            is_remote,
            l.connection_generation,
            l.wake.clone(),
            edit_id,
            input,
        )
    };

    if !is_remote {
        if let Err(message) = crate::settings::start_local_sidecar_save(
            s, &backend, generation, edit_id, input, &wake,
        ) && let Some(form) = s
            .screen
            .launcher_mut()
            .and_then(|l| l.sidecar_catalog.form.as_mut())
        {
            form.error = Some(message);
        }
        return;
    }

    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let client_id = backend.client_id.clone();
    let (out, rx) = bounded(1);
    l.sidecar_catalog.flight = Some(RemoteMutationFlight {
        client_id,
        generation,
        is_form: true,
        rx,
    });
    crate::platform::spawn(async move {
        let result = match edit_id {
            Some(id) => sidecars::update(&backend, &id, &input).await,
            None => sidecars::create(&backend, &input).await,
        };
        let outcome = match result {
            Ok(sidecar) => RemoteMutationOutcome::Saved(sidecar),
            Err(err) => RemoteMutationOutcome::Failed(err),
        };
        let _ = out.send(outcome).await;
        wake();
    });
}

pub(crate) fn delete(s: &mut State, id: String, _tx: &mut Tx) {
    if is_mutation_blocked(s) {
        return;
    }
    let (backend, is_remote, generation, wake) = {
        let Some(l) = s.screen.launcher_mut() else {
            return;
        };
        if !l.browse_sidecars {
            return;
        }
        let Some((backend, is_remote)) = target_backend(l).filter(|(backend, _)| {
            !l.authentication_required && ServerOwner::backend_verified(backend)
        }) else {
            l.sidecar_catalog.action_error = Some(t("rune.connect_error").to_owned());
            return;
        };
        l.sidecar_catalog.action_error = None;
        (backend, is_remote, l.connection_generation, l.wake.clone())
    };

    if !is_remote {
        if let Err(message) =
            crate::settings::start_local_sidecar_delete(s, &backend, generation, id, &wake)
            && let Some(l) = s.screen.launcher_mut()
        {
            l.sidecar_catalog.action_error = Some(message);
        }
        return;
    }

    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    l.sidecar_catalog.busy_id = Some(id.clone());
    let client_id = backend.client_id.clone();
    let (out, rx) = bounded(1);
    l.sidecar_catalog.flight = Some(RemoteMutationFlight {
        client_id,
        generation,
        is_form: false,
        rx,
    });
    crate::platform::spawn(async move {
        let outcome = match sidecars::delete(&backend, &id).await {
            Ok(()) => RemoteMutationOutcome::Deleted(id),
            Err(err) => RemoteMutationOutcome::Failed(err),
        };
        let _ = out.send(outcome).await;
        wake();
    });
}

pub(super) fn poll(s: &mut State) -> bool {
    let mut changed = false;
    if let Some(event) = crate::settings::take_launcher_sidecar_event(s) {
        #[cfg(target_arch = "wasm32")]
        let mut observe_pairing = false;
        if let Some(l) = s.screen.launcher_mut() {
            let auth_ok = !l.authentication_required;
            let current_gen = l.connection_generation;
            let current_local_id =
                target_backend(l).and_then(|(b, is_remote)| (!is_remote).then_some(b.client_id));
            let matches_local = |client_id: &str, generation: u64| {
                auth_ok
                    && current_gen == generation
                    && current_local_id.as_deref() == Some(client_id)
            };
            match event {
                crate::settings::LauncherMutationEvent::Saved {
                    client_id,
                    generation,
                } if matches_local(&client_id, generation) => {
                    l.sidecar_catalog.form = None;
                    l.sidecar_catalog.action_error = None;
                    changed = true;
                }
                crate::settings::LauncherMutationEvent::Deleted {
                    client_id,
                    generation,
                    id,
                } if matches_local(&client_id, generation) => {
                    l.sidecar_catalog.action_error = None;
                    if l.sidecar_catalog
                        .form
                        .as_ref()
                        .and_then(|form| form.editing_id.as_deref())
                        == Some(id.as_str())
                    {
                        l.sidecar_catalog.form = None;
                    }
                    changed = true;
                }
                crate::settings::LauncherMutationEvent::Failed {
                    client_id,
                    generation,
                    is_form,
                    message,
                    #[cfg(target_arch = "wasm32")]
                    unauthorized,
                } if matches_local(&client_id, generation) => {
                    if is_form {
                        if let Some(form) = l.sidecar_catalog.form.as_mut() {
                            form.error = Some(message);
                        } else {
                            l.sidecar_catalog.action_error = Some(message);
                        }
                    } else {
                        l.sidecar_catalog.action_error = Some(message);
                    }
                    #[cfg(target_arch = "wasm32")]
                    {
                        observe_pairing = unauthorized;
                    }
                    changed = true;
                }
                _ => {}
            }
        }
        #[cfg(target_arch = "wasm32")]
        if observe_pairing && !crate::platform::pairing::required(s) {
            crate::platform::pairing::observe(s);
        }
    }

    let Some(l) = s.screen.launcher_mut() else {
        return changed;
    };
    if !supported(l) {
        if l.browse_sidecars || l.sidecar_catalog.has_state() {
            l.browse_sidecars = false;
            l.sidecar_catalog.reset();
            return true;
        }
        return changed;
    }
    let settled = match &l.sidecar_catalog.flight {
        Some(flight) => match flight.rx.try_recv() {
            Ok(outcome) => Some(Ok(outcome)),
            Err(TryRecvError::Closed) => Some(Err(())),
            Err(TryRecvError::Empty) => None,
        },
        None => None,
    };
    let Some(received) = settled else {
        return changed;
    };
    let flight = l.sidecar_catalog.flight.take().unwrap();
    l.sidecar_catalog.busy_id = None;
    let current = target_backend(l);
    let same_target = !l.authentication_required
        && l.connection_generation == flight.generation
        && current.as_ref().is_some_and(|(backend, is_remote)| {
            *is_remote && backend.client_id == flight.client_id
        });
    if !same_target {
        return true;
    }
    match received {
        Ok(RemoteMutationOutcome::Saved(sidecar)) => {
            l.sidecar_catalog.form = None;
            l.sidecar_catalog.action_error = None;
            remote_sidecars::apply_saved(l, flight.generation, sidecar);
        }
        Ok(RemoteMutationOutcome::Deleted(id)) => {
            l.sidecar_catalog.action_error = None;
            if l.sidecar_catalog
                .form
                .as_ref()
                .and_then(|form| form.editing_id.as_deref())
                == Some(id.as_str())
            {
                l.sidecar_catalog.form = None;
            }
            remote_sidecars::apply_deleted(l, flight.generation, &id);
        }
        Ok(RemoteMutationOutcome::Failed(err)) => {
            let uncertain = !err.is_definitive_refusal();
            let message = err.to_string();
            if flight.is_form {
                if let Some(form) = l.sidecar_catalog.form.as_mut() {
                    form.error = Some(message);
                } else {
                    l.sidecar_catalog.action_error = Some(message);
                }
            } else {
                l.sidecar_catalog.action_error = Some(message);
            }
            if uncertain {
                remote_sidecars::refresh_now(l);
            }
        }
        Err(()) => {
            let message = t("rune.connect_error").to_owned();
            if flight.is_form {
                if let Some(form) = l.sidecar_catalog.form.as_mut() {
                    form.error = Some(message);
                }
            } else {
                l.sidecar_catalog.action_error = Some(message);
            }
            remote_sidecars::refresh_now(l);
        }
    }
    true
}
