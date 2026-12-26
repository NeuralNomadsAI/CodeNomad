//! Session selection, visit history navigation, cold prefetching, and occurrence fences.
use super::{
    super::{
        Backend, Launcher, State, Tx, bounded,
        selection::{
            Answer, ColdSelection, FastTailPrefetch, MissionNavigation, PendingSelection,
            WindowPrefetch, cancel_pending_selection_for_active, pending_warm_preview,
        },
    },
    lifecycle::{active_rebinding_failed, can_change_session, can_rebind},
    unanswered::open_first,
};
use crate::Phase;
use codenomad_client::missions::RequestIdentity;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ChooseAction {
    IgnoreStaleTicket,
    KeepActive,
    StartSelection,
}

/// Pure navigation-entry decision for `choose_destination`, `choose_child_ticket`,
/// and `choose_mission_conversation`.
pub(super) fn decide_choose_action(
    ticket_matches: bool,
    is_launcher: bool,
    same_as_active: bool,
    phase_failed: bool,
) -> ChooseAction {
    if !ticket_matches {
        ChooseAction::IgnoreStaleTicket
    } else if !is_launcher && same_as_active && !phase_failed {
        ChooseAction::KeepActive
    } else {
        ChooseAction::StartSelection
    }
}

/// Pure eligibility guard for starting speculative cold history/tail prefetch on session switch.
pub(super) fn can_prefetch_cold_selection(
    candidate_count: usize,
    has_visit_step: bool,
    recovery: bool,
    same_as_active: bool,
    server_identity_mismatch: bool,
    supports_history_prefetch: bool,
) -> bool {
    candidate_count == 1
        && !has_visit_step
        && !recovery
        && !same_as_active
        && !server_identity_mismatch
        && supports_history_prefetch
}

/// Pure retention rule for `Launcher::adopt_recovered_for` when a new selection begins.
pub(super) fn keep_adopt_recovered_for(
    expected_id: &str,
    expected_ticket: Option<u64>,
    candidates_len: usize,
    first_candidate_id: Option<&str>,
    ticket: u64,
) -> bool {
    candidates_len == 1
        && first_candidate_id == Some(expected_id)
        && expected_ticket.is_none_or(|expected| expected == ticket)
}

#[allow(clippy::too_many_arguments)]
pub(in crate::launcher) fn retry_cold_selection(
    s: &mut State,
    pending: ColdSelection,
    dismiss: Option<u64>,
    ticket: u64,
    close_mission_reader: bool,
    mission_navigation: Option<MissionNavigation>,
    rebinding_failed: bool,
) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if pending.retried {
        l.error = Some("sessionList.reload.error");
        return;
    }
    read_placement_again(
        s,
        pending,
        None,
        dismiss,
        ticket,
        close_mission_reader,
        mission_navigation,
        rebinding_failed,
        true,
    );
}

/// Reads the placement of a shown selection once more, keeping the copy on screen.
#[allow(clippy::too_many_arguments)]
pub(super) fn read_placement_again(
    s: &mut State,
    pending: ColdSelection,
    step: Option<usize>,
    dismiss: Option<u64>,
    ticket: u64,
    close_mission_reader: bool,
    mission_navigation: Option<MissionNavigation>,
    rebinding_failed: bool,
    retried: bool,
) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let (Some(b), Some(p)) = (l.connection.clone(), l.project.clone()) else {
        return;
    };
    let Some(candidate) = b.history_selection_candidate(&p, &pending.id) else {
        return;
    };
    let id = pending.id.clone();
    let target = id.clone();
    let (stamp_out, stamp) = bounded(1);
    let (report, unanswered) = bounded(1);
    // The copy on screen outlives the retry, unless its content changed meanwhile.
    let warm = pending.warm.filter(|_| pending.fence.content_current());
    let occurrence = l.next_selection_occurrence();
    let connection_generation = l.connection_generation;
    l.pending_selection = Some(PendingSelection {
        occurrence,
        ticket,
        connection_generation,
        cold: Some(ColdSelection {
            id: pending.id,
            title: pending.title,
            stamp,
            window: None,
            fast_tail: None,
            warm,
            warm_from_cache: pending.warm_from_cache,
            preview_suppressed: pending.preview_suppressed,
            undo: pending.undo,
            fence: candidate.history_fence(),
            candidate,
            retried,
            restored: pending.restored,
        }),
        close_mission_reader,
        mission_navigation,
        rebinding_failed,
        target,
        answer: Some(Answer::Report(unanswered)),
    });
    l.launch_job(
        "sessionList.reload.error",
        true,
        open_first(
            b,
            p,
            vec![(id, step)],
            Some(stamp_out),
            occurrence,
            dismiss,
            report,
        ),
    );
}

/// Reads a restored conversation's placement once more, as a click does, when the proof read at
/// startup is outdated on arrival: the saved place is only read under a current one. Returns false
/// when nothing can be read, for the caller to bind what it has.
pub(super) fn reread_restored(s: &mut State, id: String, title: String) -> bool {
    let ticket = s.notifications.navigation_ticket();
    let Some(candidate) = s.screen.launcher().and_then(|l| {
        let (b, p) = (l.connection.as_ref()?, l.project.as_ref()?);
        b.history_selection_candidate(p, &id)
    }) else {
        return false;
    };
    let cold = ColdSelection {
        restored: true,
        ..ColdSelection::unread(candidate, id, title)
    };
    read_placement_again(s, cold, None, None, ticket, false, None, false, false);
    crate::git::defer_panel_reads(s);
    s.renew_scope();
    true
}

pub fn choose(s: &mut State, id: String, tx: &mut Tx) {
    if active_rebinding_failed(s, &id) {
        if s.shell.floating_sessions().is_some() {
            s.shell.close_floating(tx);
        }
        return;
    }
    s.notifications.supersede_navigation();
    choose_destination(s, id, None, tx);
}

/// Opens a conversation an earlier action produced, unless another navigation began after
/// `ticket` was read. It does not supersede navigation itself, so a click landing meanwhile
/// still proceeds after it.
pub(crate) fn choose_after(s: &mut State, id: String, ticket: u64, tx: &mut Tx) {
    if ticket != s.notifications.navigation_ticket()
        || s.screen
            .launcher()
            .is_some_and(Launcher::has_pending_selection)
        || crate::timeline::search::destination_pending(s)
    {
        return;
    }
    choose_destination(s, id, None, tx);
}

pub fn reload_session(s: &mut State, id: String, tx: &mut Tx) {
    s.notifications.supersede_navigation();
    let abort = s.workspace_hooks.abort_blank_cleanup_for_session;
    abort(s, &id);
    if !s.screen.is_launcher() && crate::workspace::active_session(s) == Some(id.as_str()) {
        choose_from(s, vec![(id, None)], s.shell.floating_sessions(), None);
    } else {
        choose_destination(s, id, None, tx);
    }
}

fn finish_session_switch(s: &State, tx: &mut Tx) {
    tx.instant();
    if let Some((warm, _)) = pending_warm_preview(s) {
        warm.bookmark.restore(tx);
    }
}

pub(crate) fn choose_child_ticket(s: &mut State, id: String, ticket: Option<u64>, tx: &mut Tx) {
    match decide_choose_action(
        ticket.is_none_or(|t| t == s.notifications.navigation_ticket()),
        s.screen.is_launcher(),
        crate::workspace::active_session(s) == Some(id.as_str()),
        s.phase == Phase::Failed,
    ) {
        ChooseAction::IgnoreStaleTicket => {}
        ChooseAction::KeepActive => {
            cancel_pending_selection_for_active(s, tx);
            if s.shell.floating_sessions().is_some() {
                s.shell.close_floating(tx);
            }
        }
        ChooseAction::StartSelection => {
            choose_from_inner(
                s,
                vec![(id, None)],
                s.shell.floating_sessions(),
                ticket,
                false,
                None,
            );
            finish_session_switch(s, tx);
        }
    }
}

pub(crate) fn choose_mission_conversation(
    s: &mut State,
    id: String,
    mission_epoch: Option<(u64, u64)>,
    question: Option<RequestIdentity>,
    tx: &mut Tx,
) {
    if active_rebinding_failed(s, &id) {
        if s.shell.floating_panel().is_some() {
            s.shell.close_floating(tx);
        }
        reveal_mission_question(s, question);
        return;
    }
    s.notifications.supersede_navigation();
    let ticket = s.notifications.navigation_ticket();
    match decide_choose_action(
        true,
        s.screen.is_launcher(),
        crate::workspace::active_session(s) == Some(id.as_str()),
        s.phase == Phase::Failed,
    ) {
        ChooseAction::IgnoreStaleTicket => {}
        ChooseAction::KeepActive => {
            cancel_pending_selection_for_active(s, tx);
            if s.shell.floating_panel().is_some() {
                s.shell.close_floating(tx);
            }
            reveal_mission_question(s, question);
        }
        ChooseAction::StartSelection => {
            choose_from_inner(
                s,
                vec![(id.clone(), None)],
                s.shell.floating_panel(),
                Some(ticket),
                true,
                mission_epoch.map(|epoch| MissionNavigation {
                    epoch,
                    session_id: id,
                    question,
                }),
            );
            finish_session_switch(s, tx);
        }
    }
}

/// Selects `id` on the connection that replaced the one the finished job asked.
pub(in crate::launcher) fn select_again(
    s: &mut State,
    id: String,
    ticket: Option<u64>,
    close_mission_reader: bool,
    mission_navigation: Option<MissionNavigation>,
    tx: &mut Tx,
) {
    if close_mission_reader {
        choose_from_inner(s, vec![(id, None)], None, ticket, true, mission_navigation);
    } else {
        choose_destination(s, id, ticket, tx);
    }
}

pub(in crate::launcher) fn reveal_mission_question(
    s: &mut State,
    question: Option<RequestIdentity>,
) {
    if let Some(question) = question
        && crate::workspace::active_session(s) == Some(question.session_id.as_str())
    {
        if let Some(agent) = &mut s.agent {
            agent.reveal_mission_question(question);
        } else if let Some(client) = &s.conversation_client_id {
            s.pending_mission_question = Some(Box::new((
                client.clone(),
                s.notifications.navigation_ticket(),
                question,
            )));
        }
    }
}

pub(crate) fn choose_destination(s: &mut State, id: String, ticket: Option<u64>, tx: &mut Tx) {
    if ticket.is_some_and(|t| t != s.notifications.navigation_ticket()) {
        return;
    }
    // A goal that asks again on each step joins the wait; a click (no ticket) asks now.
    if ticket.is_some()
        && s.screen.launcher().is_some_and(|l| {
            l.pending_selection
                .as_ref()
                .is_some_and(|pending| pending.awaited() && pending.target == id)
        })
    {
        return;
    }
    let abort = s.workspace_hooks.abort_blank_cleanup_for_session;
    abort(s, &id);
    match decide_choose_action(
        true,
        s.screen.is_launcher(),
        crate::workspace::active_session(s) == Some(id.as_str()),
        s.phase == Phase::Failed,
    ) {
        ChooseAction::IgnoreStaleTicket => {}
        ChooseAction::KeepActive => {
            cancel_pending_selection_for_active(s, tx);
            if s.shell.floating_sessions().is_some() {
                s.shell.close_floating(tx);
            }
        }
        ChooseAction::StartSelection => {
            choose_from(s, vec![(id, None)], s.shell.floating_sessions(), ticket);
            finish_session_switch(s, tx);
        }
    }
}

fn choose_from(
    s: &mut State,
    candidates: Vec<(String, Option<usize>)>,
    dismiss: Option<u64>,
    ticket: Option<u64>,
) {
    choose_from_inner(s, candidates, dismiss, ticket, false, None);
}

async fn wait_goal_drain(pending: Vec<codenomad_client::Receiver<()>>) {
    for done in pending {
        let _ = done.recv().await;
    }
}

fn spawn_cold_prefetch(
    candidate: &Backend,
    fence: &codenomad_client::backend::HistoryFence,
    wake: &rune::Waker,
    is_warm: bool,
    goal_drain: Vec<codenomad_client::Receiver<()>>,
    prefetch_done: Option<codenomad_client::Sender<()>>,
) -> (Option<WindowPrefetch>, Option<FastTailPrefetch>) {
    // Nothing is asked of a server not attested since the stream dropped; a copy still shows.
    if !candidate.client.supports("history-prefetch")
        || candidate.client.has_unattested_stream_drop()
    {
        return (None, None);
    }
    let window_fence = fence.prefetched_window_fence();
    let (window_out, reader) = bounded(1);
    let (display_out, display) = bounded(1);
    let current = window_fence.clone();
    let goal_drain_window = goal_drain.clone();
    let window_candidate = candidate.clone();
    let window_wake = wake.clone();
    crate::platform::spawn(async move {
        wait_goal_drain(goal_drain_window).await;
        if let Some(Some(outcome)) = codenomad_client::runtime::until_closed(
            &window_out,
            window_candidate.prefetch_window_for(&current),
        )
        .await
        {
            if let codenomad_client::backend::PrefetchedWindowOutcome::Page(page) = &outcome {
                let _ = display_out.try_send((page.stamp.clone(), page.page.clone()));
            }
            let _ = window_out.try_send(outcome);
        }
        drop(prefetch_done);
        window_wake();
    });
    let fast_tail = (!is_warm).then(|| {
        let (tail_out, tail_in) = bounded(1);
        let tail_fence = window_fence.clone();
        let tail_candidate = candidate.clone();
        let tail_goal_drain = goal_drain;
        let tail_wake = wake.clone();
        crate::platform::spawn(async move {
            wait_goal_drain(tail_goal_drain).await;
            if let Some(Some(tail)) = codenomad_client::runtime::until_closed(
                &tail_out,
                tail_candidate.prefetch_fast_tail(&tail_fence),
            )
            .await
            {
                let _ = tail_out.try_send(tail);
            }
            tail_wake();
        });
        FastTailPrefetch {
            response: tail_in,
            received: None,
            fence: window_fence.clone(),
        }
    });
    (
        Some(WindowPrefetch {
            display,
            received_display: None,
            reader,
            fence: window_fence,
        }),
        fast_tail,
    )
}

fn choose_from_inner(
    s: &mut State,
    mut candidates: Vec<(String, Option<usize>)>,
    dismiss: Option<u64>,
    ticket: Option<u64>,
    close_mission_reader: bool,
    mission_navigation: Option<MissionNavigation>,
) {
    // Before `recovery`, which describes the candidate that will be opened.
    candidates.retain(|(id, _)| !s.being_deleted(id));
    let recovery = candidates
        .first()
        .is_some_and(|(id, step)| step.is_none() && can_rebind(s, id));
    if candidates.is_empty()
        || ticket.is_some_and(|t| t != s.notifications.navigation_ticket())
        || !crate::workspace::input_ready(s)
        || !recovery && !can_change_session(s)
    {
        return;
    }
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let (Some(b), Some(p)) = (l.connection.clone(), l.project.clone()) else {
        return;
    };
    if !l.can_select_session() {
        return;
    }
    candidates.retain(|(id, _)| {
        !s.blank_cleanup.is_deleting_session(&p.id, id)
            && !crate::workspace::auto_cleanup_is_deleting_session(s, &p.id, id)
    });
    if candidates.is_empty() {
        return;
    }
    let known = s
        .screen
        .launcher()
        .and_then(|l| {
            let (id, visit) = candidates.first()?;
            can_prefetch_cold_selection(
                candidates.len(),
                visit.is_some(),
                recovery,
                crate::workspace::active_session(s) == Some(id.as_str()),
                b.client.server_identity_mismatch(),
                b.client.supports("history-prefetch"),
            )
            .then(|| {
                l.sessions
                    .iter()
                    .chain(&l.linked.rows)
                    .find(|row| &row.id == id)
            })
            .flatten()
            .cloned()
        })
        .and_then(|row| Some((b.history_selection_candidate(&p, &row.id)?, row)));
    let abort = s.workspace_hooks.abort_blank_cleanup_for_session;
    for (id, _) in &candidates {
        abort(s, id);
    }
    crate::timeline::search::cancel_destination(s);
    // Both cold startup paths wait for the displaced Status request to release its read.
    if known.is_some() {
        s.status_services.hide_goal();
    }
    let goal_drain = known
        .is_some()
        .then(|| s.goal_read_drain.pending())
        .unwrap_or_default();
    let prefetch_done = known.is_some().then(|| {
        let (done, completion) = bounded(1);
        s.goal_read_drain.track_prefetch(completion);
        done
    });
    if candidates
        .first()
        .is_some_and(|(id, _)| crate::workspace::active_session(s) != Some(id.as_str()))
    {
        s.composer.voice.cancel_dictation();
        s.composer.live_voice.dismiss();
        s.composer.device.cancel();
        if !s.screen.is_launcher()
            && !s
                .reader
                .as_ref()
                .is_some_and(|reader| reader.defers_scroll())
        {
            let history_bounds = s.tool_diff_preferences.history_bounds.get();
            let gap =
                s.history_detached || s.reader.as_ref().is_some_and(|reader| reader.has_gap());
            s.transcript_display
                .reading_mut()
                .snapshot_for_unmount(history_bounds, gap);
        }
        let hooks = s.transcript_display.launcher_hooks();
        (hooks.remember_snapshot)(s);
        if let Some(reader) = &mut s.reader {
            reader.suspend_initial_for_selection();
        }
        crate::timeline::suspend_for_selection(s);
    }
    let may_restore_warm = s
        .workspace
        .as_ref()
        .is_none_or(|ui| ui.transcript_cache_readable());
    let filter_header = crate::settings::window_filter_header(s);
    b.set_window_filter(filter_header.clone());
    let warm_preview = known
        .as_ref()
        .filter(|_| may_restore_warm)
        .and_then(|(candidate, row)| {
            candidate.set_window_filter(filter_header.clone());
            let server = b.client.server_identity()?;
            s.session_snapshots
                .peek_warm_session(candidate, server, &p.path, &row.id)
        });
    // The history around an older place is read once bound: the latest window would be dropped.
    let older = warm_preview.as_ref().is_some_and(|snap| {
        matches!(
            snap.bookmark,
            crate::session_snapshot::Bookmark::Message { .. }
        )
    });
    // A copy which cannot open at the saved place would show other messages, then jump.
    let elsewhere = warm_preview
        .as_ref()
        .is_some_and(|snap| !snap.holds_place());
    let warm_preview = warm_preview.filter(|_| !elsewhere);
    let ticket = ticket.unwrap_or_else(|| s.notifications.navigation_ticket());
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let cancelled_rebinding = l
        .cancel_pending_selection()
        .is_some_and(|pending| pending.rebinding_failed);
    if l.adopt_recovered_for
        .as_ref()
        .is_some_and(|(id, expected_ticket)| {
            !keep_adopt_recovered_for(
                id,
                *expected_ticket,
                candidates.len(),
                candidates.first().map(|(first_id, _)| first_id.as_str()),
                ticket,
            )
        })
    {
        l.adopt_recovered_for = None;
    }
    let occurrence = l.next_selection_occurrence();
    let connection_generation = l.connection_generation;
    let (stamp, cold) = match known {
        Some((candidate, row)) => {
            let fence = candidate.history_fence();
            let (stamp_out, stamp) = bounded(1);
            let wake = l.wake.clone();
            let (window, fast_tail) = if older {
                (None, None)
            } else {
                spawn_cold_prefetch(
                    &candidate,
                    &fence,
                    &wake,
                    warm_preview.as_ref().is_some_and(|snap| snap.hydrated),
                    goal_drain.clone(),
                    prefetch_done,
                )
            };
            (l.wake)();
            let warm_from_cache = warm_preview.is_some();
            (
                Some(stamp_out),
                Some(ColdSelection {
                    id: row.id,
                    title: row.title,
                    stamp,
                    window,
                    fast_tail,
                    warm: warm_preview,
                    warm_from_cache,
                    preview_suppressed: elsewhere,
                    undo: candidate.known_undo(),
                    candidate,
                    fence,
                    retried: false,
                    restored: false,
                }),
            )
        }
        None => (None, None),
    };
    let (report, unanswered) = bounded(1);
    l.pending_selection = Some(PendingSelection {
        occurrence,
        ticket,
        connection_generation,
        cold,
        close_mission_reader,
        mission_navigation,
        rebinding_failed: recovery,
        target: candidates.first().map(|c| c.0.clone()).unwrap_or_default(),
        answer: Some(Answer::Report(unanswered)),
    });
    l.launch_job("sessionList.reload.error", true, async move {
        wait_goal_drain(goal_drain).await;
        open_first(b, p, candidates, stamp, occurrence, dismiss, report).await
    });
    if cancelled_rebinding && s.phase == Phase::Reconnecting {
        s.phase = Phase::Failed;
    }
    if recovery {
        s.commands = None;
        s.incoming = None;
        s.phase = Phase::Reconnecting;
    }
    if s.screen
        .launcher()
        .is_some_and(Launcher::has_cold_selection)
    {
        crate::git::defer_panel_reads(s);
        s.renew_scope();
    }
}

pub fn can_visit(s: &State, back: bool) -> bool {
    s.screen.launcher().is_some_and(|l| {
        l.visits
            .steps(back, shown(s))
            .any(|(_, id)| !s.being_deleted(id))
    })
}

pub fn visit(s: &mut State, back: bool) {
    let Some(l) = s.screen.launcher() else { return };
    let candidates = l
        .visits
        .steps(back, shown(s))
        .map(|(step, id)| (id.into(), Some(step)))
        .collect();
    s.notifications.supersede_navigation();
    choose_from(s, candidates, None, None);
}

fn shown(s: &State) -> Option<&str> {
    (!s.screen.is_launcher())
        .then(|| crate::workspace::active_session(s))
        .flatten()
}

pub(in crate::launcher) fn dismiss_origin_panel(s: &mut State, origin: Option<u64>, tx: &mut Tx) {
    if origin.is_some() && origin == s.shell.floating_panel() {
        s.shell.close_floating(tx);
    }
}
