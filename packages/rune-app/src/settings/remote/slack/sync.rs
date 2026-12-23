//! Async read/write reconciliation and SSE live refresh for the Slack bridge card.
use super::{
    Action, Confirm, Reply, SlackBridge, TestedDestination, error_key_for_action,
    error_key_for_config,
};
use crate::{
    backend::Backend,
    platform,
    settings::{
        Preferences,
        remote::bridge_common::{BridgeFlightGuard, can_read},
    },
};
use codenomad_client::{
    bounded, direct,
    slack::{self, SlackStatus, UpdateConfigRequest},
};
use rune::Waker;

#[cfg(mobile)]
fn is_uncertain_write_reply(reply: &Reply) -> bool {
    matches!(
        reply,
        Reply::Stale
            | Reply::Updated(Err(slack::Error::Unavailable), _)
            | Reply::Deleted(Err(slack::Error::Unavailable))
            | Reply::Paired(Err(slack::Error::Unavailable))
            | Reply::PairingCancelled(Err(slack::Error::Unavailable))
            | Reply::Unpaired(Err(slack::Error::Unavailable))
            | Reply::BindingUpdated(Err(slack::Error::Unavailable))
    )
}

impl SlackBridge {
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

    pub(super) fn submit_tokens(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker) {
        if self.has_write_in_flight()
            || self.read_flight.is_some()
            || !self.status_verified
            || self.needs_read
            || !self.matches_backend(prefs, backend)
        {
            return;
        }
        let configured = self.status.as_ref().is_some_and(|s| s.configured);
        let bot = self.bot_token.text.trim().to_owned();
        let app = self.app_token.text.trim().to_owned();
        if (!configured && (bot.is_empty() || app.is_empty()))
            || (configured && bot.is_empty() && app.is_empty())
        {
            self.token_error = Some("remoteControl.slack.error.invalidTokens");
            return;
        }
        self.token_error = None;
        self.start(
            prefs,
            backend,
            wake,
            Action::UpdateConfig(UpdateConfigRequest {
                bot_token: (!bot.is_empty()).then_some(bot),
                app_token: (!app.is_empty()).then_some(app),
                enabled: (!configured).then_some(true),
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
            self.default_channel_open = false;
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
                    let status = slack::status(&backend).await;
                    let threads = match &status {
                        Ok(s) if s.configured => direct::list_threads(&backend).await.ok(),
                        Ok(_) => Some(Vec::new()),
                        Err(_) => None,
                    };
                    if !guard.attest().await {
                        return Reply::Stale;
                    }
                    Reply::Status(status, threads)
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
                let raw = if !guard.prepare_write().await {
                    Reply::Stale
                } else {
                    match action {
                        Action::Refresh => Reply::Stale,
                        Action::UpdateConfig(req) => {
                            let had_tokens = req.bot_token.is_some() || req.app_token.is_some();
                            Reply::Updated(slack::update_config(&backend, &req).await, had_tokens)
                        }
                        Action::DeleteConfig => {
                            Reply::Deleted(slack::delete_config(&backend).await)
                        }
                        Action::CreatePairing => {
                            Reply::Paired(slack::create_pairing(&backend).await)
                        }
                        Action::CancelPairing => {
                            Reply::PairingCancelled(slack::cancel_pairing(&backend).await)
                        }
                        Action::UnpairChannel(channel_id) => {
                            Reply::Unpaired(slack::unpair_channel(&backend, &channel_id).await)
                        }
                        Action::SetBinding { thread_id, request } => Reply::BindingUpdated(
                            slack::set_binding(&backend, &thread_id, &request).await,
                        ),
                        Action::RemoveBinding(thread_id) => {
                            Reply::BindingUpdated(slack::remove_binding(&backend, &thread_id).await)
                        }
                        Action::SendTest(req) => {
                            let thread_id = req.thread_id.clone();
                            Reply::TestSent(slack::send_test(&backend, &req).await, thread_id)
                        }
                    }
                };
                let reply = if guard.attest().await {
                    raw
                } else {
                    Reply::Stale
                };
                if tx.send(reply).await.is_ok() {
                    wake();
                }
            });
        }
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
            let _ = prefs.take_slack_dirty();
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
        if prefs.take_slack_dirty() && !self.hidden_unavailable {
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
                    self.error = Some("remoteControl.slack.error.actionFailed");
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
                        self.read_error = Some(error_key_for_action(slack::Error::Unavailable));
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

    fn apply_status(&mut self, status: SlackStatus, clear_action_error: bool) {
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
        if let Some(Confirm::UnpairChannel(id)) = &self.confirm
            && !status.paired_channels.iter().any(|c| c.channel_id == *id)
        {
            self.confirm = None;
        }
        let was_configured = self.status.as_ref().is_some_and(|s| s.configured);
        if was_configured && !status.configured {
            self.advanced_open = false;
            self.token_form_open = false;
            self.confirm = None;
            self.wipe_token_fields();
        } else if !self.advanced_open && status.configured && status.last_error.is_none() {
            self.token_form_open = false;
            self.wipe_token_fields();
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
            Reply::Status(Err(slack::Error::Forbidden | slack::Error::NotFound), _) => {
                self.hidden_unavailable = true;
                self.status = None;
                self.direct_threads.clear();
                self.selected_thread_id = None;
                self.status_verified = false;
                self.pairing_code = None;
                self.test_sent_for = None;
                self.error = None;
                self.read_error = None;
                self.wipe_token_fields();
            }
            Reply::Status(Err(err), _) => {
                self.status_verified = false;
                self.read_error = Some(error_key_for_action(err));
            }
            Reply::Updated(Ok(status), had_tokens) => {
                if had_tokens {
                    self.wipe_token_fields();
                    self.token_form_open = false;
                    self.disclosure_override = Some(true);
                    self.pending_refresh = true;
                }
                self.reconcile_selected_thread(&status);
                self.apply_status(status, true);
            }
            Reply::Updated(Err(err), had_tokens) => {
                let key = error_key_for_config(err, had_tokens);
                if had_tokens {
                    self.token_error = Some(key);
                } else {
                    self.error = Some(key);
                }
                self.pending_refresh = true;
            }
            Reply::Deleted(Ok(())) => {
                self.wipe_token_fields();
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
                self.wipe_token_fields();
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
                let dest = TestedDestination {
                    bot_id: self.status.as_ref().and_then(|s| s.bot_id.clone()),
                    team_id: self.status.as_ref().and_then(|s| s.team_id.clone()),
                    thread_id,
                    channel_id: resp.channel_id,
                    thread_ts: resp.thread_ts,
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

    fn reconcile_selected_thread(&mut self, status: &SlackStatus) {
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
