//! In-panel OAuth flow for MCP servers exposing an OpenCode V2 `integrationID`.
use crate::{State, backend::Backend, platform, settings::ExternalLink, strings::t};
use codenomad_client::{
    Receiver, Sender, bounded,
    plugins::mcp,
    settings::provider_auth::{self, AttemptPoll, AuthError, OAuthAttempt, OAuthMode, is_http_url},
};
use rune::{Tx, Waker};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

const POLL_INTERVAL_S: f64 = 1.0;
static NEXT_OWNER_ID: AtomicU64 = AtomicU64::new(1);

enum StartHandover {
    Pending,
    Ready(Result<OAuthAttempt, AuthError>),
    Cancelled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Starting,
    Waiting,
}

struct ActiveAttempt {
    server: String,
    integration_id: String,
    directory: String,
    backend: Backend,
    attempt: Option<OAuthAttempt>,
    stage: Stage,
    pending_url_launch: bool,
    launch_blocked: bool,
    next_poll_at: Option<f64>,
    seq: u64,
}

pub(super) struct PollOutcome {
    pub changed: bool,
    pub completed: bool,
}

pub(super) struct McpOAuth {
    owner_id: u64,
    active: Option<ActiveAttempt>,
    start_flight: Option<(u64, Sender<()>, Arc<Mutex<StartHandover>>)>,
    poll_flight: Option<(u64, Sender<()>, Receiver<Result<AttemptPoll, AuthError>>)>,
    pub(super) link: ExternalLink,
    launch_tracked: bool,
    seq_counter: u64,
    error: Option<(String, String)>,
}

impl Default for McpOAuth {
    fn default() -> Self {
        Self {
            owner_id: NEXT_OWNER_ID.fetch_add(1, Ordering::Relaxed),
            active: None,
            start_flight: None,
            poll_flight: None,
            link: ExternalLink::default(),
            launch_tracked: false,
            seq_counter: 0,
            error: None,
        }
    }
}

impl Drop for McpOAuth {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl McpOAuth {
    pub(super) fn is_active_for(&self, server: &str) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.server == server)
    }

    #[cfg(test)]
    pub(super) fn has_attempt(&self, server: &str) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.server == server && active.attempt.is_some())
    }

    #[cfg(test)]
    pub(super) fn poll_in_flight(&self) -> bool {
        self.poll_flight.is_some()
    }

    pub(super) fn is_any_active(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn launch_blocked_url(&self, server: &str) -> Option<&str> {
        let active = self.active.as_ref().filter(|a| a.server == server)?;
        if !active.launch_blocked {
            return None;
        }
        active
            .attempt
            .as_ref()
            .map(|a| a.url.as_str())
            .filter(|url| is_http_url(url))
    }

    pub(super) fn error_for(&self, server: &str) -> Option<&str> {
        self.error
            .as_ref()
            .filter(|(name, _)| name == server)
            .map(|(_, msg)| msg.as_str())
    }

    pub(super) fn clear_error(&mut self) {
        self.error = None;
    }

    pub(super) fn clear_error_for(&mut self, server: &str) {
        if self.error.as_ref().is_some_and(|(name, _)| name == server) {
            self.error = None;
        }
    }

    pub(super) fn start(
        &mut self,
        server: String,
        integration_id: String,
        directory: String,
        backend: Backend,
        wake: &Waker,
    ) {
        if crate::settings::refuse_external_activation() {
            return;
        }
        self.cancel();
        self.error = None;
        self.seq_counter = self.seq_counter.wrapping_add(1);
        let seq = self.seq_counter;
        let (cancel_tx, cancelled) = bounded(1);
        let handover = Arc::new(Mutex::new(StartHandover::Pending));
        let handover_cl = handover.clone();
        let (backend_cl, dir_cl, int_cl, wake_cl) = (
            backend.clone(),
            directory.clone(),
            integration_id.clone(),
            wake.clone(),
        );
        self.active = Some(ActiveAttempt {
            server,
            integration_id,
            directory,
            backend,
            attempt: None,
            stage: Stage::Starting,
            pending_url_launch: false,
            launch_blocked: false,
            next_poll_at: None,
            seq,
        });
        self.start_flight = Some((seq, cancel_tx, handover));
        platform::spawn(async move {
            if cancelled.is_closed()
                || matches!(*handover_cl.lock().unwrap(), StartHandover::Cancelled)
            {
                return;
            }
            let Some(outcome) =
                mcp::start_mcp_oauth(&backend_cl, &dir_cl, &int_cl, &cancelled).await
            else {
                return;
            };
            let cancelled_attempt = {
                let mut slot = handover_cl.lock().unwrap();
                if matches!(*slot, StartHandover::Cancelled) {
                    outcome.ok()
                } else {
                    *slot = StartHandover::Ready(outcome);
                    None
                }
            };
            if let Some(attempt) = cancelled_attempt {
                provider_auth::oauth_cancel(
                    &backend_cl,
                    &backend_cl.workspace,
                    &dir_cl,
                    &int_cl,
                    &attempt.attempt_id,
                )
                .await;
            } else {
                wake_cl();
            }
        });
    }

    pub(super) fn cancel(&mut self) {
        if let Some((_, _cancel_tx, handover)) = self.start_flight.take() {
            let mut slot = handover.lock().unwrap();
            if let StartHandover::Ready(Ok(attempt)) =
                std::mem::replace(&mut *slot, StartHandover::Cancelled)
                && let Some(active) = &self.active
            {
                let (backend, dir, int_id, attempt_id) = (
                    active.backend.clone(),
                    active.directory.clone(),
                    active.integration_id.clone(),
                    attempt.attempt_id,
                );
                platform::spawn(async move {
                    provider_auth::oauth_cancel(
                        &backend,
                        &backend.workspace,
                        &dir,
                        &int_id,
                        &attempt_id,
                    )
                    .await;
                });
            }
        }
        self.poll_flight = None;
        self.link.clear();
        self.launch_tracked = false;
        if let Some(active) = self.active.take()
            && let Some(attempt) = active.attempt
        {
            let (backend, dir, int_id, attempt_id) = (
                active.backend,
                active.directory,
                active.integration_id,
                attempt.attempt_id,
            );
            platform::spawn(async move {
                provider_auth::oauth_cancel(
                    &backend,
                    &backend.workspace,
                    &dir,
                    &int_id,
                    &attempt_id,
                )
                .await;
            });
        }
    }

    pub(super) fn open_url(&mut self, url: &str, tx: &mut Tx) {
        if !is_http_url(url) {
            if let Some(active) = &mut self.active {
                active.launch_blocked = true;
            }
            return;
        }
        if let Some(active) = &mut self.active {
            active.launch_blocked = false;
        }
        let owner_id = self.owner_id;
        self.launch_tracked = true;
        self.link.open(url, tx, move |s: &mut State| {
            let oauth = &mut s.status_services.mcp.oauth;
            (oauth.owner_id == owner_id).then_some(&mut oauth.link)
        });
        if self.link.failed() {
            self.launch_tracked = false;
            if let Some(active) = &mut self.active {
                active.launch_blocked = true;
            }
        }
    }

    pub(super) fn poll(&mut self, now: f64, wake: &Waker, tx: &mut Tx) -> PollOutcome {
        let mut changed = false;
        let mut completed = false;

        if self.launch_tracked && self.link.failed() {
            self.launch_tracked = false;
            if let Some(active) = &mut self.active {
                active.launch_blocked = true;
                changed = true;
            }
        }

        let start_outcome = self.start_flight.as_ref().and_then(|(_, _, handover)| {
            let mut slot = handover.lock().unwrap();
            if !matches!(*slot, StartHandover::Ready(_)) {
                return None;
            }
            match std::mem::replace(&mut *slot, StartHandover::Cancelled) {
                StartHandover::Ready(outcome) => Some(outcome),
                _ => None,
            }
        });
        if let Some(outcome) = start_outcome {
            let (seq, _, _) = self.start_flight.take().unwrap();
            if self.active.as_ref().is_some_and(|a| a.seq == seq) {
                match outcome {
                    Ok(attempt) if attempt.mode == OAuthMode::Auto && is_http_url(&attempt.url) => {
                        if let Some(active) = &mut self.active {
                            active.attempt = Some(attempt);
                            active.stage = Stage::Waiting;
                            active.pending_url_launch = true;
                            active.launch_blocked = false;
                            active.next_poll_at = Some(now);
                        }
                    }
                    Ok(attempt) => {
                        if let Some(active) = self.active.take() {
                            let server = active.server;
                            let (backend, dir, int_id, attempt_id) = (
                                active.backend,
                                active.directory,
                                active.integration_id,
                                attempt.attempt_id,
                            );
                            platform::spawn(async move {
                                provider_auth::oauth_cancel(
                                    &backend,
                                    &backend.workspace,
                                    &dir,
                                    &int_id,
                                    &attempt_id,
                                )
                                .await;
                            });
                            self.error = Some((
                                server,
                                t("settings.providers.errors.authorizationFailed").to_owned(),
                            ));
                        }
                    }
                    Err(err) => {
                        let server = self.active.take().map(|a| a.server).unwrap_or_default();
                        self.error = Some((server, auth_error_message(err)));
                    }
                }
            }
            changed = true;
        }

        let launch_url = self.active.as_mut().and_then(|active| {
            if active.pending_url_launch {
                active.pending_url_launch = false;
                active.attempt.as_ref().map(|a| a.url.clone())
            } else {
                None
            }
        });
        if let Some(url) = launch_url {
            self.open_url(&url, tx);
            changed = true;
        }

        let poll_outcome = self
            .poll_flight
            .as_ref()
            .and_then(|(_, _, rx)| match rx.try_recv() {
                Ok(out) => Some(out),
                Err(codenomad_client::TryRecvError::Closed) => Some(Err(AuthError::Failed)),
                Err(codenomad_client::TryRecvError::Empty) => None,
            });
        if let Some(outcome) = poll_outcome {
            let (seq, _, _) = self.poll_flight.take().unwrap();
            if self
                .active
                .as_ref()
                .is_some_and(|a| a.seq == seq && a.stage == Stage::Waiting)
            {
                match outcome {
                    Ok(AttemptPoll::Complete) => {
                        // Attempt already settled on server; discard without sending DELETE.
                        self.active = None;
                        self.link.clear();
                        self.launch_tracked = false;
                        self.error = None;
                        completed = true;
                    }
                    Ok(AttemptPoll::Pending(_)) => {
                        if let Some(active) = &mut self.active {
                            let next = now + POLL_INTERVAL_S;
                            active.next_poll_at = Some(next);
                            tx.wake_at(next);
                        }
                    }
                    Ok(AttemptPoll::Failed(msg)) => {
                        let server = self.active.take().map(|a| a.server).unwrap_or_default();
                        self.link.clear();
                        self.launch_tracked = false;
                        self.error = Some((
                            server,
                            msg.unwrap_or_else(|| {
                                t("settings.providers.errors.authorizationFailed").to_owned()
                            }),
                        ));
                    }
                    Ok(AttemptPoll::Expired) => {
                        let server = self.active.take().map(|a| a.server).unwrap_or_default();
                        self.link.clear();
                        self.launch_tracked = false;
                        self.error = Some((
                            server,
                            t("settings.providers.errors.authorizationFailed").to_owned(),
                        ));
                    }
                    Err(err) => {
                        let server = self
                            .active
                            .as_ref()
                            .map(|a| a.server.clone())
                            .unwrap_or_default();
                        self.cancel();
                        self.error = Some((server, auth_error_message(err)));
                    }
                }
                changed = true;
            }
        }

        if self.poll_flight.is_none()
            && let Some(active) = &mut self.active
            && active.stage == Stage::Waiting
            && let Some(attempt) = &active.attempt
            && active.next_poll_at.is_some_and(|due| now >= due)
        {
            active.next_poll_at = None;
            let seq = active.seq;
            let (backend, dir, int_id, attempt_id, wake_cl) = (
                active.backend.clone(),
                active.directory.clone(),
                active.integration_id.clone(),
                attempt.attempt_id.clone(),
                wake.clone(),
            );
            let (cancel_tx, cancelled) = bounded(1);
            let (out, rx) = bounded(1);
            self.poll_flight = Some((seq, cancel_tx, rx));
            platform::spawn(async move {
                if let Some(res) = platform::reads::cancellable(
                    &cancelled,
                    provider_auth::oauth_status(
                        &backend,
                        &backend.workspace,
                        &dir,
                        &int_id,
                        &attempt_id,
                    ),
                )
                .await
                    && out.send(res).await.is_ok()
                {
                    wake_cl();
                }
            });
            changed = true;
        }

        PollOutcome { changed, completed }
    }
}

fn auth_error_message(err: AuthError) -> String {
    match err {
        AuthError::Message(msg) => msg,
        AuthError::Unsupported | AuthError::Failed => {
            t("settings.providers.errors.authorizationFailed").to_owned()
        }
    }
}
