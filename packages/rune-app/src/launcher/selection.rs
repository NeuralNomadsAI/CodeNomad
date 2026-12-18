//! Isolated occurrence authority and prefetch state for cold session selection.
use super::{Backend, Launcher, State};
use codenomad_client::missions::RequestIdentity;

pub(super) struct WindowPrefetch {
    pub(super) display: codenomad_client::Receiver<(String, crate::history::Page)>,
    pub(super) reader:
        codenomad_client::Receiver<codenomad_client::backend::PrefetchedWindowOutcome>,
    pub(super) fence: codenomad_client::backend::WindowFence,
}

pub(super) struct FastTailPrefetch {
    pub(super) response: codenomad_client::Receiver<codenomad_client::backend::PrefetchedTailPage>,
    pub(super) fence: codenomad_client::backend::WindowFence,
}

pub(super) struct ColdSelection {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) stamp: codenomad_client::Receiver<(String, Option<String>)>,
    pub(super) window: Option<WindowPrefetch>,
    pub(super) fast_tail: Option<FastTailPrefetch>,
    pub(super) warm: Option<crate::session_snapshot::Snapshot>,
    pub(super) candidate: Backend,
    pub(super) fence: codenomad_client::backend::HistoryFence,
    pub(super) retried: bool,
}

pub(super) struct ColdHistory {
    pub(super) stamp: Option<String>,
    pub(super) revert_boundary: Option<String>,
    pub(super) window: Option<WindowPrefetch>,
    pub(super) fast_tail: Option<FastTailPrefetch>,
    pub(super) fence: codenomad_client::backend::HistoryFence,
    pub(super) selection: bool,
}

pub(crate) type PlacementProof = Option<(codenomad_client::backend::HistoryFence, String)>;

pub(super) struct MissionNavigation {
    pub epoch: (u64, u64),
    pub session_id: String,
    pub question: Option<RequestIdentity>,
}

/// Publication decision for a completed session-selection reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SelectionAdmit {
    /// Exact occurrence, navigation ticket, and connection generation authorize publication.
    Current,
    /// Same occurrence and navigation ticket, but the launcher connection changed in flight.
    StaleConnection,
    /// Superseded by a newer occurrence or navigation intent; must never publish.
    Superseded,
}

/// Isolated occurrence state for one in-flight session selection.
///
/// Every selection attempt receives a monotonic `occurrence` ID and captures the
/// navigation `ticket` and `connection_generation` that authorized it. Replies are
/// admitted only by exact occurrence identity, never by session ID alone.
pub(super) struct PendingSelection {
    pub(super) occurrence: u64,
    pub(super) ticket: u64,
    pub(super) connection_generation: u64,
    pub(super) cold: Option<ColdSelection>,
    pub(super) close_mission_reader: bool,
    pub(super) mission_navigation: Option<MissionNavigation>,
    pub(super) rebinding_failed: bool,
}

#[derive(Default)]
pub(super) struct SelectionReplyParts {
    pub(super) had_warm_preview: bool,
    pub(super) rebinding_failed: bool,
    pub(super) close_mission_reader: bool,
    pub(super) ticket: Option<u64>,
    pub(super) cold: Option<ColdSelection>,
    pub(super) mission_navigation: Option<MissionNavigation>,
}

impl PendingSelection {
    pub(super) fn into_reply_parts(self) -> SelectionReplyParts {
        SelectionReplyParts {
            had_warm_preview: self.has_warm(),
            rebinding_failed: self.rebinding_failed,
            close_mission_reader: self.close_mission_reader,
            ticket: Some(self.ticket),
            cold: self.cold,
            mission_navigation: self.mission_navigation,
        }
    }

    pub(super) fn is_visible(
        &self,
        current_ticket: u64,
        current_connection_generation: u64,
        authentication_required: bool,
    ) -> bool {
        self.ticket == current_ticket
            && self.connection_generation == current_connection_generation
            && !authentication_required
    }

    pub(super) fn ticket_stale(&self, current_ticket: u64) -> bool {
        self.ticket != current_ticket
    }

    pub(super) fn decide(
        &self,
        reply_occurrence: u64,
        current_ticket: u64,
        current_connection_generation: u64,
    ) -> SelectionAdmit {
        if self.occurrence != reply_occurrence || self.ticket != current_ticket {
            SelectionAdmit::Superseded
        } else if self.connection_generation != current_connection_generation {
            SelectionAdmit::StaleConnection
        } else {
            SelectionAdmit::Current
        }
    }

    pub(super) fn has_warm(&self) -> bool {
        self.cold.as_ref().is_some_and(ColdSelection::has_warm)
    }

    pub(super) fn clear_warm(&mut self, session_id: Option<&str>) {
        if let Some(cold) = self.cold.as_mut()
            && session_id.is_none_or(|id| cold.id == id)
        {
            cold.clear_warm();
        }
    }

    pub(super) fn cold_identity(&self) -> Option<(&str, &str)> {
        let cold = self.cold.as_ref()?;
        Some((&cold.id, &cold.title))
    }

    pub(super) fn warm_preview(&self) -> Option<(&crate::session_snapshot::Snapshot, &Backend)> {
        let cold = self.cold.as_ref()?;
        cold.fence
            .is_current()
            .then(|| cold.warm.as_ref().map(|snap| (snap, &cold.candidate)))
            .flatten()
    }
}

impl ColdSelection {
    pub(super) fn clear_warm(&mut self) {
        self.warm = None;
    }

    pub(super) fn has_warm(&self) -> bool {
        self.warm.is_some()
    }

    pub(super) fn placement_current(&self) -> bool {
        self.fence.placement_current()
    }

    pub(super) fn confirmed(self, backend: &Backend) -> Option<ColdHistory> {
        if self.id != backend.session || !self.fence.matches_backend_connection(backend) {
            return None;
        }
        let reusable = self.fence.history_current();
        let (stamp, revert_boundary) = match self.stamp.try_recv().ok() {
            Some((stamp, revert)) if reusable => (Some(stamp), revert),
            Some((_, revert)) => (None, revert),
            None => (None, None),
        };
        Some(ColdHistory {
            stamp,
            revert_boundary,
            window: self.window.filter(|_| reusable),
            fast_tail: self.fast_tail.filter(|_| reusable),
            fence: self.fence,
            selection: true,
        })
    }
}

pub(super) fn placement_fence(
    backend: &Backend,
    project: &crate::catalog::Project,
    session: &str,
) -> Option<codenomad_client::backend::HistoryFence> {
    Some(
        backend
            .history_selection_candidate(project, session)?
            .history_fence(),
    )
}

pub(super) fn cold_from_proof(proof: PlacementProof) -> Option<ColdHistory> {
    let (fence, stamp) = proof?;
    fence.is_current().then_some(ColdHistory {
        stamp: Some(stamp),
        revert_boundary: None,
        window: None,
        fast_tail: None,
        fence,
        selection: false,
    })
}

impl Launcher {
    pub(crate) fn visible_pending_selection(&self, ticket: u64) -> Option<(&str, &str)> {
        let pending = self.pending_selection.as_ref()?;
        pending
            .is_visible(
                ticket,
                self.connection_generation,
                self.authentication_required,
            )
            .then(|| pending.cold_identity())
            .flatten()
    }
}

pub(crate) fn pending_selection(s: &State) -> Option<(&str, &str)> {
    s.pending_selection()
}

#[cfg(test)]
pub(crate) fn fixture_pending_selection(s: &mut State, id: &str, title: &str) {
    let ticket = s.notifications.navigation_ticket();
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let candidate = l
        .connection
        .clone()
        .unwrap_or_else(|| Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    let fence = candidate.history_fence();
    let (_stamp_out, stamp) = super::bounded(1);
    let occurrence = l.next_selection_occurrence();
    let connection_generation = l.connection_generation;
    l.pending_connection_generation = connection_generation;
    l.pending_selection = Some(PendingSelection {
        occurrence,
        ticket,
        connection_generation,
        cold: Some(ColdSelection {
            id: id.into(),
            title: title.into(),
            stamp,
            window: None,
            fast_tail: None,
            warm: None,
            candidate,
            fence,
            retried: false,
        }),
        close_mission_reader: false,
        mission_navigation: None,
        rebinding_failed: false,
    });
}

pub(crate) fn pending_warm_preview(
    s: &State,
) -> Option<(&crate::session_snapshot::Snapshot, &Backend)> {
    if !s
        .workspace
        .as_ref()
        .is_none_or(|ui| ui.transcript_cache_readable())
    {
        return None;
    }
    let l = s.screen.launcher()?;
    let pending = l.pending_selection.as_ref()?;
    pending
        .is_visible(
            s.notifications.navigation_ticket(),
            l.connection_generation,
            l.authentication_required,
        )
        .then(|| pending.warm_preview())
        .flatten()
}

impl Launcher {
    pub(crate) fn clear_pending_warm_preview(&mut self, session_id: Option<&str>) {
        if let Some(pending) = self.pending_selection.as_mut() {
            pending.clear_warm(session_id);
        }
    }
}

pub(crate) fn clear_pending_warm_preview(s: &mut State, session_id: Option<&str>) {
    if let Some(l) = s.screen.launcher_mut() {
        l.clear_pending_warm_preview(session_id);
    }
}

pub(super) fn cancel_pending_selection_for_active(s: &mut State, tx: &mut rune::Tx) {
    if s.screen
        .launcher()
        .is_some_and(Launcher::is_rebinding_failed)
    {
        return;
    }
    let cancelled = s
        .screen
        .launcher_mut()
        .and_then(Launcher::cancel_pending_selection);
    if cancelled.is_some() {
        s.renew_scope();
        let hooks = s.transcript_display.launcher_hooks();
        (hooks.restore_reading_position)(s, tx);
        (s.wake)();
        tx.wake_after(std::time::Duration::ZERO);
    }
}

pub(super) fn restore_aborted_warm_preview(s: &mut State, had_warm: bool, tx: &mut rune::Tx) {
    if had_warm && !s.screen.is_launcher() && pending_warm_preview(s).is_none() {
        let hooks = s.transcript_display.launcher_hooks();
        (hooks.restore_reading_position)(s, tx);
    }
}
