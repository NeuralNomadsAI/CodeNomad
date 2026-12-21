use super::super::super::{Entry, State, Tx};
use super::super::authority::fetch_still_current;
use super::super::hints::{entry_knows_root, spawn_active_hydration};
use super::super::{
    ActiveContinuation, ActiveHydrationReply, MAX_ACTIVE_CONTINUATION_RETRIES,
    MAX_ACTIVE_CONTINUATIONS, MAX_TRACKED_SESSIONS,
};
use super::{EntryContext, retry_ready, schedule_backoff};
use codenomad_client::TryRecvError;
use std::collections::HashSet;

/// Drain `/api/session/active` hydration and launch initial/reconnect hydration when needed.
pub(super) fn poll(entry: &mut Entry, ctx: &EntryContext, s: &State, tx: &mut Tx) -> bool {
    let changed = drain(entry, ctx, s, tx);
    launch_if_needed(entry, ctx, s, tx);
    changed
}

fn drain(entry: &mut Entry, ctx: &EntryContext, s: &State, tx: &mut Tx) -> bool {
    let Some(hydration) = entry.idle_markers.active_hydration.take() else {
        return false;
    };
    let still_current = fetch_still_current(
        ctx.project.as_ref(),
        ctx.backend.as_ref(),
        ctx.auth_blocked,
        &hydration.workspace_id,
        hydration.backend.as_ref(),
        entry.idle_markers.watch_id == hydration.watch_id
            && entry.idle_markers.watch_generation == hydration.generation,
    );
    match hydration.reply.try_recv() {
        Ok(ActiveHydrationReply::Snapshot(snapshot)) if still_current => apply_snapshot_reply(
            entry,
            ctx,
            s,
            hydration.workspace_id,
            hydration.started_at,
            snapshot,
            tx,
        ),
        Ok(ActiveHydrationReply::CursorRejected) if still_current => {
            let tracker = &mut entry.idle_markers;
            tracker.active_continuation = None;
            tracker.active_hydration_needed = true;
            schedule_backoff(
                &mut tracker.active_retry_backoff,
                &mut tracker.active_retry_after,
                ctx.now,
                tx,
            );
            false
        }
        Ok(ActiveHydrationReply::TransientFailure) | Err(TryRecvError::Closed) if still_current => {
            let tracker = &mut entry.idle_markers;
            // Retain an active cursor across bounded transient retries so a single
            // 503 on a resumed page does not restart from page 1.
            if let Some(cont) = tracker.active_continuation.as_mut() {
                if cont.retries < MAX_ACTIVE_CONTINUATION_RETRIES {
                    cont.retries = cont.retries.saturating_add(1);
                } else {
                    tracker.active_continuation = None;
                }
            }
            tracker.active_hydration_needed = true;
            schedule_backoff(
                &mut tracker.active_retry_backoff,
                &mut tracker.active_retry_after,
                ctx.now,
                tx,
            );
            false
        }
        Err(TryRecvError::Empty) if still_current => {
            entry.idle_markers.active_hydration = Some(hydration);
            false
        }
        _ => false,
    }
}

fn merge_active_continuation(
    continuation: &mut Option<ActiveContinuation>,
    snapshot: codenomad_client::catalog::ActiveSessions,
    started_at: u64,
) -> codenomad_client::catalog::ActiveSessions {
    let prior_continuation = continuation.take();
    let next_steps = prior_continuation
        .as_ref()
        .map_or(1, |c| c.steps.saturating_add(1));
    let continue_cursor = snapshot
        .next_cursor
        .as_ref()
        .filter(|_| next_steps <= MAX_ACTIVE_CONTINUATIONS)
        .cloned();
    if let Some(cursor) = continue_cursor {
        let mut merged_ids = prior_continuation
            .as_ref()
            .map_or_else(HashSet::new, |c| c.ids.clone());
        let mut merged_unresolved = prior_continuation
            .as_ref()
            .is_some_and(|c| c.had_unresolved)
            || snapshot.had_unresolved;
        for id in &snapshot.ids {
            if !merged_ids.contains(id) && merged_ids.len() >= MAX_TRACKED_SESSIONS {
                merged_unresolved = true;
                break;
            }
            merged_ids.insert(id.clone());
        }
        *continuation = Some(ActiveContinuation {
            started_at,
            ids: merged_ids,
            had_unresolved: merged_unresolved,
            next_cursor: cursor,
            steps: next_steps,
            retries: 0,
        });
        codenomad_client::catalog::ActiveSessions {
            ids: snapshot.ids,
            complete: false,
            next_cursor: snapshot.next_cursor,
            had_unresolved: merged_unresolved,
        }
    } else if let Some(mut cont) = prior_continuation {
        for id in snapshot.ids {
            if !cont.ids.contains(&id) && cont.ids.len() >= MAX_TRACKED_SESSIONS {
                cont.had_unresolved = true;
                break;
            }
            cont.ids.insert(id);
        }
        let merged_unresolved = cont.had_unresolved || snapshot.had_unresolved;
        let merged_complete =
            snapshot.next_cursor.is_none() && snapshot.complete && !merged_unresolved;
        codenomad_client::catalog::ActiveSessions {
            ids: cont.ids,
            complete: merged_complete,
            next_cursor: None,
            had_unresolved: merged_unresolved,
        }
    } else {
        snapshot
    }
}

fn apply_snapshot_reply(
    entry: &mut Entry,
    ctx: &EntryContext,
    s: &State,
    workspace_id: String,
    started_at: u64,
    snapshot: codenomad_client::catalog::ActiveSessions,
    tx: &mut Tx,
) -> bool {
    let applied_snapshot = merge_active_continuation(
        &mut entry.idle_markers.active_continuation,
        snapshot,
        started_at,
    );
    let mut roots = HashSet::new();
    for id in &applied_snapshot.ids {
        if entry_knows_root(entry, ctx.is_active, s, id) {
            roots.insert(id.clone());
        }
    }
    let proj_ref = ctx.project.as_ref();
    let conn_ref = ctx.backend.as_ref();
    let changed = entry.idle_markers.apply_active_snapshot(
        &applied_snapshot,
        started_at,
        ctx.now,
        ctx.keep_unseen,
        |sid| {
            if roots.contains(sid) {
                Some(None)
            } else if let (Some(conn), Some(proj)) = (conn_ref, proj_ref)
                && conn.client.session_directory(&proj.id, sid).is_some()
            {
                conn.session_parent_id(proj, sid).map(Some)
            } else {
                None
            }
        },
    );
    // Active pages contain IDs only. Tab scope reads cached directories as
    // a fallback, keeping placement from live events authoritative.
    entry.idle_markers.active_hydration_workspace = Some(workspace_id);
    if applied_snapshot.complete {
        entry.idle_markers.active_hydration_needed = false;
        entry.idle_markers.active_retry_after = None;
        entry.idle_markers.active_retry_backoff = 0.0;
    } else if entry.idle_markers.active_continuation.is_some() {
        // Forward cursor progress: continue promptly without backoff.
        entry.idle_markers.active_hydration_needed = true;
        entry.idle_markers.active_retry_after = None;
        entry.idle_markers.active_retry_backoff = 0.0;
    } else {
        entry.idle_markers.active_hydration_needed = true;
        schedule_backoff(
            &mut entry.idle_markers.active_retry_backoff,
            &mut entry.idle_markers.active_retry_after,
            ctx.now,
            tx,
        );
    }
    changed
}

fn launch_if_needed(entry: &mut Entry, ctx: &EntryContext, s: &State, tx: &mut Tx) {
    if ctx.auth_blocked {
        return;
    }
    let (Some(backend), Some(project)) = (ctx.backend.clone(), ctx.project.clone()) else {
        return;
    };
    let tracker = &mut entry.idle_markers;
    if tracker.active_hydration_workspace.as_deref() != Some(project.id.as_str()) {
        tracker.active_hydration_workspace = Some(project.id.clone());
        tracker.active_continuation = None;
        tracker.active_hydration_needed = true;
        tracker.active_retry_after = None;
        tracker.active_retry_backoff = 0.0;
    }
    if tracker.active_hydration.is_none()
        && tracker.active_hydration_needed
        && retry_ready(&mut tracker.active_retry_after, ctx.now, tx)
    {
        let watch_id = tracker.watch_id;
        let generation = tracker.watch_generation;
        let (after, started_at) = match &tracker.active_continuation {
            Some(cont) => (Some(cont.next_cursor.clone()), cont.started_at),
            None => (None, codenomad_client::stream::pending_observation()),
        };
        tracker.active_hydration = Some(spawn_active_hydration(
            s, backend, project, watch_id, generation, after, started_at,
        ));
    }
}
