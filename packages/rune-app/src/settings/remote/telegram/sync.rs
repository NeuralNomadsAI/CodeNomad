//! Async read/write reconciliation and SSE live refresh for the Telegram bridge card.
use super::{Action, Reply, TelegramBridge, error_key_for_action, error_key_for_config};
use crate::{backend::Backend, platform, settings::Preferences};
use codenomad_client::{
    bounded,
    telegram::{self, TelegramStatus, UpdateConfigRequest},
};
use rune::Waker;
use std::sync::atomic::Ordering;

impl TelegramBridge {
    pub fn refresh(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker) {
        if self.read_flight.is_some() || self.write_flight.is_some() {
            self.pending_refresh = true;
            return;
        }
        self.pending_refresh = false;
        self.start(prefs, backend, wake, Action::Refresh);
    }

    pub fn explicit_refresh(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker) {
        self.error = None;
        self.read_error = None;
        self.refresh(prefs, backend, wake);
    }

    pub(super) fn submit_token(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker) {
        let token = self.token.text.trim().to_owned();
        if token.is_empty() {
            self.token_error = Some("remoteControl.telegram.error.invalidToken");
            return;
        }
        self.token_error = None;
        self.start(
            prefs,
            backend,
            wake,
            Action::UpdateConfig(UpdateConfigRequest {
                bot_token: Some(token),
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
            if self.read_flight.is_some() || self.write_flight.is_some() {
                self.pending_refresh = true;
                return;
            }
        } else if self.write_flight.is_some() {
            return;
        } else {
            self.read_flight = None;
            self.confirm = None;
            self.default_chat_open = false;
            self.error = None;
        }
        let stamp = Self::current_stamp(prefs, backend);
        self.owner = Some(stamp.0.clone());
        self.owner_server = stamp.1.clone();
        self.owner_drop_gen = Some(stamp.2);
        self.owner_stream_drop_epoch = Some(stamp.3);
        self.owner_auth_gen = stamp.4;

        let expected_server = stamp.1.clone();
        let prepared_gen = stamp.2;
        let prepared_stream_epoch = stamp.3;
        let prefs_auth = prefs.authority_handle();
        let prefs_gen = stamp.4;
        let (out, rx) = bounded(1);
        let cancel_rx = if is_read {
            let (cancel, cancelled) = bounded(1);
            self.read_flight = Some((stamp, cancel, rx));
            Some(cancelled)
        } else {
            self.write_flight = Some((stamp, rx));
            None
        };
        let (backend, wake) = (backend.clone(), wake.clone());
        platform::spawn(async move {
            let still_ok = || {
                prefs_auth.load(Ordering::SeqCst) == prefs_gen
                    && backend.client.drop_generation() == prepared_gen
                    && backend.client.stream_drop_epoch() == prepared_stream_epoch
                    && crate::settings::ServerOwner::backend_verified(&backend)
                    && expected_server
                        .as_deref()
                        .is_none_or(|id| backend.client.server_identity() == Some(id))
            };
            let task = async {
                let pre_ok = still_ok()
                    && (!backend.client.tracks_server_attestation()
                        || backend.attest_server().await.is_ok())
                    && still_ok();
                if !pre_ok {
                    return match action {
                        Action::Refresh => Reply::Status(Err(telegram::Error::Unavailable)),
                        Action::UpdateConfig(req) => Reply::Updated(
                            Err(telegram::Error::Unavailable),
                            req.bot_token.is_some(),
                        ),
                        Action::DeleteConfig => Reply::Deleted(Err(telegram::Error::Unavailable)),
                        Action::CreatePairing => Reply::Paired(Err(telegram::Error::Unavailable)),
                        Action::CancelPairing => {
                            Reply::PairingCancelled(Err(telegram::Error::Unavailable))
                        }
                        Action::UnpairChat(_) => Reply::Unpaired(Err(telegram::Error::Unavailable)),
                    };
                }
                let raw = match action {
                    Action::Refresh => Reply::Status(telegram::status(&backend).await),
                    Action::UpdateConfig(req) => {
                        let had_token = req.bot_token.is_some();
                        Reply::Updated(telegram::update_config(&backend, &req).await, had_token)
                    }
                    Action::DeleteConfig => Reply::Deleted(telegram::delete_config(&backend).await),
                    Action::CreatePairing => {
                        Reply::Paired(telegram::create_pairing(&backend).await)
                    }
                    Action::CancelPairing => {
                        Reply::PairingCancelled(telegram::cancel_pairing(&backend).await)
                    }
                    Action::UnpairChat(id) => {
                        Reply::Unpaired(telegram::unpair_chat(&backend, id).await)
                    }
                };
                if !still_ok() {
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

    pub fn poll(&mut self, prefs: &Preferences, backend: Option<&Backend>, wake: &Waker) -> bool {
        let owner = backend.map(|b| b.client_id.as_str());
        if self.owner.as_deref() != owner {
            self.close();
            self.owner = owner.map(str::to_owned);
            if let Some(backend) = backend {
                self.refresh(prefs, backend, wake);
            }
            return true;
        }
        let mut changed = self.copy.poll();
        if let Some(backend) = backend
            && (self.status_verified || self.hidden_unavailable)
            && !self.matches_backend(prefs, backend)
        {
            self.on_unverified();
            self.refresh(prefs, backend, wake);
            changed = true;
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
                        self.apply_reply(reply, prefs, backend, wake);
                    } else {
                        self.on_unverified();
                        self.pending_refresh = true;
                    }
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Empty) => {}
                Err(codenomad_client::TryRecvError::Closed) => {
                    self.write_flight = None;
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
                    if valid {
                        self.apply_reply(reply, prefs, backend, wake);
                    } else {
                        self.on_unverified();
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
        self.hidden_unavailable = false;
        self.status = Some(status);
        self.status_verified = true;
        self.needs_read = false;
        self.read_error = None;
        if clear_action_error {
            self.error = None;
        }
        #[cfg(mobile)]
        {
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
            Reply::Status(Ok(status)) => self.apply_status(status, false),
            Reply::Status(Err(telegram::Error::Forbidden | telegram::Error::NotFound)) => {
                self.hidden_unavailable = true;
                self.status = None;
                self.status_verified = false;
                self.pairing_code = None;
                self.error = None;
                self.read_error = None;
                self.wipe_token_field();
            }
            Reply::Status(Err(err)) => {
                self.status_verified = false;
                self.read_error = Some(error_key_for_action(err));
            }
            Reply::Updated(Ok(status), had_token) => {
                if had_token {
                    self.wipe_token_field();
                    self.token_form_open = false;
                    self.disclosure_override = Some(true);
                }
                self.apply_status(status, true);
            }
            Reply::Updated(Err(err), had_token) => {
                let key = error_key_for_config(err);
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
                self.pairing_code = None;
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
                self.apply_status(challenge.status, true);
            }
            Reply::Paired(Err(err)) => {
                self.error = Some(error_key_for_action(err));
                self.pending_refresh = true;
            }
            Reply::PairingCancelled(Ok(())) => {
                self.pairing_code = None;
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
                self.apply_status(status, true);
            }
            Reply::Unpaired(Err(err)) => {
                self.error = Some(error_key_for_action(err));
                self.pending_refresh = true;
            }
            Reply::Stale => {
                self.on_unverified();
                self.pending_refresh = true;
            }
        }
    }
}
