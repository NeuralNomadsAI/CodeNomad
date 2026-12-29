use super::super::super::catalogue::families::{exact_key, path_strictly_within};
use super::super::super::strip::{entry_stopped, same_tab_host};
use super::super::super::{Entry, State, Tx};
use super::super::authority::fetch_still_current;
use super::super::hints::spawn_owned_dirs_fetch;
use super::{EntryContext, PhaseOutcome, schedule_backoff};
use codenomad_client::TryRecvError;

pub(super) struct NestedRoots {
    roots: Vec<Option<(bool, String)>>,
    in_nested_pair: Vec<bool>,
}

pub(super) fn nested_root_pairs(entries: &[Entry]) -> NestedRoots {
    let roots: Vec<Option<(bool, String)>> = entries
        .iter()
        .map(|entry| entry.project_root().and_then(exact_key))
        .collect();
    let mut in_nested_pair = vec![false; entries.len()];
    for i in 0..entries.len() {
        let Some(root_i) = roots[i].as_ref() else {
            continue;
        };
        for j in (i + 1)..entries.len() {
            let Some(root_j) = roots[j].as_ref() else {
                continue;
            };
            if root_i != root_j
                && same_tab_host(&entries[i], &entries[j])
                && (path_strictly_within(root_j, root_i) || path_strictly_within(root_i, root_j))
            {
                in_nested_pair[i] = true;
                in_nested_pair[j] = true;
            }
        }
    }
    NestedRoots {
        roots,
        in_nested_pair,
    }
}

/// Drain and launch lightweight `/worktrees` fetch for `owned_directories` on any tab
/// (active, inactive, collapsed sidebar, or wasm32/mobile) that participates in a nested
/// tab pair or observes a session outside its own root directory.
pub(super) fn poll(
    entry: &mut Entry,
    ctx: &EntryContext,
    s: &State,
    nested: &NestedRoots,
    index: usize,
    tx: &mut Tx,
) -> PhaseOutcome {
    let outcome = drain(entry, ctx, tx);
    launch_if_needed(
        entry,
        ctx,
        s,
        nested.roots[index].as_ref(),
        nested.in_nested_pair[index],
        tx,
    );
    outcome
}

fn drain(entry: &mut Entry, ctx: &EntryContext, tx: &mut Tx) -> PhaseOutcome {
    let mut outcome = PhaseOutcome::default();
    let Some(fetch) = entry.idle_markers.owned_dirs_fetch.take() else {
        return outcome;
    };
    let still_current = fetch_still_current(
        ctx.project.as_ref(),
        ctx.backend.as_ref(),
        ctx.auth_blocked,
        &fetch.workspace_id,
        fetch.backend.as_ref(),
        entry.idle_markers.owned_dirs_generation == fetch.generation,
    );
    match fetch.reply.try_recv() {
        Ok(Some(dirs)) if still_current => {
            outcome.refresh_parents = true;
            entry.owned_directories = Some((fetch.workspace_id, dirs));
            entry.idle_markers.owned_dirs_retry_after = None;
            entry.idle_markers.owned_dirs_retry_backoff = 0.0;
            outcome.changed = true;
        }
        Ok(None) | Err(TryRecvError::Closed) if still_current => {
            schedule_backoff(
                &mut entry.idle_markers.owned_dirs_retry_backoff,
                &mut entry.idle_markers.owned_dirs_retry_after,
                ctx.now,
                tx,
            );
        }
        Err(TryRecvError::Empty) if still_current => {
            entry.idle_markers.owned_dirs_fetch = Some(fetch);
        }
        _ => {}
    }
    outcome
}

fn launch_if_needed(
    entry: &mut Entry,
    ctx: &EntryContext,
    s: &State,
    root: Option<&(bool, String)>,
    in_nested_pair: bool,
    tx: &mut Tx,
) {
    let has_current_owned = ctx.project.as_ref().is_some_and(|p| {
        entry
            .owned_directories
            .as_ref()
            .is_some_and(|(id, _)| id == &p.id)
    });
    if has_current_owned
        || entry.idle_markers.owned_dirs_fetch.is_some()
        || (ctx.is_active && entry.catalogue.request.is_some())
        || ctx.auth_blocked
        || entry_stopped(entry, ctx.is_active, s)
    {
        return;
    }
    let (Some(backend), Some(project)) = (ctx.backend.as_ref(), ctx.project.as_ref()) else {
        return;
    };
    // Closing the old reader can invalidate the inventory after the move arrived.
    let moved = !ctx.is_active
        && s.screen.launcher().is_some_and(|l| {
            l.moved_hint().is_some_and(|(workspace, dir)| {
                workspace == project.id && !codenomad_client::same_server_path(dir, &project.path)
            }) && l
                .connection
                .as_ref()
                .is_some_and(|b| b.same_authority(backend))
        });
    if !(moved
        || in_nested_pair
        || !entry.idle_markers.deferred_requests.is_empty()
        || entry.idle_markers.has_foreign_directory_marker(
            root,
            Some(backend),
            Some(project.id.as_str()),
        ))
    {
        return;
    }
    if let Some(retry_at) = entry.idle_markers.owned_dirs_retry_after
        && ctx.now < retry_at
    {
        tx.wake_at(retry_at);
    } else {
        let generation = entry.idle_markers.owned_dirs_generation;
        entry.idle_markers.owned_dirs_fetch = Some(spawn_owned_dirs_fetch(
            s,
            backend.clone(),
            project.clone(),
            generation,
        ));
    }
}
