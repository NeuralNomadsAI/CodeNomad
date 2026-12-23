//! Async read/write reconciliation and SSE live refresh for the Telegram bridge card.
use super::{
    Action, FlightStamp, Reply, TelegramBridge, error_key_for_action, error_key_for_config,
};
use crate::{
    backend::Backend,
    platform,
    settings::{Preferences, remote::bridge_common::can_read},
};
use codenomad_client::{
    bounded, direct,
    telegram::{self, TelegramStatus, UpdateConfigRequest},
};
use rune::Waker;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

struct TelegramFlightGuard {
    backend: Backend,
    expected_server: Option<String>,
    prepared_gen: u64,
    prepared_stream_epoch: u64,
    prefs_auth: Arc<AtomicU64>,
    prefs_gen: u64,
    #[cfg(mobile)]
    marker_gen: u64,
}

impl TelegramFlightGuard {
    fn new(prefs: &Preferences, backend: &Backend, stamp: &FlightStamp) -> Self {
        Self {
            backend: backend.clone(),
            expected_server: stamp.1.clone(),
            prepared_gen: stamp.2,
            prepared_stream_epoch: stamp.3,
            prefs_auth: prefs.authority_handle(),
            prefs_gen: stamp.4,
            #[cfg(mobile)]
            marker_gen: crate::platform::storage::android_startup_generation(),
        }
    }

    fn still_ok(&self) -> bool {
        self.prefs_auth.load(Ordering::SeqCst) == self.prefs_gen
            && self.backend.client.drop_generation() == self.prepared_gen
            && self.backend.client.stream_drop_epoch() == self.prepared_stream_epoch
            && crate::settings::ServerOwner::backend_verified(&self.backend)
            && self
                .expected_server
                .as_deref()
                .is_none_or(|id| self.backend.client.server_identity() == Some(id))
    }

    async fn attest(&self) -> bool {
        self.still_ok()
            && (!self.backend.client.tracks_server_attestation()
                || self.backend.attest_server().await.is_ok())
            && self.still_ok()
    }

    async fn prepare_write(&self) -> bool {
        #[cfg(mobile)]
        let marker_ok =
            crate::platform::storage::persist_unconfirmed_preference_writes(self.marker_gen)
                .await
                .is_ok();
        #[cfg(not(mobile))]
        let marker_ok = true;
        marker_ok && self.attest().await
    }
}

#[cfg(mobile)]
fn is_uncertain_write_reply(reply: &Reply) -> bool {
    matches!(
        reply,
        Reply::Stale
            | Reply::Updated(Err(telegram::Error::Unavailable), _)
            | Reply::Deleted(Err(telegram::Error::Unavailable))
            | Reply::Paired(Err(telegram::Error::Unavailable))
            | Reply::PairingCancelled(Err(telegram::Error::Unavailable))
            | Reply::Unpaired(Err(telegram::Error::Unavailable))
            | Reply::BindingUpdated(Err(telegram::Error::Unavailable))
    )
}

impl TelegramBridge {
    pub fn refresh(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker) {
        if self.read_flight.is_some() || self.has_write_in_flight() {
            self.pending_refresh = true;
            return;
        }
        self.pending_refresh = false;
        self.start(prefs, backend, wake, Action::Refresh);
    }

    pub fn explicit_refresh(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker) {
        self.error = None;
        self.read_error = None;
        self.test_sent_for = None;
        self.refresh(prefs, backend, wake);
    }

    pub(super) fn submit_token(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker) {
        if self.has_write_in_flight()
            || self.read_flight.is_some()
            || !self.status_verified
            || self.needs_read
            || !self.matches_backend(prefs, backend)
        {
            return;
        }
        let token = self.token.text.trim().to_owned();
        if token.is_empty() {
            self.token_error = Some("remoteControl.telegram.error.invalidToken");
            return;
        }
        self.token_error = None;
        let enable_on_first_setup = !self.status.as_ref().is_some_and(|s| s.configured);
        self.start(
            prefs,
            backend,
            wake,
            Action::UpdateConfig(UpdateConfigRequest {
                bot_token: Some(token),
                enabled: enable_on_first_setup.then_some(true),
                ..UpdateConfigRequest::default()
            }),
        );
    }

    pub(super) fn start(
        &mut self,
        prefs: &Preferences,
        backend: &Backend,
        wake: &Waker,
        action: Action,
    ) {
        let is_read = matches!(action, Action::Refresh);
        if is_read {
            if self.read_flight.is_some() || self.has_write_in_flight() {
                self.pending_refresh = true;
                return;
            }
        } else {
            if self.has_write_in_flight()
                || self.read_flight.is_some()
                || !self.status_verified
                || self.needs_read
                || !self.matches_backend(prefs, backend)
            {
                return;
            }
            self.confirm = None;
            self.default_chat_open = false;
            self.thread_picker_open = false;
            self.test_sent_for = None;
            self.error = None;
        }
        let stamp = Self::current_stamp(prefs, backend);
        if is_read {
            self.owner = Some(stamp.0.clone());
            self.owner_server = stamp.1.clone();
            self.owner_drop_gen = Some(stamp.2);
            self.owner_stream_drop_epoch = Some(stamp.3);
            self.owner_auth_gen = stamp.4;
        }

        let guard = TelegramFlightGuard::new(prefs, backend, &stamp);
        let (out, rx) = bounded(1);
        let cancel_rx = if is_read {
            let (cancel, cancelled) = bounded(1);
            self.read_flight = Some((stamp, cancel, rx));
            Some(cancelled)
        } else {
            self.write_flight = Some((stamp, rx));
            None
        };
        let wake = wake.clone();
        platform::spawn(async move {
            let task = async {
                let pre_ok = if is_read {
                    guard.attest().await
                } else {
                    guard.prepare_write().await
                };
                if !pre_ok {
                    return Reply::Stale;
                }
                let raw = match action {
                    Action::Refresh => match telegram::status(&guard.backend).await {
                        Ok(status) => {
                            let threads = if status.configured {
                                direct::list_threads(&guard.backend).await.ok()
                            } else {
                                Some(Vec::new())
                            };
                            Reply::Status(Ok(status), threads)
                        }
                        Err(err) => Reply::Status(Err(err), None),
                    },
                    Action::UpdateConfig(req) => {
                        let had_token = req.bot_token.is_some();
                        Reply::Updated(
                            telegram::update_config(&guard.backend, &req).await,
                            had_token,
                        )
                    }
                    Action::DeleteConfig => {
                        Reply::Deleted(telegram::delete_config(&guard.backend).await)
                    }
                    Action::CreatePairing => {
                        Reply::Paired(telegram::create_pairing(&guard.backend).await)
                    }
                    Action::CancelPairing => {
                        Reply::PairingCancelled(telegram::cancel_pairing(&guard.backend).await)
                    }
                    Action::UnpairChat(id) => {
                        Reply::Unpaired(telegram::unpair_chat(&guard.backend, id).await)
                    }
                    Action::SetBinding { thread_id, request } => Reply::BindingUpdated(
                        telegram::set_binding(&guard.backend, &thread_id, &request).await,
                    ),
                    Action::RemoveBinding(thread_id) => Reply::BindingUpdated(
                        telegram::remove_binding(&guard.backend, &thread_id).await,
                    ),
                    Action::SendTest(request) => {
                        let tid = request.thread_id.clone();
                        Reply::TestSent(telegram::send_test(&guard.backend, &request).await, tid)
                    }
                };
                if !guard.attest().await {
                    return Reply::Stale;
                }
                raw
            };
            let reply = if let Some(cancelled) = cancel_rx {
                let Some(reply) = platform::reads::cancellable(&cancelled, task).await else {
                    return;
                };
                reply
            } else {
                task.await
            };
            if out.send(reply).await.is_ok() {
                wake();
            }
        });
    }

    fn drain_detached_writes(&mut self) -> bool {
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
                Err(codenomad_client::TryRecvError::Empty) => remaining.push(rx),
                Err(codenomad_client::TryRecvError::Closed) => {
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

    pub fn poll(&mut self, prefs: &Preferences, backend: Option<&Backend>, wake: &Waker) -> bool {
        let mut changed = self.drain_detached_writes();
        let owner = backend.map(|b| b.client_id.as_str());
        if self.owner.as_deref() != owner {
            let _ = prefs.take_telegram_dirty();
            self.close();
            self.owner = owner.map(str::to_owned);
            if let Some(backend) = backend {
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
        if prefs.take_telegram_dirty() && !self.hidden_unavailable {
            self.pending_refresh = true;
            changed = true;
        }
        if let Some((stamp, rx)) = &self.write_flight {
            match rx.try_recv() {
                Ok(reply) => {
                    let stamp = stamp.clone();
                    self.write_flight = None;
                    let valid = backend.is_some_and(|b| Self::stamp_matches(prefs, b, &stamp));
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
                Err(codenomad_client::TryRecvError::Empty) => {}
                Err(codenomad_client::TryRecvError::Closed) => {
                    self.write_flight = None;
                    #[cfg(mobile)]
                    {
                        self.unconfirmed = true;
                    }
                    self.error = Some("remoteControl.telegram.error.actionFailed");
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
                    let valid = backend.is_some_and(|b| Self::stamp_matches(prefs, b, &stamp));
                    if valid && matches!(reply, Reply::Stale) {
                        // The connection holds but the server didn't confirm its identity.
                        self.on_unverified();
                        self.read_error = Some(error_key_for_action(telegram::Error::Unavailable));
                    } else if valid {
                        self.apply_reply(reply, prefs, backend, wake);
                    } else {
                        self.on_unverified();
                        self.pending_refresh = true;
                    }
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Empty) => {}
                Err(codenomad_client::TryRecvError::Closed) => {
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

    fn apply_status(&mut self, status: TelegramStatus, clear_action_error: bool) {
        let keep_code = status.configured
            && self.pairing_code.as_ref().is_some_and(|(_, exp)| {
                status
                    .active_pairing
                    .as_ref()
                    .is_some_and(|active| active.expires_at == *exp)
            });
        if !keep_code {
            self.pairing_code = None;
        }
        if let Some(super::Confirm::UnpairChat(id)) = self.confirm
            && !status.paired_chats.iter().any(|c| c.chat_id == id)
        {
            self.confirm = None;
        }
        if self
            .test_sent_for
            .as_ref()
            .is_some_and(|dest| !dest.matches_status(&status))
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
        reply: Reply,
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
            Reply::Status(Err(telegram::Error::Forbidden | telegram::Error::NotFound), _) => {
                self.hidden_unavailable = true;
                self.status = None;
                self.direct_threads.clear();
                self.selected_thread_id = None;
                self.status_verified = false;
                self.pairing_code = None;
                self.test_sent_for = None;
                self.error = None;
                self.read_error = None;
                self.wipe_token_field();
            }
            Reply::Status(Err(err), _) => {
                self.status_verified = false;
                self.read_error = Some(error_key_for_action(err));
            }
            Reply::Updated(Ok(status), had_token) => {
                if had_token {
                    self.wipe_token_field();
                    self.token_form_open = false;
                    self.disclosure_override = Some(true);
                    self.pending_refresh = true;
                }
                self.reconcile_selected_thread(&status);
                self.apply_status(status, true);
            }
            Reply::Updated(Err(err), had_token) => {
                let key = error_key_for_config(err, had_token);
                if had_token {
                    self.token_error = Some(key);
                } else {
                    self.error = Some(key);
                }
                self.pending_refresh = true;
            }
            Reply::Deleted(Ok(())) => {
                self.wipe_token_field();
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
                self.error = Some(error_key_for_action(err));
                self.pending_refresh = true;
            }
            Reply::Paired(Ok(challenge)) => {
                self.pairing_code = Some((challenge.code, challenge.expires_at));
                self.disclosure_override = Some(true);
                self.reconcile_selected_thread(&challenge.status);
                self.apply_status(challenge.status, true);
            }
            Reply::Paired(Err(err)) => {
                self.error = Some(error_key_for_action(err));
                self.pending_refresh = true;
            }
            Reply::PairingCancelled(Ok(())) => {
                self.pairing_code = None;
                if let Some(status) = &mut self.status {
                    status.active_pairing = None;
                }
                self.error = None;
                self.read_error = None;
                if let Some(backend) = backend {
                    self.refresh(prefs, backend, wake);
                }
            }
            Reply::PairingCancelled(Err(err)) => {
                self.error = Some(error_key_for_action(err));
                self.pending_refresh = true;
            }
            Reply::Unpaired(Ok(status)) => {
                self.confirm = None;
                self.token_form_open = false;
                self.wipe_token_field();
                self.reconcile_selected_thread(&status);
                self.apply_status(status, true);
            }
            Reply::Unpaired(Err(err)) => {
                self.error = Some(error_key_for_action(err));
                self.pending_refresh = true;
            }
            Reply::BindingUpdated(Ok(status)) => {
                self.reconcile_selected_thread(&status);
                self.apply_status(status, true);
            }
            Reply::BindingUpdated(Err(err)) => {
                self.error = Some(error_key_for_action(err));
                self.pending_refresh = true;
            }
            Reply::TestSent(Ok(resp), thread_id) => {
                self.error = None;
                let dest = super::TestedDestination {
                    bot_id: self.status.as_ref().and_then(|s| s.bot_id),
                    thread_id,
                    chat_id: resp.chat_id,
                    message_thread_id: resp.message_thread_id,
                };
                self.test_sent_for = self
                    .status
                    .as_ref()
                    .is_some_and(|status| dest.matches_status(status))
                    .then_some(dest);
            }
            Reply::TestSent(Err(err), _) => {
                self.test_sent_for = None;
                self.error = Some(error_key_for_action(err));
                self.pending_refresh = true;
            }
            Reply::Stale => {
                self.on_unverified();
                self.pending_refresh = true;
            }
        }
    }

    fn reconcile_selected_thread(&mut self, status: &TelegramStatus) {
        let is_unbound = |id: &str| !status.bindings.iter().any(|b| b.thread_id == id);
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
