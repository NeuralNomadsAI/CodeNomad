//! Isolated occurrence authority and prefetch state for cold session selection.
use super::{Backend, Launcher, State};
use codenomad_client::missions::RequestIdentity;

pub(super) struct WindowPrefetch {
    pub(super) display: codenomad_client::Receiver<(String, crate::history::Page)>,
    pub(super) received_display: Option<(String, crate::history::Page)>,
    pub(super) reader:
        codenomad_client::Receiver<codenomad_client::backend::PrefetchedWindowOutcome>,
    pub(super) fence: codenomad_client::backend::WindowFence,
}

/// Replays a reply the pending preview already consumed, so the bound reader still receives it.
fn replay<T>(
    received: Option<T>,
    response: codenomad_client::Receiver<T>,
) -> codenomad_client::Receiver<T> {
    let Some(item) = received else {
        return response;
    };
    let (out, rx) = super::bounded(1);
    let _ = out.try_send(item);
    rx
}

impl WindowPrefetch {
    pub(super) fn into_display_parts(
        self,
    ) -> (
        codenomad_client::Receiver<(String, crate::history::Page)>,
        codenomad_client::backend::WindowFence,
    ) {
        (replay(self.received_display, self.display), self.fence)
    }
}

pub(super) struct FastTailPrefetch {
    pub(super) response: codenomad_client::Receiver<codenomad_client::backend::PrefetchedTailPage>,
    pub(super) received: Option<codenomad_client::backend::PrefetchedTailPage>,
    pub(super) fence: codenomad_client::backend::WindowFence,
}

impl FastTailPrefetch {
    pub(super) fn into_parts(
        self,
    ) -> (
        codenomad_client::Receiver<codenomad_client::backend::PrefetchedTailPage>,
        codenomad_client::backend::WindowFence,
    ) {
        (replay(self.received, self.response), self.fence)
    }
}

pub(super) struct ColdSelection {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) stamp: codenomad_client::Receiver<(String, Option<String>)>,
    pub(super) window: Option<WindowPrefetch>,
    pub(super) fast_tail: Option<FastTailPrefetch>,
    pub(super) warm: Option<crate::session_snapshot::Snapshot>,
    pub(super) warm_from_cache: bool,
    pub(super) preview_suppressed: bool,
    /// Where the list said a staged undo cuts, at the click.
    pub(super) undo: Option<String>,
    pub(super) candidate: Backend,
    pub(super) fence: codenomad_client::backend::HistoryFence,
    pub(super) retried: bool,
    /// A restored conversation asked again: it opens whatever that read finds.
    pub(super) restored: bool,
}

impl ColdSelection {
    /// A selection with nothing read yet: its placement is still to be asked.
    pub(super) fn unread(candidate: Backend, id: String, title: String) -> Self {
        Self {
            id,
            title,
            stamp: super::bounded(1).1,
            window: None,
            fast_tail: None,
            warm: None,
            warm_from_cache: false,
            preview_suppressed: false,
            undo: None,
            fence: candidate.history_fence(),
            candidate,
            retried: false,
            restored: false,
        }
    }
}

pub(super) struct ColdHistory {
    pub(super) stamp: Option<String>,
    pub(super) revert_boundary: Option<String>,
    pub(super) window: Option<WindowPrefetch>,
    pub(super) fast_tail: Option<FastTailPrefetch>,
    pub(super) fence: codenomad_client::backend::HistoryFence,
    pub(super) selection: bool,
    /// The rows the click put on screen, while nothing changed them.
    pub(super) shown: Option<crate::session_snapshot::Snapshot>,
    pub(super) undo: Option<String>,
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
    /// The conversation it opens.
    pub(super) target: String,
    pub(super) answer: Option<Answer>,
}

/// What a selection does about a read OpenCode did not answer.
pub(super) enum Answer {
    /// The job under way names here the conversation it got no answer for.
    Report(codenomad_client::Receiver<(String, Option<usize>)>),
    /// It is asked again until OpenCode answers; no job is held meanwhile.
    Awaited(codenomad_client::Receiver<()>, Option<usize>),
}

#[derive(Default)]
pub(super) struct SelectionReplyParts {
    pub(super) had_warm_preview: bool,
    pub(super) rebinding_failed: bool,
    pub(super) close_mission_reader: bool,
    pub(super) ticket: Option<u64>,
    pub(super) cold: Option<ColdSelection>,
    pub(super) mission_navigation: Option<MissionNavigation>,
    /// The conversation the finished job got no answer for, and its history step.
    pub(super) unanswered: Option<(String, Option<usize>)>,
}

impl PendingSelection {
    pub(super) fn awaited(&self) -> bool {
        matches!(self.answer, Some(Answer::Awaited(..)))
    }

    pub(super) fn into_reply_parts(self) -> SelectionReplyParts {
        SelectionReplyParts {
            had_warm_preview: self.has_warm(),
            rebinding_failed: self.rebinding_failed,
            close_mission_reader: self.close_mission_reader,
            ticket: Some(self.ticket),
            cold: self.cold,
            mission_navigation: self.mission_navigation,
            unanswered: match self.answer {
                Some(Answer::Report(report)) => report.try_recv().ok(),
                _ => None,
            },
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

    pub(super) fn warm_preview(
        &self,
        cache_readable: bool,
    ) -> Option<(&crate::session_snapshot::Snapshot, &Backend)> {
        let cold = self.cold.as_ref()?;
        if cold.warm_from_cache && !cache_readable {
            return None;
        }
        cold.fence
            .content_current()
            .then(|| cold.warm.as_ref().map(|snap| (snap, &cold.candidate)))
            .flatten()
    }
}

impl ColdSelection {
    pub(super) fn clear_warm(&mut self) {
        self.warm = None;
        self.warm_from_cache = false;
        self.preview_suppressed = true;
    }

    pub(super) fn has_warm(&self) -> bool {
        self.warm.is_some()
    }

    pub(super) fn placement_current(&self) -> bool {
        self.fence.placement_current()
    }

    /// A click asks again under an outdated proof; a restored conversation already did.
    pub(super) fn needs_retry(&self) -> bool {
        !self.restored && !self.placement_current()
    }

    pub(super) fn confirmed(self, backend: &Backend) -> Option<ColdHistory> {
        // A restored conversation read in vain twice opens without that proof.
        if self.id != backend.session
            || !self.fence.matches_backend_connection(backend)
            || self.restored && !self.placement_current()
        {
            return None;
        }
        let reusable = self.fence.history_current();
        let (stamp, revert_boundary) = match self.stamp.try_recv().ok() {
            Some((stamp, revert)) if reusable => (Some(stamp), revert),
            Some((_, revert)) => (None, revert),
            None => (None, None),
        };
        Some(ColdHistory {
            shown: self.warm.filter(|_| self.fence.content_current()),
            stamp,
            revert_boundary,
            window: self.window.filter(|_| reusable),
            fast_tail: self.fast_tail.filter(|_| reusable),
            fence: self.fence,
            selection: true,
            undo: self.undo,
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
        shown: None,
        undo: None,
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
    let occurrence = l.next_selection_occurrence();
    let connection_generation = l.connection_generation;
    l.pending_connection_generation = connection_generation;
    l.pending_selection = Some(PendingSelection {
        occurrence,
        ticket,
        connection_generation,
        cold: Some(ColdSelection::unread(candidate, id.into(), title.into())),
        close_mission_reader: false,
        mission_navigation: None,
        rebinding_failed: false,
        target: id.into(),
        answer: None,
    });
}

pub(crate) fn pending_warm_preview(
    s: &State,
) -> Option<(&crate::session_snapshot::Snapshot, &Backend)> {
    let cache_readable = s
        .workspace
        .as_ref()
        .is_none_or(|ui| ui.transcript_cache_readable());
    let l = s.screen.launcher()?;
    let pending = l.pending_selection.as_ref()?;
    pending
        .is_visible(
            s.notifications.navigation_ticket(),
            l.connection_generation,
            l.authentication_required,
        )
        .then(|| pending.warm_preview(cache_readable))
        .flatten()
}

/// Promotes arrived cold prefetch messages (`window` or `fast_tail`) into the pending selection
/// preview while placement (`GET /api/session/:id`) is still in flight, retaining the original
/// payloads for authoritative verification once placement returns.
pub(super) fn poll_pending_prefetch(s: &mut State, tx: &mut rune::Tx) -> bool {
    let ticket = s.notifications.navigation_ticket();
    let row_has_visible = s
        .transcript_display
        .launcher_hooks()
        .row_has_visible_content;
    let mut undo = None;
    enum Ready {
        Window(crate::history::Page),
        FastTail(codenomad_client::backend::PrefetchedTailPage),
    }
    let ready = {
        let Some(l) = s.screen.launcher_mut() else {
            return false;
        };
        let conn_gen = l.connection_generation;
        let auth_req = l.authentication_required;
        let Some(pending) = l.pending_selection.as_mut() else {
            return false;
        };
        if !pending.is_visible(ticket, conn_gen, auth_req) {
            return false;
        }
        let Some(cold) = pending.cold.as_mut() else {
            return false;
        };
        // A cached snapshot (live or disk copy) stays until the bound reader replaces it.
        if cold.preview_suppressed
            || !cold.fence.is_current()
            || !cold.fence.placement_current()
            || cold.warm_from_cache
            || cold.warm.as_ref().is_some_and(|snap| snap.hydrated)
        {
            return false;
        }
        undo.clone_from(&cold.undo);
        if let Some(window) = cold.window.as_mut()
            && window.received_display.is_none()
            && window.fence.boundary().is_current()
            && let Ok((stamp, page)) = window.display.try_recv()
        {
            window.received_display = Some((stamp, page.clone()));
            Some(Ready::Window(page))
        } else if let Some(fast_tail) = cold.fast_tail.as_mut()
            && fast_tail.received.is_none()
            && fast_tail.fence.boundary().is_current()
            && let Ok(tail) = fast_tail.response.try_recv()
        {
            Some(Ready::FastTail(tail))
        } else {
            None
        }
    };
    let Some(ready) = ready else {
        return false;
    };
    let snapshot = match ready {
        Ready::Window(page) => {
            if page.rows.is_empty() && (page.older.is_some() || page.newer.is_some()) {
                return false;
            }
            let filter_header = s
                .screen
                .launcher()
                .and_then(|l| l.pending_selection.as_ref())
                .and_then(|p| p.cold.as_ref())
                .and_then(|c| c.candidate.window_filter());
            Some(crate::session_snapshot::Snapshot {
                can_older: page.older.is_some(),
                messages: page.rows,
                avail_tokens: None,
                hydrated: true,
                ends_early: false,
                bookmark: crate::session_snapshot::Bookmark::Latest,
                filter_header,
                cut_at: None,
            })
        }
        Ready::FastTail(tail) => {
            // Too little before a known undo: the wider read at bind fills the area.
            let show = !tail.short_of_undo(undo.as_deref())
                && (!tail.has_older || tail.rows.iter().any(|row| row_has_visible(s, row)));
            let rows = show.then(|| tail.rows.clone());
            let has_older = tail.has_older;
            if let Some(cold) = s
                .screen
                .launcher_mut()
                .and_then(|l| l.pending_selection.as_mut())
                .and_then(|p| p.cold.as_mut())
                && let Some(fast_tail) = cold.fast_tail.as_mut()
            {
                fast_tail.received = Some(tail);
            }
            rows.map(|messages| crate::session_snapshot::Snapshot {
                messages,
                can_older: has_older,
                avail_tokens: None,
                hydrated: false,
                ends_early: false,
                bookmark: crate::session_snapshot::Bookmark::Latest,
                filter_header: None,
                cut_at: None,
            })
        }
    };
    let Some(mut snapshot) = snapshot else {
        return false;
    };
    // The window is already cut by the server; the last messages are not.
    if !snapshot.hydrated && undo.is_some_and(|id| !snapshot.cut_at_undo(&id)) {
        return false;
    }
    let Some(cold) = s
        .screen
        .launcher_mut()
        .and_then(|l| l.pending_selection.as_mut())
        .and_then(|p| p.cold.as_mut())
    else {
        return false;
    };
    if cold.preview_suppressed || cold.warm.as_ref().is_some_and(|snap| snap.hydrated) {
        return false;
    }
    snapshot.bookmark.restore(tx);
    cold.warm = Some(snapshot);
    cold.warm_from_cache = false;
    true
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
    cancel_opening(s, tx);
}

/// Drops the selection under way, a reconnection of the shown conversation included.
pub(crate) fn cancel_opening(s: &mut State, tx: &mut rune::Tx) {
    let cancelled = s
        .screen
        .launcher_mut()
        .and_then(Launcher::cancel_pending_selection);
    if let Some(cancelled) = cancelled {
        if cancelled.rebinding_failed && s.phase == crate::Phase::Reconnecting {
            s.phase = crate::Phase::Failed;
        }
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
