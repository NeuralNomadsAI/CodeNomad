use super::super::super::{Entry, State, Tx};
use super::super::authority::fetch_still_current;
use super::super::hints::spawn_parent_lookup;
use super::super::{ParentLookup, ParentLookupOutcome, ParentLookupReply};
use super::EntryContext;
use codenomad_client::TryRecvError;

/// Drain parent lookup completion and launch next queued lookup if needed.
pub(super) fn poll(entry: &mut Entry, ctx: &EntryContext, s: &State, tx: &mut Tx) -> bool {
    let changed = drain(entry, ctx, tx);
    launch_if_needed(entry, ctx, s, tx);
    changed
}

fn drain(entry: &mut Entry, ctx: &EntryContext, tx: &mut Tx) -> bool {
    let Some(lookup) = entry.idle_markers.parent_lookup.take() else {
        return false;
    };
    let still_current = fetch_still_current(
        ctx.project.as_ref(),
        ctx.backend.as_ref(),
        ctx.auth_blocked,
        &lookup.workspace_id,
        Some(&lookup.backend),
        true,
    );
    match lookup.reply.try_recv() {
        Ok(reply) if still_current => apply_lookup_reply(entry, ctx, &lookup, reply, tx),
        Ok(_) => false,
        Err(TryRecvError::Closed) => {
            if still_current
                && let Some(retry_at) = entry.idle_markers.apply_parent_outcome(
                    &lookup.session_id,
                    ParentLookupOutcome::TransientFailure,
                    ctx.now,
                )
            {
                tx.wake_at(retry_at);
            }
            false
        }
        Err(TryRecvError::Empty) => {
            if still_current {
                entry.idle_markers.parent_lookup = Some(lookup);
            }
            false
        }
    }
}

fn apply_lookup_reply(
    entry: &mut Entry,
    ctx: &EntryContext,
    lookup: &ParentLookup,
    reply: ParentLookupReply,
    tx: &mut Tx,
) -> bool {
    let newer = entry
        .idle_markers
        .has_newer_observation(&lookup.session_id, lookup.started_at);
    if newer
        && matches!(
            reply.outcome,
            ParentLookupOutcome::ConfirmedAbsent | ParentLookupOutcome::LocatedElsewhere
        )
    {
        return false;
    }
    if matches!(reply.outcome, ParentLookupOutcome::ConfirmedAbsent) {
        entry
            .idle_markers
            .publish_deleted_queues(&lookup.session_id, lookup.started_at);
    }
    if let Some((child, directory, created)) = reply.child
        && let Some(conn) = ctx.backend.as_ref()
    {
        let child_id = child.id.clone();
        let updated = child.updated;
        conn.client
            .record_session_children(&lookup.workspace_id, [child]);
        if !newer {
            conn.client.record_session_meta_with_times(
                &lookup.workspace_id,
                [(child_id, directory, updated, created)],
            );
        }
    }
    let mut keep_changed = !matches!(reply.outcome, ParentLookupOutcome::TransientFailure);
    if let Some(dir) = reply.directory {
        keep_changed |=
            entry
                .idle_markers
                .set_directory_at(&lookup.session_id, &dir, lookup.started_at);
    }
    if let Some(retry_at) = entry.idle_markers.apply_parent_outcome_at(
        &lookup.session_id,
        reply.outcome,
        lookup.started_at,
        ctx.now,
    ) {
        tx.wake_at(retry_at);
    }
    keep_changed
}

fn launch_if_needed(entry: &mut Entry, ctx: &EntryContext, s: &State, tx: &mut Tx) {
    if ctx.auth_blocked || entry.idle_markers.parent_lookup.is_some() {
        return;
    }
    let (Some(backend), Some(project)) = (ctx.backend.as_ref(), ctx.project.as_ref()) else {
        return;
    };
    for _ in 0..2 {
        if let Some(wake) = entry.idle_markers.refill_pending_parents(ctx.now) {
            tx.wake_at(wake);
        }
        while let Some(next_id) = entry.idle_markers.pending_parents.pop_front() {
            let Some(marker) = entry.idle_markers.sessions.get(&next_id) else {
                continue;
            };
            if !marker.needs_parent_lookup() {
                continue;
            }
            if let Some(retry_at) = marker.parent_retry_after
                && ctx.now < retry_at
            {
                tx.wake_at(retry_at);
                continue;
            }
            entry.idle_markers.parent_lookup = Some(spawn_parent_lookup(
                s,
                backend.clone(),
                project.clone(),
                next_id,
            ));
            break;
        }
        if entry.idle_markers.parent_lookup.is_some()
            || !entry.idle_markers.pending_parents.is_empty()
        {
            break;
        }
    }
}
