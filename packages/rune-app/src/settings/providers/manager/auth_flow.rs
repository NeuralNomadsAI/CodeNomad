use super::{AuthFlightOutcome, AuthHandover, AuthStage, ErrorCopy, Manager, POLL_INTERVAL_S};
use crate::{
    platform,
    settings::providers::{Catalog, Target, form},
};
use codenomad_client::{
    bounded,
    settings::provider_auth::{
        self, AttemptPoll, AuthError, AuthMethod, OAuthMode, build_form_answer, is_http_url,
    },
};
use rune::{Tx, Waker};
use std::sync::{Arc, Mutex};

impl Manager {
    pub(super) fn poll_auth_flight(&mut self, now: f64, tx: &mut Tx) -> bool {
        let outcome = {
            let Some((_, _, handover)) = &self.auth_flight else {
                return false;
            };
            let mut slot = handover.lock().unwrap();
            if !matches!(*slot, AuthHandover::Ready(_)) {
                return false;
            }
            match std::mem::replace(&mut *slot, AuthHandover::Cancelled) {
                AuthHandover::Ready(out) => out,
                _ => return false,
            }
        };
        let (seq, _, _) = self.auth_flight.take().unwrap();
        let Some(flow) = &mut self.connect else {
            return true;
        };
        if flow.operation_seq != seq {
            return true;
        }
        match outcome {
            AuthFlightOutcome::Done => {
                flow.oauth = None;
                self.close_connect_modal(tx);
                self.request_refresh();
            }
            AuthFlightOutcome::OAuthStarted(attempt) => {
                let auto = attempt.mode == OAuthMode::Auto;
                let has_url = is_http_url(&attempt.url);
                #[cfg(target_arch = "wasm32")]
                {
                    if has_url {
                        if let Some(popup) = flow.pending_popup.take() {
                            if !popup.closed().unwrap_or(true)
                                && popup.location().set_href(&attempt.url).is_ok()
                            {
                                flow.pending_url_launch = false;
                                flow.launch_blocked = false;
                            } else {
                                if !popup.closed().unwrap_or(true) {
                                    let _ = popup.close();
                                }
                                flow.pending_url_launch = false;
                                flow.launch_blocked = true;
                            }
                        } else {
                            flow.pending_url_launch = false;
                            flow.launch_blocked = true;
                        }
                    } else {
                        flow.close_pending_popup();
                        flow.pending_url_launch = false;
                        flow.launch_blocked = true;
                    }
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    flow.pending_url_launch = has_url;
                    flow.launch_blocked = !has_url;
                }
                flow.oauth = Some(attempt);
                flow.link_copied = false;
                flow.error = None;
                if auto {
                    flow.stage = AuthStage::Waiting;
                    flow.next_poll_at = Some(now);
                } else {
                    flow.stage = AuthStage::Code;
                    flow.next_poll_at = None;
                }
            }
            AuthFlightOutcome::CommandStarted(attempt_id) => {
                flow.close_pending_popup();
                flow.command_attempt = Some(attempt_id);
                flow.command_status = None;
                flow.error = None;
                flow.stage = AuthStage::Waiting;
                flow.next_poll_at = Some(now);
            }
            AuthFlightOutcome::Failed(err) => {
                flow.close_pending_popup();
                let was_code = flow
                    .oauth
                    .as_ref()
                    .is_some_and(|a| a.mode == OAuthMode::Code);
                flow.error = Some(auth_error_copy(err));
                flow.stage = if was_code {
                    AuthStage::Code
                } else {
                    AuthStage::Error
                };
            }
        }
        true
    }

    pub(super) fn poll_attempt_flight(&mut self, now: f64, tx: &mut Tx) -> bool {
        let Some((_, _, rx)) = &self.poll_flight else {
            return false;
        };
        let outcome = match rx.try_recv() {
            Ok(out) => Some(out),
            Err(codenomad_client::TryRecvError::Closed) => Some(Err(AuthError::Failed)),
            Err(codenomad_client::TryRecvError::Empty) => None,
        };
        let Some(outcome) = outcome else {
            return false;
        };
        let (seq, _, _) = self.poll_flight.take().unwrap();
        let Some(flow) = &mut self.connect else {
            return true;
        };
        if flow.operation_seq != seq || flow.stage != AuthStage::Waiting {
            return true;
        }
        match outcome {
            Ok(AttemptPoll::Complete) => {
                // Attempt already settled on server; clear attempt IDs so close does not DELETE.
                flow.oauth = None;
                flow.command_attempt = None;
                self.close_connect_modal(tx);
                self.request_refresh();
            }
            Ok(AttemptPoll::Pending(msg)) => {
                if flow.command_attempt.is_some() {
                    flow.command_status = msg;
                }
                let next = now + POLL_INTERVAL_S;
                flow.next_poll_at = Some(next);
                tx.wake_at(next);
            }
            Ok(AttemptPoll::Failed(msg)) => {
                flow.oauth = None;
                flow.command_attempt = None;
                flow.next_poll_at = None;
                flow.error = Some(match msg {
                    Some(m) => ErrorCopy::Raw(m),
                    None => ErrorCopy::Key("settings.providers.errors.authorizationFailed"),
                });
                flow.stage = AuthStage::Error;
            }
            Ok(AttemptPoll::Expired) => {
                flow.oauth = None;
                flow.command_attempt = None;
                flow.next_poll_at = None;
                flow.error = Some(ErrorCopy::Key(
                    "settings.providers.errors.authorizationFailed",
                ));
                flow.stage = AuthStage::Error;
            }
            Err(err) => {
                // Cancel any potentially live server-side attempt before discarding its ID.
                self.cancel_remote_attempt();
                if let Some(flow) = &mut self.connect {
                    flow.oauth = None;
                    flow.command_attempt = None;
                    flow.next_poll_at = None;
                    flow.error = Some(auth_error_copy(err));
                    flow.stage = AuthStage::Error;
                }
            }
        }
        true
    }

    pub(super) fn drive_connect_flow<S: 'static>(
        &mut self,
        target: &Target,
        can_start_write: bool,
        now: f64,
        wake: &Waker,
        tx: &mut Tx,
        access: fn(&mut S) -> &mut Catalog,
    ) -> bool {
        let backend = target.backend();
        let (workspace, _) = target.location();
        let mut changed = false;

        #[cfg(target_arch = "wasm32")]
        {
            if let Some((seq, rx)) = &self.copy_flight {
                match rx.try_recv() {
                    Ok(copied) => {
                        let seq = *seq;
                        self.copy_flight = None;
                        if let Some(flow) = &mut self.connect
                            && flow.operation_seq == seq
                        {
                            flow.link_copied = copied;
                        }
                        changed = true;
                    }
                    Err(codenomad_client::TryRecvError::Closed) => {
                        self.copy_flight = None;
                        changed = true;
                    }
                    Err(codenomad_client::TryRecvError::Empty) => {}
                }
            }
            if let Some(url) = self.pending_copy.take()
                && let Some(flow) = &self.connect
            {
                let seq = flow.operation_seq;
                let (out, rx) = bounded(1);
                let wake_cl = wake.clone();
                self.copy_flight = Some((seq, rx));
                platform::diagnostics::copy(&url, move |copied| {
                    if out.try_send(copied).is_ok() {
                        wake_cl();
                    }
                });
                changed = true;
            }
        }

        let launch_url = self.connect.as_mut().and_then(|flow| {
            if flow.pending_url_launch {
                flow.pending_url_launch = false;
                flow.oauth.as_ref().map(|a| a.url.clone())
            } else {
                None
            }
        });
        if let Some(url) = launch_url {
            self.open_oauth_url(&url, tx, access);
            changed = true;
        }

        let want_submit = can_start_write
            && self.connect.as_mut().is_some_and(|flow| {
                let v = flow.pending_submit;
                flow.pending_submit = false;
                v
            });
        if want_submit {
            if self.can_submit_auth()
                && let Some(directory) = self.snapshot.as_ref().map(|s| s.directory.clone())
            {
                self.op_counter = self.op_counter.wrapping_add(1);
                let seq = self.op_counter;
                let flow = self.connect.as_mut().unwrap();
                let provider_id = flow.provider_id.clone();
                let method = flow.selected_method().cloned().unwrap();
                let effective = form::effective_answers(
                    method.form(),
                    &flow.form_answers,
                    &flow.form_edits,
                    &flow.form_touched,
                );
                flow.form_answers = effective;
                let answer = build_form_answer(method.form(), &flow.form_answers);
                let api_key = flow.api_key.text.trim().to_owned();
                flow.operation_seq = seq;
                flow.stage = AuthStage::Authorizing;
                flow.error = None;
                flow.active_directory = Some(directory.clone());
                flow.active_workspace = Some(workspace.to_owned());
                flow.active_backend = Some(backend.clone());
                let (cancel_tx, cancelled) = bounded(1);
                let handover = Arc::new(Mutex::new(AuthHandover::Pending));
                let handover_cl = handover.clone();
                let (backend_cl, ws_cl, wake_cl) =
                    (backend.clone(), workspace.to_owned(), wake.clone());
                self.auth_flight = Some((seq, cancel_tx, handover));
                #[cfg(mobile)]
                let marker_gen = crate::platform::storage::android_startup_generation();
                platform::spawn(async move {
                    if cancelled.is_closed()
                        || matches!(*handover_cl.lock().unwrap(), AuthHandover::Cancelled)
                    {
                        return;
                    }
                    #[cfg(mobile)]
                    if crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                        .await
                        .is_err()
                    {
                        let mut slot = handover_cl.lock().unwrap();
                        if !matches!(*slot, AuthHandover::Cancelled) {
                            *slot =
                                AuthHandover::Ready(AuthFlightOutcome::Failed(AuthError::Failed));
                            drop(slot);
                            wake_cl();
                        }
                        return;
                    }
                    let Some(outcome) = (match method {
                        AuthMethod::Key { .. } => platform::reads::cancellable(
                            &cancelled,
                            provider_auth::connect_key(
                                &backend_cl,
                                &ws_cl,
                                &directory,
                                &provider_id,
                                &api_key,
                                answer,
                            ),
                        )
                        .await
                        .map(|res| match res {
                            Ok(()) => AuthFlightOutcome::Done,
                            Err(err) => AuthFlightOutcome::Failed(err),
                        }),
                        AuthMethod::External { id, .. } => platform::reads::cancellable(
                            &cancelled,
                            provider_auth::connect_external(
                                &backend_cl,
                                &ws_cl,
                                &directory,
                                &provider_id,
                                &id,
                                answer,
                            ),
                        )
                        .await
                        .map(|res| match res {
                            Ok(()) => AuthFlightOutcome::Done,
                            Err(err) => AuthFlightOutcome::Failed(err),
                        }),
                        // Matches Solid's AbortSignal on OAuth/command POSTs: cancel aborts the
                        // request before response headers arrive; once headers arrive, decoding
                        // and any cleanup DELETE run uninterruptibly through AuthHandover.
                        AuthMethod::OAuth { id, .. } => provider_auth::oauth_connect(
                            &backend_cl,
                            &ws_cl,
                            &directory,
                            &provider_id,
                            &id,
                            answer,
                            &cancelled,
                        )
                        .await
                        .map(|res| match res {
                            Ok(attempt) => AuthFlightOutcome::OAuthStarted(attempt),
                            Err(err) => AuthFlightOutcome::Failed(err),
                        }),
                        AuthMethod::Command { id, .. } => provider_auth::command_connect(
                            &backend_cl,
                            &ws_cl,
                            &directory,
                            &provider_id,
                            &id,
                            &cancelled,
                        )
                        .await
                        .map(|res| match res {
                            Ok(attempt_id) => AuthFlightOutcome::CommandStarted(attempt_id),
                            Err(err) => AuthFlightOutcome::Failed(err),
                        }),
                    }) else {
                        return;
                    };
                    let cancelled_outcome = {
                        let mut slot = handover_cl.lock().unwrap();
                        if matches!(*slot, AuthHandover::Cancelled) {
                            Some(outcome)
                        } else {
                            *slot = AuthHandover::Ready(outcome);
                            None
                        }
                    };
                    if let Some(unsent) = cancelled_outcome {
                        match unsent {
                            AuthFlightOutcome::OAuthStarted(attempt) => {
                                provider_auth::oauth_cancel(
                                    &backend_cl,
                                    &ws_cl,
                                    &directory,
                                    &provider_id,
                                    &attempt.attempt_id,
                                )
                                .await;
                            }
                            AuthFlightOutcome::CommandStarted(attempt_id) => {
                                provider_auth::command_cancel(
                                    &backend_cl,
                                    &ws_cl,
                                    &directory,
                                    &provider_id,
                                    &attempt_id,
                                )
                                .await;
                            }
                            AuthFlightOutcome::Done | AuthFlightOutcome::Failed(_) => {}
                        }
                    } else {
                        wake_cl();
                    }
                });
                changed = true;
            } else if let Some(flow) = &mut self.connect {
                flow.close_pending_popup();
            }
        }

        let want_code = can_start_write
            && self.connect.as_mut().is_some_and(|flow| {
                let v = flow.pending_code_submit;
                flow.pending_code_submit = false;
                v
            });
        if want_code
            && self.auth_flight.is_none()
            && let Some(flow) = &mut self.connect
            && flow.stage == AuthStage::Code
        {
            let code = flow.oauth_code.text.trim().to_owned();
            if !code.is_empty()
                && let (Some(auth), Some(directory)) =
                    (flow.oauth.clone(), flow.active_directory.clone())
            {
                self.op_counter = self.op_counter.wrapping_add(1);
                let seq = self.op_counter;
                flow.operation_seq = seq;
                flow.stage = AuthStage::Authorizing;
                flow.error = None;
                let provider_id = flow.provider_id.clone();
                let (cancel_tx, cancelled) = bounded(1);
                let handover = Arc::new(Mutex::new(AuthHandover::Pending));
                let handover_cl = handover.clone();
                let (backend_cl, ws_cl, wake_cl) =
                    (backend.clone(), workspace.to_owned(), wake.clone());
                self.auth_flight = Some((seq, cancel_tx, handover));
                #[cfg(mobile)]
                let marker_gen = crate::platform::storage::android_startup_generation();
                platform::spawn(async move {
                    if matches!(*handover_cl.lock().unwrap(), AuthHandover::Cancelled) {
                        return;
                    }
                    #[cfg(mobile)]
                    if crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                        .await
                        .is_err()
                    {
                        let mut slot = handover_cl.lock().unwrap();
                        if !matches!(*slot, AuthHandover::Cancelled) {
                            *slot =
                                AuthHandover::Ready(AuthFlightOutcome::Failed(AuthError::Failed));
                            drop(slot);
                            wake_cl();
                        }
                        return;
                    }
                    let Some(res) = platform::reads::cancellable(
                        &cancelled,
                        provider_auth::oauth_complete(
                            &backend_cl,
                            &ws_cl,
                            &directory,
                            &provider_id,
                            &auth.attempt_id,
                            &code,
                        ),
                    )
                    .await
                    else {
                        return;
                    };
                    let outcome = match res {
                        Ok(()) => AuthFlightOutcome::Done,
                        Err(err) => AuthFlightOutcome::Failed(err),
                    };
                    let mut slot = handover_cl.lock().unwrap();
                    if !matches!(*slot, AuthHandover::Cancelled) {
                        *slot = AuthHandover::Ready(outcome);
                        drop(slot);
                        wake_cl();
                    }
                });
                changed = true;
            }
        }

        if self.poll_flight.is_none()
            && let Some(flow) = &mut self.connect
            && flow.stage == AuthStage::Waiting
            && let Some(due) = flow.next_poll_at
        {
            if now >= due {
                flow.next_poll_at = None;
                if let Some(directory) = flow.active_directory.clone() {
                    let seq = flow.operation_seq;
                    let provider_id = flow.provider_id.clone();
                    let is_oauth = flow.oauth.is_some();
                    let attempt_id = flow
                        .oauth
                        .as_ref()
                        .map(|a| a.attempt_id.clone())
                        .or_else(|| flow.command_attempt.clone());
                    if let Some(attempt_id) = attempt_id {
                        let (cancel_tx, cancelled) = bounded(1);
                        let (out, rx) = bounded(1);
                        let (backend_cl, ws_cl, wake_cl) =
                            (backend.clone(), workspace.to_owned(), wake.clone());
                        self.poll_flight = Some((seq, cancel_tx, rx));
                        platform::spawn(async move {
                            let Some(res) = platform::reads::cancellable(&cancelled, async {
                                if is_oauth {
                                    provider_auth::oauth_status(
                                        &backend_cl,
                                        &ws_cl,
                                        &directory,
                                        &provider_id,
                                        &attempt_id,
                                    )
                                    .await
                                } else {
                                    provider_auth::command_status(
                                        &backend_cl,
                                        &ws_cl,
                                        &directory,
                                        &provider_id,
                                        &attempt_id,
                                    )
                                    .await
                                }
                            })
                            .await
                            else {
                                return;
                            };
                            if out.send(res).await.is_ok() {
                                wake_cl();
                            }
                        });
                        changed = true;
                    }
                }
            } else {
                tx.wake_at(due);
            }
        }

        changed
    }
}

fn auth_error_copy(err: AuthError) -> ErrorCopy {
    match err {
        AuthError::Unsupported => ErrorCopy::Key("integrations.connection.unsupported"),
        AuthError::Message(msg) => ErrorCopy::Raw(msg),
        AuthError::Failed => ErrorCopy::Key("settings.providers.errors.authorizationFailed"),
    }
}
