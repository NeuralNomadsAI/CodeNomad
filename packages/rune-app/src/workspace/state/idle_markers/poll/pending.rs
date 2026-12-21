use super::super::super::{Entry, State, Tx};
use super::super::authority::fetch_still_current;
use super::super::hints::spawn_pending_hydration;
use super::{EntryContext, PhaseOutcome, retry_ready, schedule_backoff};
use codenomad_client::TryRecvError;

/// Drain and launch workspace-wide pending question/permission hydration for opened tabs
/// without a live `agent::Ui` (background-restored inactive tabs and launcher-only tabs).
pub(super) fn poll(entry: &mut Entry, ctx: &EntryContext, s: &State, tx: &mut Tx) -> PhaseOutcome {
    let has_agent = if ctx.is_active {
        s.agent.is_some()
    } else {
        entry
            .cache
            .as_ref()
            .is_some_and(|cache| cache.agent().is_some())
    };
    if has_agent {
        let tracker = &mut entry.idle_markers;
        tracker.pending_hydration = None;
        tracker.pending_hydration_needed = false;
        tracker.pending_retry_after = None;
        tracker.pending_retry_backoff = 0.0;
        if let Some(project) = ctx.project.as_ref() {
            tracker.pending_hydration_workspace = Some(project.id.clone());
        }
        return PhaseOutcome::default();
    }
    let outcome = drain(entry, ctx, tx);
    launch_if_needed(entry, ctx, s, tx);
    outcome
}

fn drain(entry: &mut Entry, ctx: &EntryContext, tx: &mut Tx) -> PhaseOutcome {
    let mut outcome = PhaseOutcome::default();
    let Some(hydration) = entry.idle_markers.pending_hydration.take() else {
        return outcome;
    };
    let tracker = &mut entry.idle_markers;
    let still_current = fetch_still_current(
        ctx.project.as_ref(),
        ctx.backend.as_ref(),
        ctx.auth_blocked,
        &hydration.workspace_id,
        hydration.backend.as_ref(),
        tracker.watch_id == hydration.watch_id && tracker.watch_generation == hydration.generation,
    );
    match hydration.reply.try_recv() {
        Ok(snapshot) => {
            if still_current {
                outcome.refresh_parents = true;
                outcome.changed |= tracker.apply_pending_snapshot(
                    &snapshot,
                    hydration.started_at,
                    ctx.now,
                    ctx.keep_unseen,
                );
                tracker.pending_hydration_workspace = Some(hydration.workspace_id);
                let complete = snapshot.global_complete
                    && (snapshot.external_permissions_complete
                        || !snapshot.external_permissions_known);
                if complete {
                    tracker.pending_hydration_needed = false;
                    tracker.pending_retry_after = None;
                    tracker.pending_retry_backoff = 0.0;
                } else {
                    tracker.pending_hydration_needed = true;
                    schedule_backoff(
                        &mut tracker.pending_retry_backoff,
                        &mut tracker.pending_retry_after,
                        ctx.now,
                        tx,
                    );
                }
            }
        }
        Err(TryRecvError::Closed) => {
            if still_current {
                tracker.pending_hydration_needed = true;
                schedule_backoff(
                    &mut tracker.pending_retry_backoff,
                    &mut tracker.pending_retry_after,
                    ctx.now,
                    tx,
                );
            }
        }
        Err(TryRecvError::Empty) => {
            if still_current {
                tracker.pending_hydration = Some(hydration);
            }
        }
    }
    outcome
}

fn launch_if_needed(entry: &mut Entry, ctx: &EntryContext, s: &State, tx: &mut Tx) {
    if ctx.auth_blocked {
        return;
    }
    let (Some(backend), Some(project)) = (ctx.backend.clone(), ctx.project.clone()) else {
        return;
    };
    let tracker = &mut entry.idle_markers;
    if tracker.pending_hydration_workspace.as_deref() != Some(project.id.as_str()) {
        tracker.pending_hydration_workspace = Some(project.id.clone());
        tracker.pending_hydration_needed = true;
        tracker.pending_retry_after = None;
        tracker.pending_retry_backoff = 0.0;
    }
    if tracker.pending_hydration.is_none()
        && tracker.pending_hydration_needed
        && retry_ready(&mut tracker.pending_retry_after, ctx.now, tx)
    {
        let watch_id = tracker.watch_id;
        let generation = tracker.watch_generation;
        let started_at = codenomad_client::stream::pending_observation();
        tracker.pending_hydration = Some(spawn_pending_hydration(
            s, backend, project, watch_id, generation, started_at,
        ));
    }
}
