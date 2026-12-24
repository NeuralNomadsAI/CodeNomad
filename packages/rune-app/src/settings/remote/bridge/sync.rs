//! Async read/write reconciliation and SSE live refresh of the bridge cards.
use super::{Action, Bridge, Confirm, Failure, Reply, Service};
use crate::{
    backend::Backend,
    platform,
    settings::{
        Preferences,
        remote::bridge_common::{BridgeFlightGuard, can_read, current_stamp, stamp_matches},
    },
};
use codenomad_client::{TryRecvError, bounded, direct};
use rune::Waker;

#[cfg(mobile)]
fn is_uncertain_write_reply<S: Service>(reply: &Reply<S>) -> bool {
    matches!(
        reply,
        Reply::Stale
            | Reply::Updated(Err(Failure::Unavailable), _)
            | Reply::Deleted(Err(Failure::Unavailable))
            | Reply::Paired(Err(Failure::Unavailable))
            | Reply::PairingCancelled(Err(Failure::Unavailable))
            | Reply::Unpaired(Err(Failure::Unavailable))
            | Reply::BindingUpdated(Err(Failure::Unavailable))
    )
}

fn action_error<S: Service>(failure: Failure) -> &'static str {
    match failure {
        Failure::Invalid => S::ERRORS.invalid_request,
        Failure::BadGateway => S::ERRORS.verify_failed,
        Failure::Unauthorized | Failure::Refused | Failure::Unavailable => S::ERRORS.action_failed,
    }
}

fn config_error<S: Service>(failure: Failure, had_token: bool) -> &'static str {
    match failure {
        Failure::Invalid if had_token => S::ERRORS.invalid_token,
        Failure::Invalid => S::ERRORS.invalid_request,
        Failure::BadGateway => S::ERRORS.verify_failed,
        Failure::Unauthorized | Failure::Refused | Failure::Unavailable => S::ERRORS.save_failed,
    }
}

impl<S: Service> Bridge<S> {
    pub(in crate::settings::remote) fn refresh(
        &mut self,
        prefs: &Preferences,
        backend: &Backend,
        wake: &Waker,
    ) {
        if self.busy() {
            self.pending_refresh = true;
            return;
        }
        self.pending_refresh = false;
        self.start(prefs, backend, wake, Action::Refresh);
    }

    pub(in crate::settings::remote) fn explicit_refresh(
        &mut self,
        prefs: &Preferences,
        backend: &Backend,
        wake: &Waker,
    ) {
        self.error = None;
        self.read_error = None;
        self.test_sent_for = None;
        self.refresh(prefs, backend, wake);
    }

    pub(in crate::settings::remote) fn start(
        &mut self,
        prefs: &Preferences,
        backend: &Backend,
        wake: &Waker,
        action: Action<S>,
    ) {
        let is_read = matches!(action, Action::Refresh);
        if is_read {
            if self.busy() {
                self.pending_refresh = true;
                return;
            }
        } else {
            if !self.accepts_write(prefs, backend) {
                return;
            }
            self.confirm = None;
            self.default_picker_open = false;
            self.thread_picker_open = false;
            self.test_sent_for = None;
            self.error = None;
        }
        let stamp = current_stamp(prefs, backend);
        if is_read {
            self.owner = Some(stamp.0.clone());
            self.owner_server = stamp.1.clone();
            self.owner_drop_gen = Some(stamp.2);
            self.owner_stream_drop_epoch = Some(stamp.3);
            self.owner_auth_gen = stamp.4;
        }
        let guard = BridgeFlightGuard::new(prefs, backend, &stamp);
        let (tx, rx) = bounded(1);
        let wake = wake.clone();
        let backend = backend.clone();
        if is_read {
            let (cancel_tx, cancel_rx) = bounded(1);
            self.read_flight = Some((stamp, cancel_tx, rx));
            platform::spawn(async move {
                let Some(reply) = platform::reads::cancellable(&cancel_rx, async {
                    if !guard.attest().await {
                        return Reply::Stale;
                    }
                    let status = S::status(&backend).await;
                    let threads = match &status {
                        Ok(s) if S::configured(s) => direct::list_threads(&backend).await.ok(),
                        Ok(_) => Some(Vec::new()),
                        Err(_) => None,
                    };
                    if !guard.attest().await {
                        return Reply::Stale;
                    }
                    Reply::<S>::Status(status, threads)
                })
                .await
                else {
                    return;
                };
                if tx.send(reply).await.is_ok() {
                    wake();
                }
            });
        } else {
            self.write_flight = Some((stamp, rx));
            platform::spawn(async move {
                let reply = if guard.prepare_write().await {
                    let raw = S::write(&backend, action).await;
                    if guard.attest().await {
                        raw
                    } else {
                        Reply::Stale
                    }
                } else {
                    if S::ATTESTS_REFUSED_WRITE {
                        guard.attest().await;
                    }
                    Reply::Stale
                };
                if tx.send(reply).await.is_ok() {
                    wake();
                }
            });
        }
    }

    pub(in crate::settings::remote) fn drain_detached_writes(&mut self) -> bool {
        if self.detached_writes.is_empty() {
            return false;
        }
        let mut remaining = Vec::with_capacity(self.detached_writes.len());
        let mut settled = false;
        for rx in std::mem::take(&mut self.detached_writes) {
            match rx.try_recv() {
                Ok(reply) => {
                    settled = true;
                    #[cfg(mobile)]
                    if is_uncertain_write_reply(&reply) {
                        self.unconfirmed = true;
                    }
                    let _ = reply;
                }
                Err(TryRecvError::Empty) => remaining.push(rx),
                Err(TryRecvError::Closed) => {
                    settled = true;
                    #[cfg(mobile)]
                    {
                        self.unconfirmed = true;
                    }
                }
            }
        }
        self.detached_writes = remaining;
        if settled {
            self.pending_refresh = true;
        }
        settled
    }

    pub(in crate::settings::remote) fn poll(
        &mut self,
        prefs: &Preferences,
        backend: Option<&Backend>,
        wake: &Waker,
    ) -> bool {
        let mut changed = self.drain_detached_writes();
        let owner = backend.map(|b| b.client_id.as_str());
        if self.owner.as_deref() != owner {
            let _ = S::take_dirty(prefs);
            self.close();
            self.owner = owner.map(str::to_owned);
            if let Some(backend) = backend.filter(|b| can_read(prefs, b)) {
                self.refresh(prefs, backend, wake);
            }
            return true;
        }
        changed |= self.copy.poll();
        if let Some(backend) = backend
            && !self.matches_backend(prefs, backend)
        {
            let loaded = self.status_verified || self.hidden_unavailable;
            if can_read(prefs, backend) {
                if loaded || !self.has_write_in_flight() {
                    self.on_unverified();
                    self.refresh(prefs, backend, wake);
                    changed = true;
                }
            } else if loaded {
                self.on_unverified();
                changed = true;
            }
        }
        if S::take_dirty(prefs) && !self.hidden_unavailable {
            self.pending_refresh = true;
            changed = true;
        }
        if let Some((stamp, rx)) = &self.write_flight {
            match rx.try_recv() {
                Ok(reply) => {
                    let stamp = stamp.clone();
                    self.write_flight = None;
                    let valid = backend.is_some_and(|b| stamp_matches(prefs, b, &stamp));
                    if valid {
                        #[cfg(mobile)]
                        if is_uncertain_write_reply(&reply) {
                            self.unconfirmed = true;
                        }
                        self.apply_reply(reply, prefs, backend, wake);
                    } else {
                        #[cfg(mobile)]
                        {
                            self.unconfirmed = true;
                        }
                        self.on_unverified();
                        self.pending_refresh = true;
                    }
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Closed) => {
                    self.write_flight = None;
                    #[cfg(mobile)]
                    {
                        self.unconfirmed = true;
                    }
                    self.error = Some(S::ERRORS.action_failed);
                    self.pending_refresh = true;
                    changed = true;
                }
            }
        }
        if let Some((stamp, _, rx)) = &self.read_flight {
            match rx.try_recv() {
                Ok(reply) => {
                    let stamp = stamp.clone();
                    self.read_flight = None;
                    let valid = backend.is_some_and(|b| stamp_matches(prefs, b, &stamp));
                    if valid && matches!(reply, Reply::Stale) {
                        // The connection holds but the server didn't confirm its identity.
                        self.on_unverified();
                        self.read_error = Some(action_error::<S>(Failure::Unavailable));
                    } else if valid {
                        self.apply_reply(reply, prefs, backend, wake);
                    } else {
                        self.on_unverified();
                        self.pending_refresh = true;
                    }
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Closed) => {
                    self.read_flight = None;
                    self.status_verified = false;
                    changed = true;
                }
            }
        }
        if self.pending_refresh
            && !self.busy()
            && !self.hidden_unavailable
            && let Some(backend) = backend
            && can_read(prefs, backend)
        {
            self.pending_refresh = false;
            self.start(prefs, backend, wake, Action::Refresh);
            changed = true;
        }
        changed
    }

    fn apply_status(&mut self, status: S::Status, clear_action_error: bool) {
        let keep_code = S::configured(&status)
            && self
                .pairing_code
                .as_ref()
                .is_some_and(|(_, exp)| S::pairing_expiry(&status) == Some(*exp));
        if !keep_code {
            self.pairing_code = None;
        }
        if let Some(Confirm::Unpair(id)) = &self.confirm
            && !S::is_paired(&status, id)
        {
            self.confirm = None;
        }
        S::settle_form(self, &status);
        if self
            .test_sent_for
            .as_ref()
            .is_some_and(|dest| !S::still_tested(dest, &status))
        {
            self.test_sent_for = None;
        }
        self.hidden_unavailable = false;
        self.status = Some(status);
        self.status_verified = true;
        self.needs_read = false;
        self.read_error = None;
        if clear_action_error {
            self.error = None;
        }
        #[cfg(mobile)]
        if !self.has_write_in_flight() {
            self.unconfirmed = false;
        }
    }

    fn apply_reply(
        &mut self,
        reply: Reply<S>,
        prefs: &Preferences,
        backend: Option<&Backend>,
        wake: &Waker,
    ) {
        match reply {
            Reply::Status(Ok(status), threads) => {
                if let Some(threads) = threads {
                    self.direct_threads = threads;
                }
                self.reconcile_selected_thread(&status);
                self.apply_status(status, false);
            }
            Reply::Status(Err(Failure::Refused), _) => {
                self.hidden_unavailable = true;
                self.status = None;
                self.direct_threads.clear();
                self.selected_thread_id = None;
                self.status_verified = false;
                self.pairing_code = None;
                self.test_sent_for = None;
                self.error = None;
                self.read_error = None;
                self.wipe_tokens();
            }
            Reply::Status(Err(err), _) => {
                self.status_verified = false;
                self.read_error = Some(action_error::<S>(err));
            }
            Reply::Updated(Ok(status), had_token) => {
                if had_token {
                    self.wipe_tokens();
                    self.token_form_open = false;
                    self.disclosure_override = Some(true);
                    self.pending_refresh = true;
                }
                self.reconcile_selected_thread(&status);
                self.apply_status(status, true);
            }
            Reply::Updated(Err(err), had_token) => {
                let key = config_error::<S>(err, had_token);
                if had_token {
                    self.token_error = Some(key);
                } else {
                    self.error = Some(key);
                }
                self.pending_refresh = true;
            }
            Reply::Deleted(Ok(())) => {
                self.wipe_tokens();
                self.token_form_open = false;
                self.advanced_open = false;
                self.pairing_code = None;
                self.direct_threads.clear();
                self.selected_thread_id = None;
                self.test_sent_for = None;
                self.confirm = None;
                self.error = None;
                self.read_error = None;
                if let Some(backend) = backend {
                    self.refresh(prefs, backend, wake);
                } else {
                    self.status = None;
                }
            }
            Reply::Deleted(Err(err)) => {
                self.error = Some(action_error::<S>(err));
                self.pending_refresh = true;
            }
            Reply::Paired(Ok(challenge)) => {
                self.pairing_code = Some((challenge.code, challenge.expires_at));
                self.disclosure_override = Some(true);
                self.reconcile_selected_thread(&challenge.status);
                self.apply_status(challenge.status, true);
            }
            Reply::Paired(Err(err)) => {
                self.error = Some(action_error::<S>(err));
                self.pending_refresh = true;
            }
            Reply::PairingCancelled(Ok(())) => {
                self.pairing_code = None;
                if let Some(status) = &mut self.status {
                    S::end_pairing(status);
                }
                self.error = None;
                self.read_error = None;
                if let Some(backend) = backend {
                    self.refresh(prefs, backend, wake);
                }
            }
            Reply::PairingCancelled(Err(err)) => {
                self.error = Some(action_error::<S>(err));
                self.pending_refresh = true;
            }
            Reply::Unpaired(Ok(status)) => {
                self.confirm = None;
                self.token_form_open = false;
                self.wipe_tokens();
                self.reconcile_selected_thread(&status);
                self.apply_status(status, true);
            }
            Reply::Unpaired(Err(err)) => {
                self.error = Some(action_error::<S>(err));
                self.pending_refresh = true;
            }
            Reply::BindingUpdated(Ok(status)) => {
                self.reconcile_selected_thread(&status);
                self.apply_status(status, true);
            }
            Reply::BindingUpdated(Err(err)) => {
                self.error = Some(action_error::<S>(err));
                self.pending_refresh = true;
            }
            Reply::TestSent(Ok(receipt), thread_id) => {
                self.error = None;
                let dest = S::tested(self.status.as_ref(), thread_id, receipt);
                self.test_sent_for = self
                    .status
                    .as_ref()
                    .is_some_and(|status| S::still_tested(&dest, status))
                    .then_some(dest);
            }
            Reply::TestSent(Err(err), _) => {
                self.test_sent_for = None;
                self.error = Some(action_error::<S>(err));
                self.pending_refresh = true;
            }
            Reply::Stale => {
                self.on_unverified();
                self.pending_refresh = true;
            }
        }
    }

    fn reconcile_selected_thread(&mut self, status: &S::Status) {
        let is_unbound = |id: &str| !S::is_bound(status, id);
        let keep = self
            .selected_thread_id
            .as_deref()
            .is_some_and(|sel| self.direct_threads.iter().any(|t| t.id == sel) && is_unbound(sel));
        if !keep {
            self.selected_thread_id = self
                .direct_threads
                .iter()
                .find(|t| is_unbound(&t.id))
                .map(|t| t.id.clone());
        }
    }
}
