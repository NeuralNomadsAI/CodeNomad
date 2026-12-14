use super::super::catalogue::families::{exact_key, path_strictly_within};
use super::super::strip::{entry_stopped, matches_launcher_host, same_tab_host};
use super::super::{Entry, State, Tab, Tx, Ui};
use super::hints::{
    apply_hints, entry_knows_root, observe_bound_tab, spawn_active_hydration,
    spawn_owned_dirs_fetch, spawn_parent_lookup, spawn_pending_hydration,
};
use super::{
    ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS, ACTIVE_HYDRATION_MAX_BACKOFF_SECS, ActiveContinuation,
    ActiveHydrationReply, MAX_ACTIVE_CONTINUATION_RETRIES, MAX_ACTIVE_CONTINUATIONS,
    MAX_TRACKED_SESSIONS, ParentLookupOutcome,
};
use crate::settings;
use codenomad_client::TryRecvError;
use std::collections::HashSet;

pub(super) fn attested_server(entry: &Entry) -> Option<&str> {
    let Tab::Workspace(saved) = &entry.saved else {
        return None;
    };
    let client = &entry.binding.as_ref()?.client;
    let server = client.server_identity()?;
    (!client.attestation_revoked()
        && !client.server_identity_mismatch()
        && saved.server_id.as_deref().is_none_or(|id| id == server))
    .then_some(server)
}

fn tracks_viewed(active: &Entry, other: &Entry, session: &str) -> bool {
    other.idle_markers.tracks(session)
        && attested_server(active).is_some_and(|id| attested_server(other) == Some(id))
}

pub(in crate::workspace::state) fn poll(s: &mut State, ui: &mut Ui, now: f64, tx: &mut Tx) -> bool {
    let keep_unseen = settings::keep_unseen_subagent_idle_status(s);
    let mut changed = false;
    if let Some((generation, hints)) = s
        .screen
        .launcher()
        .and_then(|l| l.catalogue_watch.as_ref())
        .map(|watch| watch.take_session_activity())
    {
        changed |= apply_hints(ui, s, generation, hints, now, keep_unseen);
    }
    let active_index = ui.active;
    let viewed = ui
        .entries
        .get(active_index)
        .and_then(|entry| super::api::viewed_in(s, entry))
        .map(str::to_owned);
    let shared_conn = s.screen.launcher().and_then(|l| l.connection.clone());
    let auth_required = s
        .screen
        .launcher()
        .is_some_and(|l| l.authentication_required);
    #[cfg(target_arch = "wasm32")]
    let pairing_blocked = crate::platform::pairing::required(s);
    #[cfg(not(target_arch = "wasm32"))]
    let pairing_blocked = false;
    let roots: Vec<Option<(bool, String)>> = ui
        .entries
        .iter()
        .map(|entry| entry.project_root().and_then(exact_key))
        .collect();
    let mut in_nested_pair = vec![false; ui.entries.len()];
    for i in 0..ui.entries.len() {
        let Some(root_i) = roots[i].as_ref() else {
            continue;
        };
        for j in (i + 1)..ui.entries.len() {
            let Some(root_j) = roots[j].as_ref() else {
                continue;
            };
            if root_i != root_j
                && same_tab_host(&ui.entries[i], &ui.entries[j])
                && (path_strictly_within(root_j, root_i) || path_strictly_within(root_i, root_j))
            {
                in_nested_pair[i] = true;
                in_nested_pair[j] = true;
            }
        }
    }

    let mut refresh_parents = false;
    for index in 0..ui.entries.len() {
        let is_active = index == active_index;
        changed |= observe_bound_tab(&mut ui.entries[index], is_active, s, now, keep_unseen);
        let entry = &mut ui.entries[index];
        let agent = if is_active {
            s.agent.as_ref()
        } else {
            entry
                .cache
                .as_ref()
                .and_then(crate::workspace::cache::Cache::agent)
        };
        if let Some(agent) = agent {
            changed |= entry
                .idle_markers
                .reconcile_agent_pending(agent, now, keep_unseen);
            if agent.marker_refresh_pending() {
                tx.wake_at(now);
            }
        }
        let (retry_changed, retry_deadline) =
            ui.entries[index].idle_markers.poll_retry_deadlines(now);
        changed |= retry_changed;
        if is_active && let Some(deadline) = retry_deadline {
            tx.wake_at(deadline);
        }

        let entry_backend = ui.entries[index]
            .binding
            .clone()
            .or_else(|| shared_conn.clone());
        let entry_project = ui.entries[index].project.clone();
        refresh_parents |= entry_project.as_ref().is_some_and(|p| {
            ui.entries[index]
                .idle_markers
                .pending_hydration_workspace
                .as_ref()
                != Some(&p.id)
        });

        // Drain `/api/session/active` hydration and launch initial/reconnect hydration when needed.
        if let Some(hydration) = ui.entries[index].idle_markers.active_hydration.take() {
            match hydration.reply.try_recv() {
                Ok(ActiveHydrationReply::Snapshot(snapshot)) => {
                    let still_current = entry_project
                        .as_ref()
                        .is_some_and(|p| p.id == hydration.workspace_id)
                        && ui.entries[index].idle_markers.watch_generation == hydration.generation;
                    if still_current {
                        let prior_continuation =
                            ui.entries[index].idle_markers.active_continuation.take();
                        let next_steps = prior_continuation
                            .as_ref()
                            .map_or(1, |c| c.steps.saturating_add(1));
                        let continue_cursor = snapshot
                            .next_cursor
                            .as_ref()
                            .filter(|_| next_steps <= MAX_ACTIVE_CONTINUATIONS)
                            .cloned();
                        let applied_snapshot = if let Some(cursor) = continue_cursor {
                            let mut merged_ids = prior_continuation
                                .as_ref()
                                .map_or_else(HashSet::new, |c| c.ids.clone());
                            let mut merged_unresolved = prior_continuation
                                .as_ref()
                                .is_some_and(|c| c.had_unresolved)
                                || snapshot.had_unresolved;
                            for id in &snapshot.ids {
                                if !merged_ids.contains(id)
                                    && merged_ids.len() >= MAX_TRACKED_SESSIONS
                                {
                                    merged_unresolved = true;
                                    break;
                                }
                                merged_ids.insert(id.clone());
                            }
                            ui.entries[index].idle_markers.active_continuation =
                                Some(ActiveContinuation {
                                    started_at: hydration.started_at,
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
                                if !cont.ids.contains(&id) && cont.ids.len() >= MAX_TRACKED_SESSIONS
                                {
                                    cont.had_unresolved = true;
                                    break;
                                }
                                cont.ids.insert(id);
                            }
                            let merged_unresolved = cont.had_unresolved || snapshot.had_unresolved;
                            let merged_complete = snapshot.next_cursor.is_none()
                                && snapshot.complete
                                && !merged_unresolved;
                            codenomad_client::catalog::ActiveSessions {
                                ids: cont.ids,
                                complete: merged_complete,
                                next_cursor: None,
                                had_unresolved: merged_unresolved,
                            }
                        } else {
                            snapshot
                        };
                        let mut roots = HashSet::new();
                        for id in &applied_snapshot.ids {
                            if entry_knows_root(&ui.entries[index], is_active, s, id) {
                                roots.insert(id.clone());
                            }
                        }
                        let proj_ref = entry_project.as_ref();
                        let conn_ref = entry_backend.as_ref();
                        let entry = &mut ui.entries[index];
                        changed |= entry.idle_markers.apply_active_snapshot(
                            &applied_snapshot,
                            hydration.started_at,
                            now,
                            keep_unseen,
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
                        entry.idle_markers.active_hydration_workspace =
                            Some(hydration.workspace_id);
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
                            let next_backoff = if entry.idle_markers.active_retry_backoff <= 0.0 {
                                ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS
                            } else {
                                (entry.idle_markers.active_retry_backoff * 2.0)
                                    .min(ACTIVE_HYDRATION_MAX_BACKOFF_SECS)
                            };
                            entry.idle_markers.active_retry_backoff = next_backoff;
                            let retry_at = now + next_backoff;
                            entry.idle_markers.active_retry_after = Some(retry_at);
                            tx.wake_at(retry_at);
                        }
                    }
                }
                Ok(ActiveHydrationReply::CursorRejected) => {
                    let tracker = &mut ui.entries[index].idle_markers;
                    if entry_project
                        .as_ref()
                        .is_some_and(|p| p.id == hydration.workspace_id)
                        && tracker.watch_generation == hydration.generation
                    {
                        tracker.active_continuation = None;
                        tracker.active_hydration_needed = true;
                        let next_backoff = if tracker.active_retry_backoff <= 0.0 {
                            ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS
                        } else {
                            (tracker.active_retry_backoff * 2.0)
                                .min(ACTIVE_HYDRATION_MAX_BACKOFF_SECS)
                        };
                        tracker.active_retry_backoff = next_backoff;
                        let retry_at = now + next_backoff;
                        tracker.active_retry_after = Some(retry_at);
                        tx.wake_at(retry_at);
                    }
                }
                Ok(ActiveHydrationReply::TransientFailure) | Err(TryRecvError::Closed) => {
                    let tracker = &mut ui.entries[index].idle_markers;
                    if entry_project
                        .as_ref()
                        .is_some_and(|p| p.id == hydration.workspace_id)
                        && tracker.watch_generation == hydration.generation
                    {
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
                        let next_backoff = if tracker.active_retry_backoff <= 0.0 {
                            ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS
                        } else {
                            (tracker.active_retry_backoff * 2.0)
                                .min(ACTIVE_HYDRATION_MAX_BACKOFF_SECS)
                        };
                        tracker.active_retry_backoff = next_backoff;
                        let retry_at = now + next_backoff;
                        tracker.active_retry_after = Some(retry_at);
                        tx.wake_at(retry_at);
                    }
                }
                Err(TryRecvError::Empty) => {
                    let still_current = entry_project
                        .as_ref()
                        .is_some_and(|p| p.id == hydration.workspace_id)
                        && ui.entries[index].idle_markers.watch_generation == hydration.generation;
                    if still_current {
                        ui.entries[index].idle_markers.active_hydration = Some(hydration);
                    }
                }
            }
        }
        if !auth_required
            && let (Some(backend), Some(project)) = (entry_backend.clone(), entry_project.clone())
        {
            let tracker = &mut ui.entries[index].idle_markers;
            if tracker.active_hydration_workspace.as_deref() != Some(project.id.as_str()) {
                tracker.active_hydration_workspace = Some(project.id.clone());
                tracker.active_continuation = None;
                tracker.active_hydration_needed = true;
                tracker.active_retry_after = None;
                tracker.active_retry_backoff = 0.0;
            }
            if tracker.active_hydration.is_none() && tracker.active_hydration_needed {
                let launch = if let Some(retry_at) = tracker.active_retry_after {
                    if now < retry_at {
                        tx.wake_at(retry_at);
                        false
                    } else {
                        tracker.active_retry_after = None;
                        true
                    }
                } else {
                    true
                };
                if launch {
                    let generation = tracker.watch_generation;
                    let (after, started_at) = match &tracker.active_continuation {
                        Some(cont) => (Some(cont.next_cursor.clone()), cont.started_at),
                        None => (None, codenomad_client::stream::pending_observation()),
                    };
                    tracker.active_hydration = Some(spawn_active_hydration(
                        s, backend, project, generation, after, started_at,
                    ));
                }
            }
        }

        // Drain and launch workspace-wide pending question/permission hydration for opened tabs
        // without a live `agent::Ui` (background-restored inactive tabs and launcher-only tabs).
        let has_agent = if is_active {
            s.agent.is_some()
        } else {
            ui.entries[index]
                .cache
                .as_ref()
                .is_some_and(|cache| cache.agent().is_some())
        };
        if has_agent {
            let tracker = &mut ui.entries[index].idle_markers;
            tracker.pending_hydration = None;
            tracker.pending_hydration_needed = false;
            tracker.pending_retry_after = None;
            tracker.pending_retry_backoff = 0.0;
            if let Some(project) = entry_project.as_ref() {
                tracker.pending_hydration_workspace = Some(project.id.clone());
            }
        } else {
            if let Some(hydration) = ui.entries[index].idle_markers.pending_hydration.take() {
                let tracker = &mut ui.entries[index].idle_markers;
                let still_current = entry_project
                    .as_ref()
                    .is_some_and(|p| p.id == hydration.workspace_id)
                    && tracker.watch_generation == hydration.generation;
                match hydration.reply.try_recv() {
                    Ok(snapshot) => {
                        if still_current {
                            refresh_parents = true;
                            changed |= tracker.apply_pending_snapshot(
                                &snapshot,
                                hydration.started_at,
                                now,
                                keep_unseen,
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
                                let next_backoff = if tracker.pending_retry_backoff <= 0.0 {
                                    ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS
                                } else {
                                    (tracker.pending_retry_backoff * 2.0)
                                        .min(ACTIVE_HYDRATION_MAX_BACKOFF_SECS)
                                };
                                tracker.pending_retry_backoff = next_backoff;
                                let retry_at = now + next_backoff;
                                tracker.pending_retry_after = Some(retry_at);
                                tx.wake_at(retry_at);
                            }
                        }
                    }
                    Err(TryRecvError::Closed) => {
                        if still_current {
                            tracker.pending_hydration_needed = true;
                            let next_backoff = if tracker.pending_retry_backoff <= 0.0 {
                                ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS
                            } else {
                                (tracker.pending_retry_backoff * 2.0)
                                    .min(ACTIVE_HYDRATION_MAX_BACKOFF_SECS)
                            };
                            tracker.pending_retry_backoff = next_backoff;
                            let retry_at = now + next_backoff;
                            tracker.pending_retry_after = Some(retry_at);
                            tx.wake_at(retry_at);
                        }
                    }
                    Err(TryRecvError::Empty) => {
                        if still_current {
                            tracker.pending_hydration = Some(hydration);
                        }
                    }
                }
            }
            if !auth_required
                && let (Some(backend), Some(project)) =
                    (entry_backend.clone(), entry_project.clone())
            {
                let tracker = &mut ui.entries[index].idle_markers;
                if tracker.pending_hydration_workspace.as_deref() != Some(project.id.as_str()) {
                    tracker.pending_hydration_workspace = Some(project.id.clone());
                    tracker.pending_hydration_needed = true;
                    tracker.pending_retry_after = None;
                    tracker.pending_retry_backoff = 0.0;
                }
                if tracker.pending_hydration.is_none() && tracker.pending_hydration_needed {
                    let launch = if let Some(retry_at) = tracker.pending_retry_after {
                        if now < retry_at {
                            tx.wake_at(retry_at);
                            false
                        } else {
                            tracker.pending_retry_after = None;
                            true
                        }
                    } else {
                        true
                    };
                    if launch {
                        let generation = tracker.watch_generation;
                        let started_at = codenomad_client::stream::pending_observation();
                        tracker.pending_hydration = Some(spawn_pending_hydration(
                            s, backend, project, generation, started_at,
                        ));
                    }
                }
            }
        }

        let auth_blocked = auth_required || pairing_blocked;

        // Drain parent lookup completion and launch next queued lookup if needed.
        if let Some(lookup) = ui.entries[index].idle_markers.parent_lookup.take() {
            let still_current = !auth_blocked
                && entry_project
                    .as_ref()
                    .is_some_and(|p| p.id == lookup.workspace_id)
                && entry_backend.as_ref().is_some_and(|b| {
                    b.base == lookup.backend.base
                        && b.client.same_connection(&lookup.backend.client)
                });
            match lookup.reply.try_recv() {
                Ok(reply) => {
                    let newer = ui.entries[index]
                        .idle_markers
                        .sessions
                        .get(&lookup.session_id)
                        .is_some_and(|marker| {
                            marker.activity_observed > lookup.started_at
                                || marker.directory_observed > lookup.started_at
                                || marker
                                    .pending_forms
                                    .values()
                                    .chain(marker.pending_permissions.values())
                                    .any(|&observed| observed > lookup.started_at)
                        });
                    if still_current
                        && !(newer
                            && matches!(
                                reply.outcome,
                                ParentLookupOutcome::ConfirmedAbsent
                                    | ParentLookupOutcome::LocatedElsewhere
                            ))
                    {
                        if matches!(reply.outcome, ParentLookupOutcome::ConfirmedAbsent) {
                            ui.entries[index]
                                .idle_markers
                                .publish_deleted_queues(&lookup.session_id, lookup.started_at);
                        }
                        if let Some((child, directory)) = reply.child
                            && let Some(conn) = entry_backend.as_ref()
                        {
                            let child_id = child.id.clone();
                            let updated = child.updated;
                            conn.client
                                .record_session_children(&lookup.workspace_id, [child]);
                            if !newer {
                                conn.client.record_session_meta(
                                    &lookup.workspace_id,
                                    [(child_id, directory, updated)],
                                );
                            }
                        }
                        let mut keep_changed =
                            !matches!(reply.outcome, ParentLookupOutcome::TransientFailure);
                        if let Some(dir) = reply.directory {
                            keep_changed |= ui.entries[index].idle_markers.set_directory_at(
                                &lookup.session_id,
                                &dir,
                                lookup.started_at,
                            );
                        }
                        if let Some(retry_at) = ui.entries[index].idle_markers.apply_parent_outcome(
                            &lookup.session_id,
                            reply.outcome,
                            now,
                        ) {
                            tx.wake_at(retry_at);
                        }
                        changed |= keep_changed;
                    }
                }
                Err(TryRecvError::Closed) => {
                    if still_current
                        && let Some(retry_at) = ui.entries[index].idle_markers.apply_parent_outcome(
                            &lookup.session_id,
                            ParentLookupOutcome::TransientFailure,
                            now,
                        )
                    {
                        tx.wake_at(retry_at);
                    }
                }
                Err(TryRecvError::Empty) => {
                    if still_current {
                        ui.entries[index].idle_markers.parent_lookup = Some(lookup);
                    }
                }
            }
        }
        if !auth_blocked
            && ui.entries[index].idle_markers.parent_lookup.is_none()
            && let (Some(backend), Some(project)) = (entry_backend.as_ref(), entry_project.as_ref())
        {
            for _ in 0..2 {
                if let Some(wake) = ui.entries[index].idle_markers.refill_pending_parents(now) {
                    tx.wake_at(wake);
                }
                while let Some(next_id) = ui.entries[index].idle_markers.pending_parents.pop_front()
                {
                    let Some(marker) = ui.entries[index].idle_markers.sessions.get(&next_id) else {
                        continue;
                    };
                    if !marker.needs_parent_lookup() {
                        continue;
                    }
                    if let Some(retry_at) = marker.parent_retry_after
                        && now < retry_at
                    {
                        tx.wake_at(retry_at);
                        continue;
                    }
                    ui.entries[index].idle_markers.parent_lookup = Some(spawn_parent_lookup(
                        s,
                        backend.clone(),
                        project.clone(),
                        next_id,
                    ));
                    break;
                }
                if ui.entries[index].idle_markers.parent_lookup.is_some()
                    || !ui.entries[index].idle_markers.pending_parents.is_empty()
                {
                    break;
                }
            }
        }

        if let Some(session) = viewed.as_deref()
            && (is_active || tracks_viewed(&ui.entries[active_index], &ui.entries[index], session))
        {
            let known_root = entry_knows_root(&ui.entries[index], is_active, s, session);
            changed |= ui.entries[index]
                .idle_markers
                .mark_viewed(session, keep_unseen, known_root);
        }

        // Drain and launch lightweight `/worktrees` fetch for `owned_directories` on any tab
        // (active, inactive, collapsed sidebar, or wasm32/mobile) that participates in a nested
        // tab pair or observes a session outside its own root directory.
        if let Some(fetch) = ui.entries[index].idle_markers.owned_dirs_fetch.take() {
            let still_current = entry_project
                .as_ref()
                .is_some_and(|p| p.id == fetch.workspace_id)
                && ui.entries[index].idle_markers.owned_dirs_generation == fetch.generation;
            match fetch.reply.try_recv() {
                Ok(Some(dirs)) if still_current => {
                    refresh_parents = true;
                    ui.entries[index].owned_directories = Some((fetch.workspace_id, dirs));
                    ui.entries[index].idle_markers.owned_dirs_retry_after = None;
                    ui.entries[index].idle_markers.owned_dirs_retry_backoff = 0.0;
                    changed = true;
                }
                Ok(None) | Err(TryRecvError::Closed) if still_current => {
                    let backoff = if ui.entries[index].idle_markers.owned_dirs_retry_backoff > 0.0 {
                        (ui.entries[index].idle_markers.owned_dirs_retry_backoff * 2.0)
                            .min(ACTIVE_HYDRATION_MAX_BACKOFF_SECS)
                    } else {
                        ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS
                    };
                    let retry_at = now + backoff;
                    ui.entries[index].idle_markers.owned_dirs_retry_backoff = backoff;
                    ui.entries[index].idle_markers.owned_dirs_retry_after = Some(retry_at);
                    tx.wake_at(retry_at);
                }
                Err(TryRecvError::Empty) if still_current => {
                    ui.entries[index].idle_markers.owned_dirs_fetch = Some(fetch);
                }
                _ => {}
            }
        }
        let has_current_owned = entry_project.as_ref().is_some_and(|p| {
            ui.entries[index]
                .owned_directories
                .as_ref()
                .is_some_and(|(id, _)| id == &p.id)
        });
        let on_launcher_host = matches_launcher_host(&ui.entries[index], s);
        let owned_dirs_backend = ui.entries[index]
            .binding
            .clone()
            .or_else(|| on_launcher_host.then(|| shared_conn.clone()).flatten());
        if !has_current_owned
            && ui.entries[index].idle_markers.owned_dirs_fetch.is_none()
            && !(is_active && ui.entries[index].catalogue.request.is_some())
            && !(on_launcher_host && (auth_required || pairing_blocked))
            && !entry_stopped(&ui.entries[index], is_active, s)
            && let (Some(backend), Some(project)) =
                (owned_dirs_backend.as_ref(), entry_project.as_ref())
            && (in_nested_pair[index]
                || !ui.entries[index].idle_markers.deferred_requests.is_empty()
                || ui.entries[index].idle_markers.has_foreign_directory_marker(
                    roots[index].as_ref(),
                    Some(backend),
                    Some(project.id.as_str()),
                ))
        {
            if let Some(retry_at) = ui.entries[index].idle_markers.owned_dirs_retry_after
                && now < retry_at
            {
                tx.wake_at(retry_at);
            } else {
                let generation = ui.entries[index].idle_markers.owned_dirs_generation;
                ui.entries[index].idle_markers.owned_dirs_fetch = Some(spawn_owned_dirs_fetch(
                    s,
                    backend.clone(),
                    project.clone(),
                    generation,
                ));
            }
        }
    }
    changed |= share_pending(&mut ui.entries, refresh_parents, now, keep_unseen);
    changed |= refresh_idle_presentation_in(s, ui, now, tx);
    changed
}

// Hydration is per occurrence, but a parent must still have the request after
// the nested occurrence closes. Publish only to ancestors on the attested server.
pub(in crate::workspace::state) fn share_pending(
    entries: &mut [Entry],
    refresh_parents: bool,
    now: f64,
    keep_unseen: bool,
) -> bool {
    let mut changed = false;
    // Apply settlements before copying live requests, independently of tab order.
    for index in 0..entries.len() {
        let retired = std::mem::take(&mut entries[index].idle_markers.retired_requests);
        let reads = std::mem::take(&mut entries[index].idle_markers.pending_reads);
        if retired.is_empty() && reads.is_empty() {
            continue;
        }
        let Some(server) = attested_server(&entries[index]).map(str::to_owned) else {
            continue;
        };
        for (i, target) in entries.iter_mut().enumerate() {
            if i == index {
                continue;
            }
            if attested_server(target) == Some(&server) {
                for (form, id) in &retired {
                    changed |= target.idle_markers.retire_request(*form, id);
                }
                for read in &reads {
                    changed |= target.idle_markers.apply_coverage(read, false);
                }
            } else if !target.idle_markers.deferred_requests.is_empty() {
                target
                    .idle_markers
                    .prune_deferred(&server, &retired, &reads);
            }
        }
    }
    for target in entries.iter_mut() {
        if !target.idle_markers.deferred_requests.is_empty()
            && target.catalogue.request.is_none()
            && let Some(server) = attested_server(target).map(str::to_owned)
        {
            changed |= super::reconcile::publish_deferred(target, &server, now, keep_unseen);
        }
    }
    for index in 0..entries.len() {
        let (before, rest) = entries.split_at_mut(index);
        let (source, after) = rest.split_first_mut().unwrap();
        let publish = std::mem::take(&mut source.idle_markers.pending_changed);
        if !publish && !refresh_parents {
            continue;
        }
        let Some(server) = attested_server(source) else {
            continue;
        };
        for target in before.iter_mut().chain(after) {
            let restoring = target.project.is_none() && target.binding.is_none();
            if (restoring || attested_server(target) == Some(server))
                && same_tab_host(source, target)
            {
                changed |=
                    super::reconcile::share_with_parent(source, target, server, now, keep_unseen);
            }
        }
    }
    changed
}

fn refresh_idle_presentation_in(s: &State, ui: &mut Ui, now: f64, tx: &mut Tx) -> bool {
    let keep_unseen = settings::keep_unseen_subagent_idle_status(s);
    let active_index = ui.active;
    let empty_listed = HashSet::new();
    let mut changed = false;
    for index in 0..ui.entries.len() {
        let (visible, wake_deadline) = {
            let scope = super::super::strip::build_tab_scope(
                &ui.entries,
                index,
                active_index,
                s,
                &empty_listed,
            );
            ui.entries[index]
                .idle_markers
                .idle_presentation_in_scope(now, keep_unseen, &scope)
        };
        if let Some(deadline) = wake_deadline {
            tx.wake_at(deadline);
        }
        if ui.entries[index].idle_markers.last_visible != visible {
            ui.entries[index].idle_markers.last_visible = visible;
            changed = true;
        }
    }
    changed
}

pub(in crate::workspace::state) fn refresh_idle_presentation(
    s: &mut State,
    now: f64,
    tx: &mut Tx,
) -> bool {
    let Some(mut ui) = s.workspace.take() else {
        return false;
    };
    let changed = refresh_idle_presentation_in(s, &mut ui, now, tx);
    s.workspace = Some(ui);
    changed
}
