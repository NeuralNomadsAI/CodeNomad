//! State machine, demand gating, event coalescing, cancellation and error classification
//! for the read-only session background jobs Status section.

use super::model::{is_valid_session_scope, sort_jobs};
use crate::{backend::Backend, platform};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    session_jobs::{SessionJob, SessionJobsError},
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

type ReadFlight = (
    u64,
    Backend,
    Sender<()>,
    Receiver<Result<Vec<SessionJob>, JobsErrorKind>>,
);

pub(crate) struct JobsPanel {
    backend: Option<Backend>,
    online: bool,
    visible: bool,
    pub(crate) expanded: bool,
    dirty: bool,
    pending_event_coalesce: bool,
    loaded: bool,
    pub(crate) loading: bool,
    loading_explicit: bool,
    pub(crate) unsupported: bool,
    pub(crate) error: Option<JobsErrorKind>,
    pending_unauthorized: Option<Backend>,
    generation: u64,
    last_completed_at: Option<f64>,
    scheduled_wake: Option<f64>,
    read: Option<ReadFlight>,
    pub(crate) items: Vec<SessionJob>,
}

impl Default for JobsPanel {
    fn default() -> Self {
        Self {
            backend: None,
            online: false,
            visible: false,
            expanded: true,
            dirty: false,
            pending_event_coalesce: false,
            loaded: false,
            loading: false,
            loading_explicit: false,
            unsupported: false,
            error: None,
            pending_unauthorized: None,
            generation: 0,
            last_completed_at: None,
            scheduled_wake: None,
            read: None,
            items: Vec::new(),
        }
    }
}

impl JobsPanel {
    pub(in crate::shell) fn has_backend(&self) -> bool {
        self.backend.is_some()
    }

    pub(in crate::shell) fn is_unsupported(&self) -> bool {
        self.unsupported
    }

    pub(in crate::shell) fn customizable(&self) -> bool {
        self.backend.is_some() && !self.unsupported
    }

    pub(in crate::shell) fn show_loading(&self) -> bool {
        self.loading && self.loading_explicit
    }

    #[cfg(test)]
    pub(crate) fn reading(&self) -> bool {
        self.read.is_some()
    }

    fn same_scope(&self, next: &Backend) -> bool {
        self.backend.as_ref().is_some_and(|prev| {
            prev.same_session_scope(next) && prev.session_directory == next.session_directory
        })
    }

    fn reset_scope(&mut self, backend: Option<Backend>, online: bool) {
        let visible = self.visible;
        let expanded = self.expanded;
        let generation = self.generation.wrapping_add(1);
        *self = Self {
            backend: backend.clone(),
            online,
            visible,
            expanded,
            dirty: backend.is_some(),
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
        // Jobs belong strictly to the active session; switching always invalidates prior rows.
        self.bind(backend);
    }

    pub(crate) fn online(&mut self, online: bool) {
        if self.online != online {
            self.online = online;
            self.scheduled_wake = None;
            self.pending_event_coalesce = false;
            if !online {
                self.cancel_read_preserving_dirty();
                self.dirty = self.backend.is_some();
            } else {
                self.dirty = self.backend.is_some();
            }
        }
    }

    pub(crate) fn synchronized(&mut self) {
        if !self.online {
            self.online(true);
        }
    }

    pub(crate) fn location_moved(&mut self) {
        self.read = None;
        self.loading = false;
        self.loading_explicit = false;
        self.items.clear();
        self.loaded = false;
        self.error = None;
        self.unsupported = false;
        self.pending_unauthorized = None;
        self.last_completed_at = None;
        self.scheduled_wake = None;
        self.pending_event_coalesce = false;
        self.generation = self.generation.wrapping_add(1);
        if let Some(backend) = &mut self.backend {
            backend.session_directory = None;
        }
        self.dirty = self.backend.is_some();
    }

    pub(crate) fn show(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            self.scheduled_wake = None;
            self.pending_event_coalesce = false;
            if visible {
                self.dirty = self.backend.is_some();
            } else {
                self.cancel_read_preserving_dirty();
            }
        }
    }

    pub(crate) fn toggle_section(&mut self) {
        self.expanded = !self.expanded;
        self.scheduled_wake = None;
        self.pending_event_coalesce = false;
        if self.expanded {
            self.dirty = self.backend.is_some();
        } else {
            self.cancel_read_preserving_dirty();
        }
    }

    pub(crate) fn retry(&mut self) {
        if self.backend.is_none()
            || !self.online
            || !self.visible
            || !self.expanded
            || self.read.is_some()
        {
            return;
        }
        self.unsupported = false;
        self.error = None;
        self.loading_explicit = true;
        self.dirty = true;
        self.pending_event_coalesce = false;
        self.scheduled_wake = None;
    }

    pub(crate) fn note_changed(&mut self, workspace_id: &str, session_id: &str) {
        if self
            .backend
            .as_ref()
            .is_some_and(|b| b.workspace == workspace_id && b.session == session_id)
        {
            self.unsupported = false;
            self.dirty = true;
            self.pending_event_coalesce = true;
        }
    }

    pub(crate) fn invalidate_on_reconnect(&mut self) {
        self.online(true);
        self.unsupported = false;
        self.pending_event_coalesce = false;
        self.scheduled_wake = None;
        self.dirty = self.backend.is_some();
    }

    pub(crate) fn take_unauthorized(&mut self) -> Option<Backend> {
        self.pending_unauthorized.take()
    }

    fn cancel_read_preserving_dirty(&mut self) {
        if self.read.take().is_some() {
            self.loading = false;
            self.loading_explicit = false;
            self.dirty = self.backend.is_some();
        }
    }

    pub(crate) fn poll(
        &mut self,
        now: f64,
        placement_pending: bool,
        reads: &platform::reads::Reads,
        wake: &rune::Waker,
        tx: &mut Tx,
    ) -> bool {
        let mut changed = false;

        if placement_pending {
            if self.read.take().is_some() {
                self.loading = false;
                self.loading_explicit = false;
                self.dirty = self.backend.is_some();
                changed = true;
            }
            self.scheduled_wake = None;
            return changed;
        }

        if let Some((_, _, _, rx)) = &self.read {
            match rx.try_recv() {
                Ok(outcome) => {
                    let Some((flight_gen, flight_backend, _, _)) = self.read.take() else {
                        return changed;
                    };
                    self.loading = false;
                    self.loading_explicit = false;
                    let still_current = flight_gen == self.generation
                        && self
                            .backend
                            .as_ref()
                            .is_some_and(|b| b.same_session_scope(&flight_backend));
                    if still_current {
                        self.last_completed_at = Some(now);
                        match outcome {
                            Ok(mut jobs) => {
                                sort_jobs(&mut jobs);
                                self.items = jobs;
                                self.loaded = true;
                                self.unsupported = false;
                                self.error = None;
                            }
                            Err(JobsErrorKind::Unavailable) => {
                                self.items.clear();
                                self.loaded = false;
                                self.unsupported = true;
                                self.error = None;
                                self.dirty = false;
                                self.pending_event_coalesce = false;
                            }
                            Err(JobsErrorKind::Unauthorized) => {
                                self.items.clear();
                                self.loaded = false;
                                self.error = Some(JobsErrorKind::Unauthorized);
                                self.pending_unauthorized = Some(flight_backend);
                                self.dirty = false;
                                self.pending_event_coalesce = false;
                            }
                            Err(
                                kind @ (JobsErrorKind::Forbidden
                                | JobsErrorKind::WorkspaceUnavailable
                                | JobsErrorKind::SessionUnavailable
                                | JobsErrorKind::TooLarge),
                            ) => {
                                self.items.clear();
                                self.loaded = false;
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
                    self.loading = false;
                    self.loading_explicit = false;
                    self.error = Some(JobsErrorKind::Failed);
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        if self.visible
            && self.expanded
            && self.online
            && self.dirty
            && !self.unsupported
            && self.read.is_none()
            && let Some(backend) = self.backend.clone()
            && is_valid_session_scope(&backend)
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
                return changed;
            }

            self.dirty = false;
            self.pending_event_coalesce = false;
            self.scheduled_wake = None;
            self.loading = true;

            let flight_gen = self.generation;
            let flight_backend = backend.clone();
            let (cancel_tx, cancel_rx) = bounded(1);
            let (out_tx, rx) = bounded(1);
            let gate = reads.clone();
            let wake = wake.clone();
            platform::spawn(async move {
                let Some(_permit) = gate.visible(&cancel_rx).await else {
                    return;
                };
                let Some(result) =
                    platform::reads::cancellable(&cancel_rx, backend.session_jobs()).await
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

        changed
    }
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
