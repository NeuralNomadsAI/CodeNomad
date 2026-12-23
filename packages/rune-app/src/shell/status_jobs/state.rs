//! State machine, demand gating, event coalescing, read cancellation, job stops and error
//! classification for the session background jobs Status section.
//!
//! Starts collapsed (`expanded = false`), performs zero reads until explicitly expanded
//! while visible, online, authenticated and settled outside pending placement, and never
//! carries expansion across session, server or checkout changes.

use super::model::{is_valid_session_ids, is_valid_session_scope, sort_jobs, total_pages};
use crate::{State, backend::Backend, platform, shell::session_target::TargetRef};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    session_jobs::{SessionJob, SessionJobStatus, SessionJobs, SessionJobsError},
};
use rune::Tx;

/// Burst coalescing window for rapid `WorkspaceEvent::SessionJobsChanged` invalidations.
pub(super) const EVENT_COALESCE_SECS: f64 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JobsErrorKind {
    Unauthorized,
    Forbidden,
    Unavailable,
    WorkspaceUnavailable,
    SessionUnavailable,
    TooLarge,
    Failed,
}

fn same_checkout_scope(
    bound: &Backend,
    workspace: &str,
    session: &str,
    connection: &Backend,
) -> bool {
    is_valid_session_scope(bound)
        && is_valid_session_ids(workspace, session)
        && !connection.client.attestation_revoked()
        && !connection.client.server_identity_mismatch()
        && bound.base == connection.base
        && bound.workspace == workspace
        && bound.session == session
        && bound.client.same_connection(&connection.client)
        && bound.session_directory == connection.session_directory
}

pub(super) enum JobsTarget<'a> {
    None,
    AuthBlocked,
    Pending,
    Ready(TargetRef<'a>),
}

enum TargetAction {
    ClearScope,
    AuthBlocked,
    Pending,
    SameScope,
    ChangeScope(Backend),
}

type ReadFlight = (
    u64,
    Backend,
    Sender<()>,
    Receiver<Result<SessionJobs, JobsErrorKind>>,
);

#[derive(Default)]
pub(crate) struct JobsPanel {
    backend: Option<Backend>,
    online: bool,
    visible: bool,
    pub(crate) expanded: bool,
    dirty: bool,
    pending_event_coalesce: bool,
    generation: u64,
    last_completed_at: Option<f64>,
    scheduled_wake: Option<f64>,
    read: Option<ReadFlight>,
    /// Stop requests in flight: the job ID and the request's failure, if any.
    stopping: Vec<(String, Receiver<Option<JobsErrorKind>>)>,
    /// Running jobs whose stop request failed.
    pub(crate) stop_failed: Vec<String>,
    pub(crate) can_cancel: bool,
    pub(crate) snapshot: Option<Vec<SessionJob>>,
    pub(crate) error: Option<JobsErrorKind>,
    pub(crate) page: usize,
}

impl JobsPanel {
    pub(in crate::shell) fn is_unsupported(&self) -> bool {
        self.error == Some(JobsErrorKind::Unavailable)
    }

    pub(in crate::shell) fn customizable(&self) -> bool {
        self.backend.as_ref().is_some_and(is_valid_session_scope) && !self.is_unsupported()
    }

    pub(crate) fn loading(&self) -> bool {
        self.read.is_some()
    }

    pub(crate) fn is_online(&self) -> bool {
        self.online
    }

    pub(crate) fn items(&self) -> &[SessionJob] {
        self.snapshot.as_deref().unwrap_or(&[])
    }

    pub(super) fn matches_target_ref(&self, target: TargetRef<'_>) -> bool {
        self.backend.as_ref().is_some_and(|prev| {
            same_checkout_scope(
                prev,
                target.workspace(),
                target.session(),
                target.connection(),
            )
        })
    }

    fn same_scope(&self, next: &Backend) -> bool {
        self.backend
            .as_ref()
            .is_some_and(|prev| same_checkout_scope(prev, &next.workspace, &next.session, next))
    }

    fn reset_scope(&mut self, backend: Option<Backend>, online: bool) {
        let visible = self.visible;
        let generation = self.generation.wrapping_add(1);
        // Never carry expansion or cached rows across sessions, servers or checkouts.
        *self = Self {
            backend,
            online,
            visible,
            expanded: false,
            dirty: false,
            generation,
            ..Self::default()
        };
    }

    pub(crate) fn attach(&mut self, backend: Option<&Backend>) {
        if backend.is_some_and(|next| self.same_scope(next)) {
            self.online(false);
            return;
        }
        self.reset_scope(None, false);
    }

    pub(crate) fn bind(&mut self, backend: &Backend) {
        if !is_valid_session_scope(backend) {
            self.reset_scope(None, self.online);
            return;
        }
        if !self.same_scope(backend) {
            self.reset_scope(Some(backend.clone()), self.online);
        }
    }

    pub(crate) fn switch_session(&mut self, backend: &Backend) {
        self.bind(backend);
    }

    fn mark_reconnected(&mut self) {
        self.online = true;
        if self.error == Some(JobsErrorKind::Unavailable) {
            self.error = None;
        }
        self.pending_event_coalesce = false;
        self.scheduled_wake = None;
        if self.expanded {
            if self.backend.as_ref().is_some_and(is_valid_session_scope) {
                self.dirty = true;
            }
        } else {
            self.snapshot = None;
            self.page = 0;
            self.dirty = false;
        }
    }

    pub(crate) fn online(&mut self, online: bool) {
        if self.online != online {
            if online {
                self.mark_reconnected();
            } else {
                self.online = false;
                self.scheduled_wake = None;
                self.pending_event_coalesce = false;
                self.cancel_read_preserving_dirty();
            }
        }
    }

    pub(crate) fn synchronized(&mut self) {
        if !self.online {
            self.mark_reconnected();
        }
    }

    pub(crate) fn location_moved(&mut self) {
        self.reset_scope(None, self.online);
    }

    pub(crate) fn show(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            self.scheduled_wake = None;
            self.pending_event_coalesce = false;
            if visible {
                if self.expanded && self.backend.is_some() {
                    self.dirty = true;
                }
            } else {
                self.cancel_read_preserving_dirty();
            }
        }
    }

    pub(crate) fn toggle_section(&mut self) {
        self.expanded = !self.expanded;
        self.stop_failed.clear();
        self.scheduled_wake = None;
        self.pending_event_coalesce = false;
        self.page = 0;
        if self.expanded {
            if self.error != Some(JobsErrorKind::Unavailable) {
                self.error = None;
            }
            self.dirty = true;
        } else {
            self.cancel_read_preserving_dirty();
            self.dirty = false;
        }
    }

    pub(crate) fn retry(&mut self) {
        if !self.backend.as_ref().is_some_and(is_valid_session_scope)
            || self.is_unsupported()
            || !self.online
            || !self.visible
            || !self.expanded
            || self.read.is_some()
        {
            return;
        }
        self.error = None;
        self.dirty = true;
        self.pending_event_coalesce = false;
        self.scheduled_wake = None;
    }

    pub(crate) fn is_stopping(&self, job: &str) -> bool {
        self.stopping.iter().any(|(id, _)| id == job)
    }

    /// Asks the server to stop a running job. The row then shows what the next read reports.
    pub(crate) fn stop(&mut self, job: &str, wake: &rune::Waker) {
        if !self.online || !self.can_cancel || self.is_stopping(job) {
            return;
        }
        let Some(backend) = self.backend.clone().filter(is_valid_session_scope) else {
            return;
        };
        let id = job.to_owned();
        let (out_tx, rx) = bounded(1);
        let wake = wake.clone();
        platform::spawn(async move {
            let failure = backend
                .cancel_session_job(&id)
                .await
                .err()
                .map(|err| classify_error(err.as_ref()));
            let _ = out_tx.send(failure).await;
            wake();
        });
        self.stop_failed.clear();
        self.stopping.push((job.to_owned(), rx));
    }

    /// Applies finished stop requests: whether any finished, and the backend that refused its authentication.
    fn settle_stops(&mut self) -> (bool, Option<Backend>) {
        let (mut finished, mut unauthorized) = (false, None);
        let mut index = 0;
        while index < self.stopping.len() {
            let failure = match self.stopping[index].1.try_recv() {
                Ok(failure) => failure,
                Err(TryRecvError::Closed) => Some(JobsErrorKind::Failed),
                Err(TryRecvError::Empty) => {
                    index += 1;
                    continue;
                }
            };
            let (job, _) = self.stopping.remove(index);
            match failure {
                Some(JobsErrorKind::Unauthorized) => unauthorized = self.backend.clone(),
                Some(_) => self.stop_failed.push(job),
                None => {}
            }
            // Success or not, the row's state is whatever OpenCode now reports.
            if self.expanded {
                self.dirty = true;
                self.pending_event_coalesce = false;
            }
            finished = true;
        }
        if unauthorized.is_some() {
            self.refused();
        }
        (finished, unauthorized)
    }

    /// The server refused the credentials: nothing more is read with them.
    fn refused(&mut self) {
        self.read = None;
        self.snapshot = None;
        self.page = 0;
        self.error = Some(JobsErrorKind::Unauthorized);
        self.dirty = false;
        self.pending_event_coalesce = false;
    }

    pub(crate) fn set_page(&mut self, next: usize) {
        let pages = total_pages(self.items().len());
        self.page = if pages == 0 { 0 } else { next.min(pages - 1) };
    }

    pub(crate) fn note_changed(&mut self, workspace_id: &str, session_id: &str) {
        if self.backend.as_ref().is_some_and(|b| {
            is_valid_session_scope(b) && b.workspace == workspace_id && b.session == session_id
        }) {
            if self.error == Some(JobsErrorKind::Unavailable) {
                self.error = None;
            }
            if self.expanded {
                self.dirty = true;
                self.pending_event_coalesce = true;
            } else {
                // Never retain a stale collapsed summary after a targeted invalidation;
                // stay idle (zero GET) until the user explicitly re-expands.
                self.snapshot = None;
                self.page = 0;
                self.dirty = false;
                self.pending_event_coalesce = false;
                self.scheduled_wake = None;
            }
        }
    }

    pub(crate) fn invalidate_on_reconnect(&mut self) {
        self.mark_reconnected();
    }

    fn cancel_read_preserving_dirty(&mut self) -> bool {
        if self.read.take().is_some() {
            if self.expanded && self.backend.is_some() {
                self.dirty = true;
            }
            true
        } else {
            false
        }
    }

    fn apply_poll(
        &mut self,
        now: f64,
        action: TargetAction,
        reads: &platform::reads::Reads,
        wake: &rune::Waker,
        tx: &mut Tx,
    ) -> (bool, Option<Backend>) {
        let mut changed = false;

        match action {
            TargetAction::ClearScope => {
                if self.backend.is_some()
                    || self.expanded
                    || self.read.is_some()
                    || self.snapshot.is_some()
                    || self.error.is_some()
                {
                    self.reset_scope(None, self.online);
                    changed = true;
                }
                return (changed, None);
            }
            TargetAction::AuthBlocked => {
                changed |= self.cancel_read_preserving_dirty();
                if self.snapshot.take().is_some() {
                    self.page = 0;
                    changed = true;
                }
                if self.expanded && self.error != Some(JobsErrorKind::Unauthorized) {
                    self.error = Some(JobsErrorKind::Unauthorized);
                    changed = true;
                }
                self.scheduled_wake = None;
                self.pending_event_coalesce = false;
                return (changed, None);
            }
            TargetAction::Pending => {
                changed |= self.cancel_read_preserving_dirty();
                self.scheduled_wake = None;
                return (changed, None);
            }
            TargetAction::SameScope => {}
            TargetAction::ChangeScope(next_backend) => {
                if self.backend.is_none() {
                    self.backend = Some(next_backend);
                } else {
                    self.reset_scope(Some(next_backend), self.online);
                }
                changed = true;
            }
        }

        let (stopped, mut unauthorized) = self.settle_stops();
        changed |= stopped;
        if let Some((_, _, _, rx)) = &self.read {
            match rx.try_recv() {
                Ok(outcome) => {
                    let Some((flight_gen, flight_backend, _, _)) = self.read.take() else {
                        return (changed, None);
                    };
                    let still_current = flight_gen == self.generation
                        && self.visible
                        && self.expanded
                        && self.same_scope(&flight_backend);
                    if still_current {
                        self.last_completed_at = Some(now);
                        match outcome {
                            Ok(SessionJobs {
                                mut jobs,
                                can_cancel,
                            }) => {
                                self.can_cancel = can_cancel;
                                let expected_session = flight_backend.session.as_str();
                                jobs.retain(|job| job.session_id == expected_session);
                                // A job that ended has nothing left to stop.
                                self.stop_failed.retain(|id| {
                                    jobs.iter().any(|job| {
                                        &job.id == id && job.status == SessionJobStatus::Running
                                    })
                                });
                                sort_jobs(&mut jobs);
                                let pages = total_pages(jobs.len());
                                self.page = if pages == 0 {
                                    0
                                } else {
                                    self.page.min(pages - 1)
                                };
                                self.snapshot = Some(jobs);
                                self.error = None;
                            }
                            Err(JobsErrorKind::Unauthorized) => {
                                self.refused();
                                unauthorized = Some(flight_backend);
                            }
                            Err(
                                kind @ (JobsErrorKind::Unavailable
                                | JobsErrorKind::Forbidden
                                | JobsErrorKind::WorkspaceUnavailable
                                | JobsErrorKind::SessionUnavailable
                                | JobsErrorKind::TooLarge),
                            ) => {
                                self.snapshot = None;
                                self.page = 0;
                                self.error = Some(kind);
                                self.dirty = false;
                                self.pending_event_coalesce = false;
                            }
                            Err(JobsErrorKind::Failed) => {
                                self.error = Some(JobsErrorKind::Failed);
                            }
                        }
                        changed = true;
                    }
                }
                Err(TryRecvError::Closed) => {
                    self.read = None;
                    self.error = Some(JobsErrorKind::Failed);
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        if !self.visible || !self.expanded || !self.online {
            changed |= self.cancel_read_preserving_dirty();
            self.scheduled_wake = None;
            return (changed, unauthorized);
        }

        if self.dirty
            && !self.is_unsupported()
            && self.read.is_none()
            && self.backend.as_ref().is_some_and(is_valid_session_scope)
        {
            if self.pending_event_coalesce
                && let Some(last) = self.last_completed_at
                && now >= last
                && now < last + EVENT_COALESCE_SECS
            {
                let due = last + EVENT_COALESCE_SECS;
                if self.scheduled_wake != Some(due) {
                    self.scheduled_wake = Some(due);
                    tx.wake_at(due);
                }
                return (changed, unauthorized);
            }

            let Some(target_backend) = self.backend.clone() else {
                return (changed, unauthorized);
            };
            self.dirty = false;
            self.pending_event_coalesce = false;
            self.scheduled_wake = None;

            let flight_gen = self.generation;
            let flight_backend = target_backend.clone();
            let (cancel_tx, cancel_rx) = bounded(1);
            let (out_tx, rx) = bounded(1);
            let gate = reads.clone();
            let wake = wake.clone();
            platform::spawn(async move {
                let Some(_permit) = gate.visible(&cancel_rx).await else {
                    return;
                };
                let Some(result) =
                    platform::reads::cancellable(&cancel_rx, target_backend.session_jobs()).await
                else {
                    return;
                };
                if cancel_rx.try_recv().is_err() {
                    let mapped = result.map_err(|err| classify_error(err.as_ref()));
                    let _ = out_tx.send(mapped).await;
                    wake();
                }
            });
            self.read = Some((flight_gen, flight_backend, cancel_tx, rx));
            changed = true;
        }

        (changed, unauthorized)
    }
}

/// Resolves and verifies the active session read target before polling or displaying rows,
/// reusing `shell::session_target` without cloning and blocking reads on unconfirmed
/// placement, revoked attestation, server identity mismatch or auth gates.
pub(super) fn resolve_target(s: &State) -> JobsTarget<'_> {
    if crate::shell::shortcuts::authentication_required(s)
        || crate::shell::blocked_by_higher_modal(s)
    {
        return JobsTarget::AuthBlocked;
    }
    if s.screen.is_launcher() || crate::shell::launcher_replaces_project(s) {
        return JobsTarget::None;
    }
    if crate::chat::reader::placement_pending(s)
        || crate::git::placement_unconfirmed(s)
        || crate::launcher::pending_selection(s).is_some()
        || s.screen
            .launcher()
            .is_some_and(crate::launcher::Launcher::blocks_prompt)
    {
        return JobsTarget::Pending;
    }
    match crate::shell::session_target::active_session_read_target_ref(s) {
        Some(target)
            if is_valid_session_ids(target.workspace(), target.session())
                && !target.connection().client.attestation_revoked()
                && !target.connection().client.server_identity_mismatch() =>
        {
            JobsTarget::Ready(target)
        }
        _ => JobsTarget::None,
    }
}

pub(in crate::shell) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let action = match resolve_target(s) {
        JobsTarget::None => TargetAction::ClearScope,
        JobsTarget::AuthBlocked => TargetAction::AuthBlocked,
        JobsTarget::Pending => TargetAction::Pending,
        JobsTarget::Ready(target) => {
            if s.status_services.jobs.matches_target_ref(target) {
                TargetAction::SameScope
            } else {
                TargetAction::ChangeScope(target.to_backend())
            }
        }
    };
    let (changed, unauthorized) = s
        .status_services
        .jobs
        .apply_poll(now, action, &s.reads, &s.wake, tx);
    if let Some(backend) = unauthorized {
        super::super::handle_unauthorized(s, &backend);
    }
    changed
}

fn classify_error(err: &(dyn std::error::Error + Send + Sync + 'static)) -> JobsErrorKind {
    match err.downcast_ref::<SessionJobsError>() {
        Some(SessionJobsError::Unavailable) => JobsErrorKind::Unavailable,
        Some(SessionJobsError::Unauthorized) => JobsErrorKind::Unauthorized,
        Some(SessionJobsError::Forbidden(_)) => JobsErrorKind::Forbidden,
        Some(SessionJobsError::WorkspaceUnavailable) => JobsErrorKind::WorkspaceUnavailable,
        Some(SessionJobsError::SessionUnavailable) => JobsErrorKind::SessionUnavailable,
        Some(SessionJobsError::TooLarge) => JobsErrorKind::TooLarge,
        _ => JobsErrorKind::Failed,
    }
}
