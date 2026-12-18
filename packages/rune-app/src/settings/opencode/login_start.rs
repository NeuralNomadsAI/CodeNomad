#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod view;

#[cfg(test)]
use super::super::Preferences;
use crate::{backend::Backend, history::Result, platform};
use codenomad_client::{
    Receiver, Sender, bounded,
    settings::{
        LoginStartError, LoginStartState, opencode_login_start,
        servers::{RemoteAdmissionError, relay_error},
        set_opencode_login_start,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    Read,
    Failed,
    UnsupportedBinary,
}

impl Failure {
    fn key(self) -> &'static str {
        match self {
            Self::Read => "settings.loginStart.error.read",
            Self::Failed => "settings.loginStart.error.failed",
            Self::UnsupportedBinary => "settings.loginStart.error.unsupported-binary",
        }
    }
}

impl From<LoginStartError> for Failure {
    fn from(error: LoginStartError) -> Self {
        match error {
            LoginStartError::UnsupportedBinary => Self::UnsupportedBinary,
            LoginStartError::Failed | LoginStartError::Relay(_) => Self::Failed,
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    authority: Option<String>,
    relayed: bool,
    transport_epoch: Option<u64>,
    status: Option<LoginStartState>,
    failure: Option<Failure>,
    relay_failure: Option<RemoteAdmissionError>,
    sequence: u64,
    read_flight: Option<(u64, Sender<()>, Receiver<Result<LoginStartState>>)>,
    write_flight: Option<(
        u64,
        Receiver<(std::result::Result<LoginStartState, LoginStartError>, bool)>,
    )>,
    pending_write_error: Option<LoginStartError>,
    #[cfg(mobile)]
    unconfirmed: bool,
    needs_reload: bool,
    info_open: bool,
}

impl State {
    pub(super) fn take_relay_failure(&mut self) -> Option<RemoteAdmissionError> {
        self.relay_failure.take()
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn cancel_read(&mut self) -> bool {
        if self.read_flight.take().is_some() {
            self.sequence = self.sequence.wrapping_add(1);
            if let Some(error) = self.pending_write_error.take() {
                self.failure = Some(Failure::from(error));
                self.needs_reload = true;
            }
            true
        } else {
            false
        }
    }

    #[cfg(mobile)]
    pub(super) fn has_unresolved_write(&self) -> bool {
        self.write_flight.is_some() || self.pending_write_error.is_some() || self.unconfirmed
    }

    #[cfg(mobile)]
    pub(super) fn set_unconfirmed(&mut self, unconfirmed: bool) {
        self.unconfirmed = unconfirmed;
    }

    #[cfg(test)]
    pub(super) fn poll(&mut self, prefs: &Preferences, wake: &rune::Waker) -> bool {
        let backend = prefs.backend.as_ref().filter(|_| prefs.can_retry());
        let transport = prefs.opencode_transport_generation();
        self.poll_target(backend, transport, wake)
    }

    pub(super) fn poll_target(
        &mut self,
        backend: Option<&Backend>,
        transport: Option<(String, u64)>,
        wake: &rune::Waker,
    ) -> bool {
        let epoch = transport.as_ref().map(|(_, epoch)| *epoch);
        let authority = backend.map(|backend| backend.client_id.as_str());
        let mut changed = authority != self.authority.as_deref();
        if changed {
            #[cfg(mobile)]
            let unconfirmed = self.unconfirmed || self.write_flight.is_some();
            *self = Self {
                authority: authority.map(str::to_owned),
                relayed: backend.is_some_and(|backend| backend.client.relayed()),
                transport_epoch: epoch,
                #[cfg(mobile)]
                unconfirmed,
                ..Self::default()
            };
        } else if epoch != self.transport_epoch {
            self.transport_epoch = epoch;
            changed = true;
            // Cancel pre-drop reads so stale responses cannot overwrite post-reconnect state;
            // never replay an in-flight POST.
            self.read_flight = None;
            if let Some(error) = self.pending_write_error.take() {
                self.failure = Some(Failure::from(error));
            }
            self.sequence = self.sequence.wrapping_add(1);
            self.needs_reload = true;
        }

        let write_done = match &self.write_flight {
            Some((seq, rx)) => match rx.try_recv() {
                Ok(res) => Some((*seq, Ok(res))),
                Err(codenomad_client::TryRecvError::Closed) => Some((*seq, Err(()))),
                Err(codenomad_client::TryRecvError::Empty) => None,
            },
            None => None,
        };
        if let Some((seq, outcome)) = write_done {
            self.write_flight = None;
            changed = true;
            match outcome {
                Ok((result, dispatched))
                    if seq == self.sequence && self.transport_epoch.is_some() =>
                {
                    match result {
                        Ok(state) => {
                            self.status = Some(state);
                            self.failure = None;
                            self.pending_write_error = None;
                            #[cfg(mobile)]
                            {
                                self.unconfirmed = false;
                            }
                            self.needs_reload = false;
                        }
                        Err(LoginStartError::Relay(relay)) if self.relayed => {
                            #[cfg(mobile)]
                            {
                                self.unconfirmed = false;
                            }
                            #[cfg(not(mobile))]
                            let _ = dispatched;
                            self.relay_failure = Some(relay);
                            self.pending_write_error = None;
                            self.needs_reload = false;
                        }
                        Err(error) => {
                            #[cfg(mobile)]
                            if dispatched && error != LoginStartError::UnsupportedBinary {
                                self.unconfirmed = true;
                            } else {
                                self.unconfirmed = false;
                            }
                            #[cfg(not(mobile))]
                            let _ = dispatched;
                            // Reload actual host state after a refused change; keep the cause unless
                            // reading the host state also fails.
                            if self.start_read_target(backend, transport.is_some(), wake) {
                                self.pending_write_error = Some(error);
                                self.needs_reload = false;
                            } else {
                                self.failure = Some(Failure::from(error));
                                self.needs_reload = true;
                            }
                        }
                    }
                }
                _ => {
                    // Transport dropped or reconnected while the POST was in flight: ignore the
                    // pre-reconnect response and force an authoritative follow-up GET once online.
                    #[cfg(mobile)]
                    {
                        self.unconfirmed = true;
                    }
                    self.pending_write_error = None;
                    self.needs_reload = true;
                }
            }
        }

        let read_done = self
            .read_flight
            .as_ref()
            .and_then(|(seq, _, rx)| rx.try_recv().ok().map(|res| (*seq, res)));
        if let Some((seq, result)) = read_done {
            self.read_flight = None;
            changed = true;
            if seq == self.sequence && self.transport_epoch.is_some() {
                let write_error = self.pending_write_error.take();
                match result {
                    Ok(state) => {
                        self.status = Some(state);
                        #[cfg(mobile)]
                        {
                            self.unconfirmed = false;
                        }
                        self.failure = write_error.map(Failure::from);
                    }
                    Err(err) => {
                        if self.relayed
                            && let Some(relay) = relay_error(&err)
                        {
                            self.relay_failure = Some(relay);
                        } else {
                            self.failure = Some(Failure::Read);
                        }
                    }
                }
            }
        }

        if transport.is_some()
            && self.relay_failure.is_none()
            && !self.busy()
            && self.read_flight.is_none()
            && (self.needs_reload || (self.status.is_none() && self.failure.is_none()))
            && self.start_read_target(backend, true, wake)
        {
            self.needs_reload = false;
            changed = true;
        }
        changed
    }

    pub(super) fn reload_target(
        &mut self,
        backend: Option<&Backend>,
        online: bool,
        wake: Option<&rune::Waker>,
    ) {
        if self.busy() || self.read_flight.is_some() {
            return;
        }
        let Some(wake) = wake else {
            return;
        };
        self.pending_write_error = None;
        if self.start_read_target(backend, online, wake) {
            self.needs_reload = false;
        }
    }

    fn start_read_target(
        &mut self,
        backend: Option<&Backend>,
        online: bool,
        wake: &rune::Waker,
    ) -> bool {
        if !online {
            return false;
        }
        let Some(backend) = backend.cloned() else {
            return false;
        };
        self.sequence = self.sequence.wrapping_add(1);
        let seq = self.sequence;
        let (out, rx) = bounded(1);
        let (cancel, cancelled) = bounded(1);
        self.read_flight = Some((seq, cancel, rx));
        let wake = wake.clone();
        platform::spawn(async move {
            if let Some(result) =
                platform::reads::cancellable(&cancelled, opencode_login_start(&backend)).await
                && out.send(result).await.is_ok()
            {
                wake();
            }
        });
        true
    }

    #[cfg(test)]
    fn toggle(&mut self, prefs: &Preferences, wake: Option<rune::Waker>, enabled: bool) {
        let backend = prefs.backend.as_ref().filter(|_| prefs.can_retry());
        let online = prefs.opencode_transport_generation().is_some();
        self.toggle_target(backend, online, wake, enabled);
    }

    pub(super) fn toggle_target(
        &mut self,
        backend: Option<&Backend>,
        online: bool,
        wake: Option<rune::Waker>,
        enabled: bool,
    ) {
        if !self.can_toggle(online) {
            return;
        }
        let (Some(backend), Some(wake)) = (backend.cloned(), wake) else {
            return;
        };
        self.sequence = self.sequence.wrapping_add(1);
        let seq = self.sequence;
        self.read_flight = None;
        self.failure = None;
        self.pending_write_error = None;
        let (out, rx) = bounded(1);
        self.write_flight = Some((seq, rx));
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            #[cfg(mobile)]
            let marker_ok =
                crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_ok();
            #[cfg(not(mobile))]
            let marker_ok = true;
            let outcome = if !marker_ok {
                (Err(LoginStartError::Failed), false)
            } else {
                (set_opencode_login_start(&backend, enabled).await, true)
            };
            if out.send(outcome).await.is_ok() {
                wake();
            }
        });
    }

    #[cfg(test)]
    pub(super) fn has_status_on(&self) -> bool {
        self.status == Some(LoginStartState::On) && !self.busy()
    }

    #[cfg(test)]
    pub(super) fn has_status_off(&self) -> bool {
        self.status == Some(LoginStartState::Off) && !self.busy()
    }

    fn busy(&self) -> bool {
        self.write_flight.is_some()
            || (self.pending_write_error.is_some() && self.read_flight.is_some())
    }

    fn can_toggle(&self, online: bool) -> bool {
        online
            && !self.busy()
            && self.read_flight.is_none()
            && !self.needs_reload
            && self.failure != Some(Failure::Read)
            && matches!(
                self.status,
                Some(LoginStartState::On | LoginStartState::Off)
            )
    }
}
