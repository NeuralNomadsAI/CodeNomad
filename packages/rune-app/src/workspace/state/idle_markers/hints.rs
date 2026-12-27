use super::super::{Entry, State, Tab, Ui};
use super::{
    ActiveHydration, ActiveHydrationReply, MAX_RETRY_REMAINING_SECS, OwnedDirectoriesFetch,
    ParentLookup, ParentLookupOutcome, ParentLookupReply, PendingHydration,
};
use crate::{Phase, backend::Backend, catalog::Project};
use codenomad_client::{
    bounded,
    stream::{SessionActivityHint, SessionActivityKind},
};
use std::collections::VecDeque;

pub(super) fn entry_knows_root(entry: &Entry, active: bool, s: &State, session_id: &str) -> bool {
    if active {
        s.screen.launcher().is_some_and(|l| {
            l.listed_sessions.contains(session_id)
                || l.linked.rows.iter().any(|row| row.id == session_id)
        })
    } else {
        entry.listed_sessions.contains(session_id)
            || entry.linked.rows.iter().any(|row| row.id == session_id)
    }
}

pub(super) fn spawn_active_hydration(
    s: &State,
    backend: Backend,
    project: Project,
    watch_id: u64,
    generation: u64,
    after: Option<String>,
    started_at: u64,
) -> ActiveHydration {
    let (out, reply) = bounded(1);
    let (cancel, cancelled) = bounded(1);
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    let workspace_id = project.id.clone();
    let captured = backend.clone();
    crate::platform::spawn(async move {
        let work = async {
            let _permit = reads.background(&cancelled).await?;
            Some(
                match backend
                    .active_sessions_from(&project, after.as_deref())
                    .await
                {
                    Ok(active) => ActiveHydrationReply::Snapshot(active),
                    Err(err) if err.is::<codenomad_client::catalog::ActiveCursorRejected>() => {
                        ActiveHydrationReply::CursorRejected
                    }
                    Err(_) => ActiveHydrationReply::TransientFailure,
                },
            )
        };
        let result = codenomad_client::runtime::until_closed(&out, work)
            .await
            .flatten();
        if let Some(reply) = result {
            let _ = out.try_send(reply);
            wake();
        }
    });
    ActiveHydration {
        workspace_id,
        backend: Some(captured),
        watch_id,
        generation,
        started_at,
        reply,
        _cancel: cancel,
    }
}

pub(super) fn spawn_pending_hydration(
    s: &State,
    backend: Backend,
    project: Project,
    watch_id: u64,
    generation: u64,
    started_at: u64,
) -> PendingHydration {
    let (out, reply) = bounded(1);
    let (cancel, cancelled) = bounded(1);
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    let workspace_id = project.id.clone();
    let captured = backend.clone();
    let scoped = Backend {
        workspace: workspace_id.clone(),
        session: String::new(),
        session_directory: None,
        ..backend
    };
    crate::platform::spawn(async move {
        let work = async {
            let _permit = reads.background(&cancelled).await?;
            Some(scoped.global_forms_only_snapshot().await)
        };
        let result = codenomad_client::runtime::until_closed(&out, work)
            .await
            .flatten();
        if let Some(snapshot) = result {
            let _ = out.try_send(snapshot);
            wake();
        }
    });
    PendingHydration {
        workspace_id,
        backend: Some(captured),
        watch_id,
        generation,
        started_at,
        reply,
        _cancel: cancel,
    }
}

pub(super) fn spawn_parent_lookup(
    s: &State,
    backend: Backend,
    project: Project,
    session_id: String,
) -> ParentLookup {
    let (out, reply) = bounded(1);
    let (cancel, cancelled) = bounded(1);
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    let sid = session_id.clone();
    let started_at = codenomad_client::stream::pending_observation();
    let workspace_id = project.id.clone();
    let req_backend = backend.clone();
    crate::platform::spawn(async move {
        let work = async {
            let _permit = reads.background(&cancelled).await?;
            Some(
                match req_backend.read_session_parent(&project, &sid).await {
                    Ok(info) => {
                        let directory =
                            (!info.directory.is_empty()).then(|| info.directory.clone());
                        let child = info.parent_id.as_ref().map(|parent_id| {
                            (
                                codenomad_client::http::ChildSession {
                                    id: sid.clone(),
                                    title: info.title,
                                    parent_id: parent_id.clone(),
                                    updated: info.updated,
                                },
                                info.directory,
                            )
                        });
                        ParentLookupReply {
                            outcome: ParentLookupOutcome::Resolved(info.parent_id),
                            child,
                            directory,
                        }
                    }
                    Err(error) => ParentLookupReply {
                        outcome: match error
                            .downcast_ref::<codenomad_client::catalog::SessionMissing>()
                        {
                            Some(missing) if missing.is_deleted() => {
                                ParentLookupOutcome::ConfirmedAbsent
                            }
                            Some(_) => ParentLookupOutcome::LocatedElsewhere,
                            None => ParentLookupOutcome::TransientFailure,
                        },
                        child: None,
                        directory: None,
                    },
                },
            )
        };
        let result = codenomad_client::runtime::until_closed(&out, work)
            .await
            .flatten();
        if let Some(outcome) = result {
            let _ = out.try_send(outcome);
            wake();
        }
    });
    ParentLookup {
        started_at,
        workspace_id,
        backend,
        session_id,
        reply,
        _cancel: cancel,
    }
}

pub(super) fn spawn_owned_dirs_fetch(
    s: &State,
    backend: Backend,
    project: Project,
    generation: u64,
) -> OwnedDirectoriesFetch {
    let (out, reply) = bounded(1);
    let (cancel, cancelled) = bounded(1);
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    let workspace_id = project.id.clone();
    let project_path = project.path.clone();
    let captured = backend.clone();
    crate::platform::spawn(async move {
        let work = async {
            let _permit = reads.background(&cancelled).await?;
            let mut workspace = backend.clone();
            workspace.workspace.clone_from(&project.id);
            match workspace.git_worktrees(false).await {
                Ok(trees) if trees.repository != codenomad_client::git::Repository::Unknown => {
                    Some(Some(
                        super::super::catalogue::families::owned_directory_keys(
                            &project_path,
                            &trees.trees,
                        ),
                    ))
                }
                _ => Some(None),
            }
        };
        let result = codenomad_client::runtime::until_closed(&out, work)
            .await
            .flatten();
        if let Some(reply) = result {
            let _ = out.try_send(reply);
            wake();
        }
    });
    OwnedDirectoriesFetch {
        workspace_id,
        backend: Some(captured),
        generation,
        reply,
        _cancel: cancel,
    }
}

pub(super) fn observe_bound_tab(
    entry: &mut Entry,
    active: bool,
    s: &State,
    now: f64,
    keep_unseen: bool,
) -> bool {
    let Tab::Workspace(saved) = &entry.saved else {
        return false;
    };
    let Some(session_id) = saved.active_session_id.as_deref() else {
        entry.idle_markers.bound_working = None;
        return false;
    };
    let working = if active {
        !s.screen.is_launcher()
            && (s.phase == Phase::Streaming
                || s.agent.as_ref().is_some_and(|a| a.online && a.running))
    } else {
        entry
            .cache
            .as_ref()
            .is_some_and(crate::workspace::cache::Cache::is_session_working)
    };
    let previous = entry
        .idle_markers
        .bound_working
        .as_ref()
        .filter(|(id, _)| id == session_id)
        .map(|(_, prev)| *prev);
    entry.idle_markers.bound_working = Some((session_id.to_owned(), working));
    let before = entry.idle_markers.status_version();
    let known_parent = entry_knows_root(entry, active, s, session_id).then_some(None);
    if working && previous != Some(true) {
        entry.idle_markers.observe_bound_working(
            session_id,
            known_parent,
            active,
            now,
            keep_unseen,
        );
    } else if !working && previous == Some(true) {
        entry
            .idle_markers
            .observe_idle(session_id, known_parent, now);
    }
    entry.idle_markers.status_version() != before
}

pub(super) fn apply_hints(
    ui: &mut Ui,
    s: &mut State,
    watch_id: u64,
    generation: u64,
    hints: VecDeque<SessionActivityHint>,
    now: f64,
    keep_unseen: bool,
) -> bool {
    let source = s
        .screen
        .launcher()
        .and_then(|l| l.catalogue_watch.as_ref().and(l.connection.as_ref()))
        .cloned();
    apply_hints_for_source(
        ui,
        s,
        source,
        true,
        watch_id,
        generation,
        hints,
        now,
        keep_unseen,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_hints_for_source(
    ui: &mut Ui,
    s: &mut State,
    source: Option<Backend>,
    is_launcher_source: bool,
    watch_id: u64,
    generation: u64,
    hints: VecDeque<SessionActivityHint>,
    now: f64,
    keep_unseen: bool,
) -> bool {
    let mut catalogue_changed = false;
    let mut seen_changed = false;
    let mut activity_changed = false;
    let active = ui.active;
    // The conversation the session header displays: the active tab's active
    // session. Live renames of it must reach `s.chat_title` (the header falls
    // back to the project path while the title is empty).
    let header_session = ui.entries.get(active).and_then(|entry| match &entry.saved {
        Tab::Workspace(w) => w.active_session_id.clone(),
        Tab::Blank | Tab::SideCar(_) => None,
    });
    let activity_overflowed = hints
        .iter()
        .any(|h| matches!(h.kind, SessionActivityKind::ActivityOverflow));
    let source_auth_blocked = is_launcher_source
        && s.screen
            .launcher()
            .is_some_and(|l| l.authentication_required);
    #[cfg(target_arch = "wasm32")]
    let source_auth_blocked = source_auth_blocked || crate::platform::pairing::required(s);
    let server = source.as_ref().and_then(super::authority::attested_backend);
    // Resolutions and moves can arrive after the originating tab has closed or without
    // reaching a parent that only inherited a subproject's pending request.
    let resolutions: Vec<_> = hints
        .iter()
        .filter_map(|hint| match &hint.kind {
            SessionActivityKind::FormResolved(id) => Some((true, id.clone())),
            SessionActivityKind::PermissionReplied(id) => Some((false, id.clone())),
            _ => None,
        })
        .collect();
    let moved_sessions: Vec<(&str, u64)> = hints
        .iter()
        .filter_map(|hint| {
            (matches!(hint.kind, SessionActivityKind::Moved) && !hint.session.is_empty())
                .then_some((hint.session.as_str(), hint.observed))
        })
        .collect();
    for (index, entry) in ui.entries.iter_mut().enumerate() {
        let matches_source = source
            .as_ref()
            .is_none_or(|conn| super::authority::entry_matches_source(entry, conn));
        let same_server =
            server.is_some_and(|id| super::authority::attested_server(entry) == Some(id));
        if !matches_source {
            if let Some(server) = server
                && !entry.idle_markers.deferred_requests.is_empty()
            {
                if !resolutions.is_empty() {
                    entry.idle_markers.prune_deferred(server, &resolutions, &[]);
                }
                if !moved_sessions.is_empty() {
                    entry
                        .idle_markers
                        .prune_deferred_moved(server, &moved_sessions);
                }
            }
            continue;
        }
        if entry.idle_markers.watch_id != watch_id
            || entry.idle_markers.watch_generation != generation
            || activity_overflowed
        {
            entry.idle_markers.watch_id = watch_id;
            entry.idle_markers.watch_generation = generation;
            entry.invalidate_owned_directories();
            entry.idle_markers.schedule_reconnect_hydration();
            activity_changed = true;
        }
        if same_server {
            for (form, id) in &resolutions {
                activity_changed |= entry.idle_markers.retire_request(*form, id);
            }
            for (sid, observed) in &moved_sessions {
                activity_changed |= entry.idle_markers.prune_moved_inherited(sid, *observed);
            }
        }
        let Some(ws_id) = entry
            .project
            .as_ref()
            .map(|p| p.id.as_str())
            .or(match &entry.saved {
                Tab::Workspace(w) => w.workspace_id.as_deref(),
                Tab::Blank | Tab::SideCar(_) => None,
            })
        else {
            continue;
        };
        let ws_id = ws_id.to_owned();
        let catalogue_source = source.as_ref().filter(|conn| {
            !hints.is_empty()
                && !source_auth_blocked
                && entry
                    .binding
                    .as_ref()
                    .is_some_and(|b| super::authority::same_backend_authority(b, conn))
        });
        for hint in hints.iter().filter(|h| h.workspace == ws_id) {
            if same_server
                && matches!(
                    hint.kind,
                    SessionActivityKind::FormResolved(_)
                        | SessionActivityKind::PermissionReplied(_)
                )
            {
                continue;
            }
            activity_changed = true;
            if hint.session.is_empty() {
                match &hint.kind {
                    SessionActivityKind::FormCreated(id) => {
                        entry.idle_markers.reconcile_request(
                            true,
                            "",
                            id,
                            (hint.directory.as_deref(), hint.observed),
                            now,
                            keep_unseen,
                        );
                        continue;
                    }
                    SessionActivityKind::FormResolved(id) => {
                        entry.idle_markers.retire_request(true, id);
                        continue;
                    }
                    _ => {}
                }
            }
            let known_parent =
                entry_knows_root(entry, index == active, s, &hint.session).then_some(None);
            match &hint.kind {
                SessionActivityKind::RootCreated { title, updated } => {
                    let Some(conn) = catalogue_source else {
                        continue;
                    };
                    // A fork can lack a location and title. Let the existing inventory
                    // settle linked locations, hidden tabs and overlapping list reads.
                    if index == active
                        && is_launcher_source
                        && let Some(l) = s.screen.launcher_mut()
                        && let Some(project) = l.project.as_ref().filter(|p| p.id == ws_id)
                        && let Some(dir) = hint.directory.as_deref()
                        && codenomad_client::same_server_path(&project.path, dir)
                        && !title.is_empty()
                    {
                        conn.client.record_session_meta(
                            &ws_id,
                            [(hint.session.clone(), dir.to_owned(), *updated)],
                        );
                        l.listed_sessions.insert(hint.session.clone());
                        l.insert_created(crate::catalog::Session {
                            id: hint.session.clone(),
                            title: title.clone(),
                        });
                        if l.is_listing() || entry.catalogue.request.is_some() {
                            entry.catalogue.schedule(now);
                        }
                    } else {
                        entry.catalogue.schedule(now);
                    }
                }
                SessionActivityKind::ChildCreated {
                    parent_id,
                    title,
                    updated,
                } => {
                    if let Some(conn) = catalogue_source {
                        conn.client.record_session_children(
                            &ws_id,
                            [codenomad_client::http::ChildSession {
                                id: hint.session.clone(),
                                title: title.clone(),
                                parent_id: parent_id.clone(),
                                updated: *updated,
                            }],
                        );
                        if let Some(dir) = &hint.directory {
                            conn.client.record_session_meta(
                                &ws_id,
                                [(hint.session.clone(), dir.clone(), *updated)],
                            );
                        }
                        catalogue_changed = true;
                    }
                }
                SessionActivityKind::Renamed(title) => {
                    if let Some(conn) = catalogue_source {
                        conn.client
                            .rename_session_node(&ws_id, &hint.session, title);
                        if is_launcher_source
                            && let Some(l) = s.screen.launcher_mut()
                            && l.project.as_ref().is_some_and(|p| p.id == ws_id)
                        {
                            let mut row_changed = false;
                            for row in l.sessions.iter_mut().chain(l.linked.rows.iter_mut()).chain(
                                l.linked
                                    .pages
                                    .as_mut()
                                    .into_iter()
                                    .flat_map(|pages| pages.rows.iter_mut()),
                            ) {
                                if row.id == hint.session && row.title != *title {
                                    row.title = title.clone();
                                    row_changed = true;
                                }
                            }
                            if row_changed {
                                l.bump_sessions_revision();
                            }
                        }
                        if index == active
                            && header_session.as_deref() == Some(hint.session.as_str())
                        {
                            s.chat_title = title.clone();
                        }
                        catalogue_changed = true;
                    }
                }
                SessionActivityKind::Working => {
                    entry.idle_markers.observe_working(
                        &hint.session,
                        known_parent,
                        now,
                        keep_unseen,
                    );
                    if let Tab::Workspace(w) = &mut entry.saved
                        && w.view.seen_interruptions.remove(&hint.session).is_some()
                    {
                        seen_changed = true;
                    }
                    if let Some(conn) = source.as_ref() {
                        conn.client
                            .set_session_interrupted_boundary(&ws_id, &hint.session, None);
                    }
                }
                SessionActivityKind::Compacting => {
                    entry.idle_markers.observe_compacting(
                        &hint.session,
                        known_parent,
                        now,
                        keep_unseen,
                    );
                    if let Tab::Workspace(w) = &mut entry.saved
                        && w.view.seen_interruptions.remove(&hint.session).is_some()
                    {
                        seen_changed = true;
                    }
                    if let Some(conn) = source.as_ref() {
                        conn.client
                            .set_session_interrupted_boundary(&ws_id, &hint.session, None);
                    }
                }
                SessionActivityKind::Interrupted => {
                    entry.idle_markers.observe_interrupted(
                        &hint.session,
                        known_parent,
                        now,
                        keep_unseen,
                    );
                }
                SessionActivityKind::Idle => {
                    entry
                        .idle_markers
                        .observe_idle(&hint.session, known_parent, now);
                }
                SessionActivityKind::PermissionAsked(request_id) => {
                    if entry.idle_markers.superseded(
                        false,
                        &hint.session,
                        request_id,
                        hint.directory.as_deref(),
                        hint.observed,
                    ) {
                        continue;
                    }
                    entry.idle_markers.observe_permission_asked(
                        &hint.session,
                        request_id.clone(),
                        known_parent,
                        now,
                        keep_unseen,
                    );
                    if let Some(dir) = hint.directory.as_deref() {
                        entry
                            .idle_markers
                            .record_request_dir(false, request_id, dir);
                    }
                    entry.idle_markers.stamp_pending_hint(
                        false,
                        &hint.session,
                        request_id,
                        hint.observed,
                    );
                }
                SessionActivityKind::PermissionReplied(request_id) => {
                    entry
                        .idle_markers
                        .observe_permission_replied(&hint.session, request_id);
                }
                SessionActivityKind::FormCreated(form_id) => {
                    if entry.idle_markers.superseded(
                        true,
                        &hint.session,
                        form_id,
                        hint.directory.as_deref(),
                        hint.observed,
                    ) {
                        continue;
                    }
                    entry.idle_markers.observe_form_created(
                        &hint.session,
                        form_id.clone(),
                        known_parent,
                        now,
                        keep_unseen,
                    );
                    if let Some(dir) = hint.directory.as_deref() {
                        entry.idle_markers.record_request_dir(true, form_id, dir);
                    }
                    entry.idle_markers.stamp_pending_hint(
                        true,
                        &hint.session,
                        form_id,
                        hint.observed,
                    );
                }
                SessionActivityKind::FormResolved(form_id) => {
                    entry
                        .idle_markers
                        .observe_form_resolved(&hint.session, form_id);
                }
                SessionActivityKind::Retrying { attempt, details } => {
                    let wall_now_ms = crate::workspace::now_epoch_ms();
                    let remaining_secs = (details.next_ms.saturating_sub(wall_now_ms) as f64
                        / 1000.0)
                        .min(MAX_RETRY_REMAINING_SECS);
                    entry.idle_markers.observe_retrying(
                        &hint.session,
                        now + remaining_secs,
                        *attempt,
                        details.clone(),
                        known_parent,
                        now,
                        keep_unseen,
                    );
                    if let Tab::Workspace(w) = &mut entry.saved
                        && w.view.seen_interruptions.remove(&hint.session).is_some()
                    {
                        seen_changed = true;
                    }
                    if let Some(conn) = source.as_ref() {
                        conn.client
                            .set_session_interrupted_boundary(&ws_id, &hint.session, None);
                    }
                }
                SessionActivityKind::Deleted => {
                    if let Some(conn) = source.as_ref()
                        && entry
                            .binding
                            .as_ref()
                            .is_some_and(|b| super::authority::same_backend_authority(b, conn))
                    {
                        crate::preview::on_catalogue_session_deleted(
                            s,
                            &hint.session,
                            &entry.key,
                            conn,
                        );
                    }
                    entry
                        .idle_markers
                        .publish_deleted_queues(&hint.session, hint.observed);
                    entry.idle_markers.remove(&hint.session);
                    if let Tab::Workspace(w) = &mut entry.saved
                        && w.view.seen_interruptions.remove(&hint.session).is_some()
                    {
                        seen_changed = true;
                    }
                    if is_launcher_source {
                        s.session_snapshots.remove_session(&ws_id, &hint.session);
                    }
                    match entry.binding.as_ref().or(source.as_ref()) {
                        Some(owner) => s.saved_form_drafts.remove_session_on(
                            &owner.base,
                            &ws_id,
                            &hint.session,
                        ),
                        None => s.saved_form_drafts.remove_session(&ws_id, &hint.session),
                    }
                    if let Some(conn) = source.as_ref() {
                        conn.client
                            .remove_session_archived_flag(&ws_id, &hint.session);
                        conn.client.remove_session_node(&ws_id, &hint.session);
                    }
                    // The shown conversation keeps its row until `session_actions` leaves
                    // it: the row tells which conversation comes next.
                    let shown = is_launcher_source
                        && !s.screen.is_launcher()
                        && s.screen.launcher().is_some_and(|l| !l.pending)
                        && header_session.as_deref() == Some(hint.session.as_str());
                    if shown {
                        s.session_actions.note_deleted_elsewhere(&hint.session);
                    }
                    if is_launcher_source
                        && !shown
                        && let Some(l) = s.screen.launcher_mut()
                        && l.project.as_ref().is_some_and(|p| p.id == ws_id)
                    {
                        let before = l.sessions.len() + l.linked.rows.len();
                        l.search_results.forget_session(&hint.session);
                        l.sessions.retain(|row| row.id != hint.session);
                        l.linked.rows.retain(|row| row.id != hint.session);
                        l.listed_sessions.remove(&hint.session);
                        l.visits.forget(std::slice::from_ref(&hint.session));
                        if l.sessions.len() + l.linked.rows.len() != before {
                            l.bump_sessions_revision();
                        }
                        catalogue_changed = true;
                    }
                }
                SessionActivityKind::Moved => {
                    entry.idle_markers.observe_moved(&hint.session);
                    activity_changed = true;
                    if is_launcher_source
                        && let Some(l) = s.screen.launcher_mut()
                        && l.project.as_ref().is_some_and(|p| p.id == ws_id)
                    {
                        l.search_results.invalidate_catalogue();
                        catalogue_changed = true;
                    }
                }
                SessionActivityKind::Archived | SessionActivityKind::Unarchived => {
                    let archived = matches!(hint.kind, SessionActivityKind::Archived);
                    if let Some(conn) = source.as_ref() {
                        conn.client
                            .set_session_archived_flag(&ws_id, &hint.session, archived);
                        catalogue_changed = true;
                    }
                    if is_launcher_source
                        && s.screen
                            .launcher()
                            .is_some_and(|l| l.project.as_ref().is_some_and(|p| p.id == ws_id))
                    {
                        crate::workspace::hooks::on_session_archive_changed(
                            s,
                            &hint.session,
                            archived,
                        );
                    }
                }
                SessionActivityKind::Reconnect | SessionActivityKind::ActivityOverflow => {
                    entry.invalidate_owned_directories();
                    entry.idle_markers.schedule_reconnect_hydration();
                }
                SessionActivityKind::ResetWorkspace => {
                    entry.invalidate_owned_directories();
                    entry.idle_markers.reset_working_on_reconnect();
                }
            }
            if let Some(dir) = &hint.directory {
                activity_changed |=
                    entry
                        .idle_markers
                        .set_directory_at(&hint.session, dir, hint.observed);
            }
        }
    }
    if seen_changed {
        ui.changed();
    }
    catalogue_changed || activity_changed
}
