//! A chosen conversation OpenCode did not answer for in time stays the chosen one.

use super::{
    super::{
        Backend, Instant, Launcher, Reply, State, Tx, bounded,
        selection::{Answer, ColdSelection, PendingSelection, SelectionReplyParts},
    },
    select::{choose_destination, read_placement_again, select_again},
};
use crate::catalog::{Project, SessionMissing, unanswered};
use std::time::Duration;

const LONGEST_PAUSE: Duration = Duration::from_secs(30);

/// Binds the first candidate OpenCode still has. One it gives no answer for ends the search and is
/// named on `report`: it remains the choice.
#[allow(clippy::too_many_arguments)]
pub(super) async fn open_first(
    b: Backend,
    p: Project,
    candidates: Vec<(String, Option<usize>)>,
    stamp: Option<codenomad_client::Sender<(String, Option<String>)>>,
    occurrence: u64,
    dismiss: Option<u64>,
    report: codenomad_client::Sender<(String, Option<usize>)>,
) -> crate::history::Result<Reply> {
    let mut missing = Vec::new();
    for (id, step) in candidates {
        let started = Instant::now();
        match b.bind_history_selection_with_revert(&p, &id, false).await {
            Ok((bound, session, slug, proof, revert_boundary)) => {
                if let Some(stamp) = &stamp {
                    let _ = stamp.try_send((proof, revert_boundary));
                }
                return Ok(Reply::Selected(
                    occurrence,
                    missing,
                    Some((bound, session.title, step, started, slug)),
                    dismiss,
                ));
            }
            Err(err) if err.is::<SessionMissing>() => missing.push((
                id,
                err.downcast_ref::<SessionMissing>()
                    .is_some_and(|reason| reason.is_deleted()),
            )),
            Err(err) if unanswered(&err) => {
                let _ = report.try_send((id, step));
                break;
            }
            Err(err) if missing.is_empty() => return Err(err),
            Err(_) => break,
        }
    }
    Ok(Reply::Selected(occurrence, missing, None, dismiss))
}

impl Launcher {
    /// Whether the chosen conversation waits for OpenCode to answer, with no job held.
    pub(in crate::launcher) fn awaits_selection(&self) -> bool {
        self.pending_selection
            .as_ref()
            .is_some_and(PendingSelection::awaited)
    }
}

/// Shows `id` as opening and asks for it again until OpenCode answers. No job is held meanwhile,
/// so the rest of the application stays usable. A `stale` connection is asked again at once.
pub(in crate::launcher) fn await_answer(
    s: &mut State,
    id: String,
    step: Option<usize>,
    parts: SelectionReplyParts,
    stale: bool,
    tx: &mut Tx,
) {
    if stale {
        select_again(
            s,
            id,
            parts.ticket,
            parts.close_mission_reader,
            parts.mission_navigation,
            tx,
        );
        return;
    }
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let (Some(b), Some(p), Some(ticket)) = (l.connection.clone(), l.project.clone(), parts.ticket)
    else {
        return;
    };
    let newly_shown = parts.cold.is_none();
    let cold = match parts.cold {
        Some(cold) => cold,
        None => {
            let Some(candidate) = b.history_selection_candidate(&p, &id) else {
                return;
            };
            let title = l
                .sessions
                .iter()
                .chain(&l.linked.rows)
                .find(|row| row.id == id)
                .map(|row| row.title.clone())
                .or_else(|| b.session_child_title(&p, &id))
                .unwrap_or_default();
            ColdSelection {
                id: id.clone(),
                title,
                stamp: bounded(1).1,
                window: None,
                fast_tail: None,
                warm: None,
                warm_from_cache: false,
                preview_suppressed: false,
                undo: None,
                fence: candidate.history_fence(),
                candidate,
                retried: false,
            }
        }
    };
    let (answered_out, answered) = bounded(1);
    let wake = l.wake.clone();
    let target = id.clone();
    crate::platform::spawn(async move {
        let probe = async {
            let mut pause = Duration::from_secs(1);
            loop {
                codenomad_client::runtime::sleep(pause).await;
                pause = (pause * 2).min(LONGEST_PAUSE);
                match b.bind_history_selection_with_revert(&p, &id, false).await {
                    Err(err) if unanswered(&err) => {}
                    // Any answer: the ordinary selection reads and applies it.
                    _ => break,
                }
            }
        };
        if codenomad_client::runtime::until_closed(&answered_out, probe)
            .await
            .is_some()
        {
            let _ = answered_out.try_send(());
            wake();
        }
    });
    let occurrence = l.next_selection_occurrence();
    let connection_generation = l.connection_generation;
    l.pending_selection = Some(PendingSelection {
        occurrence,
        ticket,
        connection_generation,
        cold: Some(cold),
        close_mission_reader: parts.close_mission_reader,
        mission_navigation: parts.mission_navigation,
        rebinding_failed: false,
        target,
        answer: Some(Answer::Awaited(answered, step)),
    });
    if newly_shown {
        crate::git::defer_panel_reads(s);
        s.renew_scope();
    }
}

/// Resumes the ordinary selection of an awaited conversation, or drops it once the user left.
pub(in crate::launcher) fn poll_awaited(s: &mut State, tx: &mut Tx) -> bool {
    let ticket = s.notifications.navigation_ticket();
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    let Some(pending) = l.pending_selection.as_ref() else {
        return false;
    };
    let Some(Answer::Awaited(answered, step)) = &pending.answer else {
        return false;
    };
    let other_project = pending.cold.as_ref().is_none_or(|cold| {
        l.project
            .as_ref()
            .is_none_or(|project| project.id != cold.candidate.workspace)
    });
    let left = other_project || pending.ticket != ticket;
    // A send or a permission answer still leaving from the conversation on screen is not cut off.
    let leaving =
        l.rebind_after_send.is_some() && (s.composer.pending() || s.status_permissions.writing());
    // A new connection is asked at once: the probe still holds the previous one.
    let ready = !leaving
        && !l.pending
        && !l.authentication_required
        && (pending.connection_generation != l.connection_generation
            || answered.try_recv().is_ok());
    if !left && !ready {
        return false;
    }
    let step = *step;
    let Some(pending) = l.pending_selection.take() else {
        return false;
    };
    if other_project {
        // The reading position on screen belongs to the new tab.
    } else if left {
        super::super::selection::restore_aborted_warm_preview(s, pending.has_warm(), tx);
    } else if let Some(cold) = pending.cold {
        let retried = cold.retried;
        read_placement_again(
            s,
            cold,
            step,
            None,
            pending.ticket,
            pending.close_mission_reader,
            pending.mission_navigation,
            false,
            retried,
        );
    } else {
        choose_destination(s, pending.target, Some(pending.ticket), tx);
    }
    true
}
