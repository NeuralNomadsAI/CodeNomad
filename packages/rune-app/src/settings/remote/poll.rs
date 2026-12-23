//! State polling and reply reconciliation for Settings -> Remote Access.
use super::{
    Action, CONNECTING_POLL_DELAY, ErrorText, Mutation, MutationOutcome, Remote, Reply,
    recheck_timer,
};
use crate::settings::{Preferences, opencode::remote::ServersSupport};
use codenomad_client::TryRecvError;
use rune::Waker;

impl Remote {
    pub(in crate::settings) fn poll_with_servers(
        &mut self,
        prefs: &Preferences,
        servers_support: ServersSupport,
        wake: &Waker,
    ) -> bool {
        self.poll_control(prefs, servers_support, wake) | self.poll_bridges(prefs, wake)
    }

    /// Polls only the Telegram, Discord and Slack cards, for clients without host controls.
    pub(in crate::settings) fn poll_bridges(&mut self, prefs: &Preferences, wake: &Waker) -> bool {
        let backend_owned = self.active_backend(prefs).cloned();
        let backend = backend_owned.as_ref();
        let saved = !self.server.is_local();
        if saved {
            // These events come from this window's own server, not the selected one.
            prefs.take_telegram_dirty();
            prefs.take_discord_dirty();
            prefs.take_slack_dirty();
        }
        let mut changed = self.telegram.poll(prefs, backend, wake);
        changed |= self.discord.poll(prefs, backend, wake);
        changed |= self.slack.poll(prefs, backend, wake);

        // A saved server sends this window no events: recheck until the code is redeemed.
        let waiting = [
            self.telegram.awaits_pairing(),
            self.discord.awaits_pairing(),
            self.slack.awaits_pairing(),
        ];
        let Some(backend) = backend.filter(|_| saved && waiting.contains(&true)) else {
            self.bridge_recheck = None;
            return changed;
        };
        let Some((_, timer)) = &self.bridge_recheck else {
            self.bridge_recheck = Some(recheck_timer(CONNECTING_POLL_DELAY, wake));
            return changed;
        };
        if timer.try_recv().is_ok() {
            self.bridge_recheck = None;
            if waiting[0] {
                self.telegram.refresh(prefs, backend, wake);
            }
            if waiting[1] {
                self.discord.refresh(prefs, backend, wake);
            }
            if waiting[2] {
                self.slack.refresh(prefs, backend, wake);
            }
            changed = true;
        }
        changed
    }

    fn poll_control(
        &mut self,
        prefs: &Preferences,
        servers_support: ServersSupport,
        wake: &Waker,
    ) -> bool {
        let mut changed = self.server.sync(prefs, servers_support, wake);
        let is_local = self.server.is_local();
        let backend_owned = self.active_backend(prefs).cloned();
        let backend = backend_owned.as_ref();
        let owner = backend.map(|backend| backend.client_id.as_str());
        let drop_gen = backend.map(|b| b.client.drop_generation());
        let stream_drop_epoch = backend.map(|b| b.client.stream_drop_epoch());
        let server = backend.and_then(|b| b.client.server_identity());
        let auth_gen = prefs
            .authority_handle()
            .load(std::sync::atomic::Ordering::SeqCst);
        if self.owner.as_deref() != owner {
            self.close();
            if let Some(start) = &self.starting
                && !backend.is_some_and(|b| Self::stamp_matches(prefs, b, &start.flight.0))
            {
                self.detach_active_mutation();
            }
            self.owner = owner.map(str::to_owned);
            self.owner_server = server.map(str::to_owned);
            self.owner_drop_gen = drop_gen;
            self.owner_stream_drop_epoch = stream_drop_epoch;
            self.owner_auth_gen = auth_gen;
            if let Some(backend) = backend {
                self.detached_mutations.retain(|(id, saved, _)| {
                    *id == backend.client_id || (server.is_some() && saved.as_deref() == server)
                });
                self.drain_detached_mutations();
                self.start(prefs, backend, wake, Action::Refresh { explicit: false });
                if is_local {
                    self.direct.poll(prefs, Some(backend), wake);
                }
            }
            return true;
        }
        if let Some(backend) = backend
            && (self.owner_drop_gen != drop_gen
                || self.owner_stream_drop_epoch != stream_drop_epoch
                || self.owner_server.as_deref() != server
                || self.owner_auth_gen != auth_gen)
        {
            self.detach_active_mutation();
            self.flight = None;
            self.recheck = None;
            self.consecutive_poll_errors = 0;
            self.snapshot_verified = false;
            self.devices_verified = false;
            if let Some((_, devices)) = &mut self.snapshot {
                *devices = None;
            }
            self.needs_read = true;
            self.clear_pairing();
            self.direct_origin_open = false;
            if self.owner_server.as_deref() != server {
                self.direct_origin = None;
            }
            self.owner_server = server.map(str::to_owned);
            self.owner_drop_gen = drop_gen;
            self.owner_stream_drop_epoch = stream_drop_epoch;
            self.owner_auth_gen = auth_gen;
            if is_local {
                self.direct.on_unverified();
            }
            self.start(prefs, backend, wake, Action::Refresh { explicit: false });
            if is_local {
                self.direct.refresh(prefs, backend, wake);
            }
            changed = true;
        }
        if self.drain_detached_mutations() {
            self.pending_refresh = true;
            changed = true;
        }
        if self.pending_refresh
            && self.flight.is_none()
            && let Some(backend) = backend
        {
            self.pending_refresh = false;
            self.start(prefs, backend, wake, Action::Refresh { explicit: false });
            changed = true;
        }
        if is_local {
            changed |= self.direct.poll(prefs, backend, wake);
        }
        changed |= self.copy.poll();
        let expired = self
            .pairing
            .as_ref()
            .is_some_and(|active| active.pairing.remaining().is_zero());
        if expired {
            self.clear_pairing();
            changed = true;
        }
        if !self.direct_origin_open
            && self.rename_draft.is_none()
            && let Some((_, timer)) = &self.recheck
            && timer.try_recv().is_ok()
        {
            self.recheck = None;
            if self.flight.is_none()
                && let Some(backend) = backend
            {
                self.start(prefs, backend, wake, Action::Refresh { explicit: false });
                changed = true;
            }
        }
        let is_start = self.starting.as_ref().is_some_and(|start| {
            let rx = &start.flight.2;
            self.flight.is_none() || !rx.is_empty() || rx.is_closed()
        });
        if is_start {
            // A completed Start supersedes any refresh begun while it was connecting.
            self.flight = None;
        }
        let slot = if is_start {
            self.starting.as_ref().map(|start| &start.flight)
        } else {
            self.flight.as_ref()
        };
        let Some((flight_stamp, _, flight)) = slot else {
            return changed;
        };
        let result = match flight.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Closed) => {
                self.flight = None;
                self.start_pairing = None;
                if is_start {
                    self.starting = None;
                }
                self.snapshot_verified = false;
                self.devices_verified = false;
                self.needs_read = true;
                self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                self.error = Some(ErrorText::Key("remoteControl.state.error"));
                self.sync_status_poll(wake);
                return true;
            }
            Err(TryRecvError::Empty) => return changed,
        };
        let flight_stamp = flight_stamp.clone();
        if is_start {
            self.starting = None;
        } else {
            self.flight = None;
        }
        let current_flight = backend.is_some_and(|b| {
            self.matches_backend(prefs, b) && Self::stamp_matches(prefs, b, &flight_stamp)
        });
        match result {
            Reply::Snapshot(Ok(read), revoke_err) => {
                if !read.verified || !current_flight {
                    self.start_pairing = None;
                    self.snapshot_verified = false;
                    self.devices_verified = false;
                    self.needs_read = true;
                    self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                    self.clear_pairing();
                    self.error = Some(ErrorText::Key("remoteControl.state.error"));
                    self.sync_status_poll(wake);
                    return true;
                }
                self.consecutive_poll_errors = 0;
                match self.unconfirmed.as_mut() {
                    Some(Mutation::Revoke(id, stored)) if revoke_err.is_some() => {
                        let err = revoke_err.unwrap();
                        let err_text = ErrorText::from_remote(err, "remoteControl.state.error");
                        *stored = Some(err_text.clone());
                        self.mutation_error = Some((MutationOutcome::Revoke(id.clone()), err_text));
                    }
                    Some(Mutation::Rename(id, expected, stored)) if revoke_err.is_some() => {
                        let err = revoke_err.unwrap();
                        let err_text = ErrorText::from_remote(err, "remoteControl.state.error");
                        *stored = Some(err_text.clone());
                        self.mutation_error = Some((
                            MutationOutcome::Rename(id.clone(), expected.clone()),
                            err_text,
                        ));
                    }
                    _ => {}
                }
                let status = read.status;
                let devices = if !status.manageable {
                    None
                } else if read.devices_error.is_some() {
                    self.devices_verified
                        .then(|| self.snapshot.as_ref().and_then(|(_, d)| d.clone()))
                        .flatten()
                } else {
                    read.devices
                };
                self.devices_verified =
                    !status.manageable || (read.devices_error.is_none() && devices.is_some());
                self.needs_read = matches!(
                    self.unconfirmed,
                    Some(Mutation::Revoke(_, _) | Mutation::Rename(_, _, _))
                ) && (read.devices_error.is_some() || devices.is_none());
                self.snapshot_verified = !self.needs_read;
                #[cfg(mobile)]
                if self.snapshot_verified && self.devices_verified {
                    self.suspended_unconfirmed =
                        !self.detached_mutations.is_empty() || self.pending_refresh;
                }
                if self.needs_read {
                    let stored = self
                        .mutation_error
                        .as_ref()
                        .map(|(_, e)| e.clone())
                        .or_else(|| match &self.unconfirmed {
                            Some(Mutation::Revoke(_, err) | Mutation::Rename(_, _, err)) => {
                                err.clone()
                            }
                            _ => None,
                        });
                    self.error = stored
                        .clone()
                        .filter(|err| matches!(err, ErrorText::Raw(_)))
                        .or_else(|| {
                            read.devices_error
                                .map(|err| ErrorText::from_remote(err, "remoteControl.state.error"))
                        })
                        .or(stored)
                        .or(Some(ErrorText::Key("remoteControl.state.error")));
                } else {
                    if let Some(mutation) = self.unconfirmed.take() {
                        let outcome = mutation.outcome();
                        if outcome.confirmed(
                            &status,
                            devices.as_deref(),
                            read.devices_error.is_some(),
                        ) {
                            if let Mutation::Rename(id, _, _) = &mutation
                                && self
                                    .rename_draft
                                    .as_ref()
                                    .is_some_and(|(draft_id, _)| draft_id == id)
                            {
                                self.rename_draft = None;
                            }
                        } else if self.mutation_error.is_none() {
                            let err_text = match mutation {
                                Mutation::Revoke(_, Some(err))
                                | Mutation::Rename(_, _, Some(err)) => err,
                                _ => ErrorText::Key("remoteControl.state.error"),
                            };
                            self.mutation_error = Some((outcome, err_text));
                        }
                    }
                    if let Some((outcome, err)) = &self.mutation_error
                        && (self.explicit_refresh || !matches!(err, ErrorText::Raw(_)))
                        && (outcome.confirmed(
                            &status,
                            devices.as_deref(),
                            read.devices_error.is_some(),
                        ) || (self.explicit_refresh
                            && read.devices_error.is_none()
                            && matches!(outcome, MutationOutcome::Rename(_, _))))
                    {
                        self.mutation_error = None;
                    }
                    self.explicit_refresh = false;
                    let explicit_mutation = self
                        .mutation_error
                        .as_ref()
                        .map(|(_, err)| err.clone())
                        .filter(|err| matches!(err, ErrorText::Raw(_)));
                    self.error = explicit_mutation
                        .or_else(|| {
                            read.devices_error
                                .map(|err| ErrorText::from_remote(err, "remoteControl.state.error"))
                        })
                        .or_else(|| self.mutation_error.as_ref().map(|(_, err)| err.clone()));
                }
                self.publish_snapshot(status, devices);
                if let Some(started) = self.start_pairing.take()
                    && self.snapshot.as_ref().is_some_and(|(status, _)| {
                        status.manageable
                            && !status.disabled_by_administrator
                            && status.enabled
                            && status.remote_url == started.status.remote_url
                            && started.pairing.id == status.tunnel_pairing_id
                    })
                {
                    self.set_pairing(started.pairing, false);
                }
            }
            Reply::Snapshot(Err(err), revoke_err) => {
                self.start_pairing = None;
                self.snapshot_verified = false;
                self.devices_verified = false;
                self.needs_read = true;
                self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                if !current_flight {
                    self.unconfirmed = None;
                    self.clear_pairing();
                    self.error = Some(ErrorText::Key("remoteControl.state.error"));
                } else {
                    match self.unconfirmed.as_mut() {
                        Some(Mutation::Revoke(id, stored)) if revoke_err.is_some() => {
                            let err = revoke_err.unwrap();
                            let err_text = ErrorText::from_remote(err, "remoteControl.state.error");
                            *stored = Some(err_text.clone());
                            self.mutation_error =
                                Some((MutationOutcome::Revoke(id.clone()), err_text));
                        }
                        Some(Mutation::Rename(id, expected, stored)) if revoke_err.is_some() => {
                            let err = revoke_err.unwrap();
                            let err_text = ErrorText::from_remote(err, "remoteControl.state.error");
                            *stored = Some(err_text.clone());
                            self.mutation_error = Some((
                                MutationOutcome::Rename(id.clone(), expected.clone()),
                                err_text,
                            ));
                        }
                        _ => {}
                    }
                    let stored = self.mutation_error.as_ref().map(|(_, err)| err.clone());
                    self.error = stored
                        .filter(|err| matches!(err, ErrorText::Raw(_)))
                        .or_else(|| Some(ErrorText::from_remote(err, "remoteControl.state.error")));
                }
            }
            Reply::Started(Ok(started)) => {
                self.unconfirmed = None;
                self.mutation_error = None;
                if !current_flight {
                    self.snapshot_verified = false;
                    self.devices_verified = false;
                    self.needs_read = true;
                    self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                    self.clear_pairing();
                    self.error = Some(ErrorText::Key("remoteControl.state.error"));
                } else if let Some(backend) = backend {
                    self.consecutive_poll_errors = 0;
                    // A Stop in another window may have invalidated the Start receipt.
                    self.start_pairing = Some(started);
                    self.start(prefs, backend, wake, Action::Refresh { explicit: false });
                }
            }
            Reply::Started(Err(err)) => {
                self.unconfirmed = Some(Mutation::Start);
                self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                let err_text = if current_flight {
                    ErrorText::from_remote(err, "remoteControl.state.error")
                } else {
                    ErrorText::Key("remoteControl.state.error")
                };
                if current_flight {
                    self.mutation_error = Some((MutationOutcome::Start, err_text.clone()));
                }
                self.error = Some(err_text);
                if let Some(backend) = backend.filter(|b| self.matches_backend(prefs, b)) {
                    self.start(prefs, backend, wake, Action::Refresh { explicit: false });
                } else {
                    self.unconfirmed = None;
                    self.snapshot_verified = false;
                    self.devices_verified = false;
                    self.needs_read = true;
                    self.clear_pairing();
                }
            }
            Reply::Status(Ok(status)) => {
                let mutation = self.unconfirmed.take();
                self.mutation_error = None;
                if !current_flight {
                    self.snapshot_verified = false;
                    self.devices_verified = false;
                    self.needs_read = true;
                    self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                    self.clear_pairing();
                    self.error = Some(ErrorText::Key("remoteControl.state.error"));
                } else {
                    self.consecutive_poll_errors = 0;
                    self.needs_read = false;
                    self.snapshot_verified = true;
                    self.error = None;
                    if matches!(mutation, Some(Mutation::Stop))
                        && self.pairing.as_ref().is_some_and(|p| !p.direct)
                    {
                        self.clear_pairing();
                    }
                    let devices = if status.manageable {
                        self.snapshot.as_ref().and_then(|(_, d)| d.clone())
                    } else {
                        self.devices_verified = true;
                        None
                    };
                    self.publish_snapshot(status, devices);
                }
            }
            Reply::Status(Err(err)) => {
                self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                let err_text = if current_flight {
                    ErrorText::from_remote(err, "remoteControl.state.error")
                } else {
                    ErrorText::Key("remoteControl.state.error")
                };
                if current_flight
                    && let Some(outcome) = self.unconfirmed.as_ref().map(Mutation::outcome)
                {
                    self.mutation_error = Some((outcome, err_text.clone()));
                }
                self.error = Some(err_text);
                if let Some(backend) = backend.filter(|b| self.matches_backend(prefs, b)) {
                    self.start(prefs, backend, wake, Action::Refresh { explicit: false });
                } else {
                    self.unconfirmed = None;
                    self.snapshot_verified = false;
                    self.devices_verified = false;
                    self.needs_read = true;
                    self.clear_pairing();
                }
            }
            Reply::Pairing(Ok((pairing, direct))) => {
                self.unconfirmed = None;
                self.mutation_error = None;
                if !current_flight {
                    self.snapshot_verified = false;
                    self.devices_verified = false;
                    self.needs_read = true;
                    self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                    self.clear_pairing();
                    self.error = Some(ErrorText::Key("remoteControl.state.error"));
                } else {
                    self.consecutive_poll_errors = 0;
                    self.needs_read = false;
                    self.snapshot_verified = true;
                    self.error = None;
                    self.set_pairing(pairing, direct);
                }
            }
            Reply::Pairing(Err(err)) => {
                self.consecutive_poll_errors = self.consecutive_poll_errors.saturating_add(1);
                let err_text = if current_flight {
                    ErrorText::from_remote(err, "remoteControl.state.error")
                } else {
                    ErrorText::Key("remoteControl.state.error")
                };
                if current_flight {
                    self.mutation_error = Some((MutationOutcome::Pair, err_text.clone()));
                }
                self.error = Some(err_text);
                if let Some(backend) = backend.filter(|b| self.matches_backend(prefs, b)) {
                    self.start(prefs, backend, wake, Action::Refresh { explicit: false });
                } else {
                    self.unconfirmed = None;
                    self.snapshot_verified = false;
                    self.devices_verified = false;
                    self.needs_read = true;
                    self.clear_pairing();
                }
            }
        }
        if self.pending_refresh
            && self.flight.is_none()
            && let Some(backend) = backend.filter(|b| self.matches_backend(prefs, b))
        {
            self.pending_refresh = false;
            self.start(prefs, backend, wake, Action::Refresh { explicit: false });
        }
        self.sync_status_poll(wake);
        true
    }
}
