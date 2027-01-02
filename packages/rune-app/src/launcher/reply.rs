use super::{
    Reply, Restored, apply_connected_with_meta, choose_destination, connection, disconnected,
    saved_server,
    sessions::{self, bind, bind_created, dismiss_origin_panel, retire_session, select_again},
    stream::{spawn_detached_reconcile, spawn_detached_reconcile_with},
};
#[cfg(target_arch = "wasm32")]
use super::{linked, reopen};
use crate::{
    Phase, State,
    backend::Backend,
    catalog::{Project, Session, Sessions},
    history::Result,
    settings::notification_routing::Category,
};
use rune::{Tx, edit::TextEdit};
use std::collections::{HashMap, HashSet};

fn notify_error(s: &mut State, category: Category, key: &'static str) {
    if let Some(source) = crate::settings::notification_source(s) {
        let body = super::opencode_update::announcement(s, key);
        s.notifications
            .enqueue_outcome(source, category, None, body, true);
    }
}

pub(super) struct ReplyContext {
    pub(super) selected: Option<String>,
    pub(super) blocked: bool,
    #[cfg(target_arch = "wasm32")]
    pub(super) pairing_required: bool,
    pub(super) protected_ids: HashSet<String>,
    pub(super) temporary_cleanup: Option<(Backend, String, Option<String>)>,
    pub(super) stale_connection: bool,
    /// The job restored a saved tab rather than opening a folder.
    pub(super) restoring: bool,
    pub(super) pending_stream_generation: u64,
    pub(super) stopped_during_pending: HashMap<String, (bool, bool)>,
    pub(super) stopped_during_pending_overflow: bool,
    pub(super) pending_selection: Option<super::selection::PendingSelection>,
}

/// Applies one completed launcher job reply. Returns `true` when it handled an early exit
/// (having already called `tx.instant()`), or `false` to run post-reply bookkeeping.
pub(super) fn apply(s: &mut State, result: Result<Reply>, ctx: ReplyContext, tx: &mut Tx) -> bool {
    let ReplyContext {
        selected,
        blocked,
        #[cfg(target_arch = "wasm32")]
        pairing_required,
        protected_ids,
        temporary_cleanup,
        stale_connection,
        restoring,
        pending_stream_generation,
        stopped_during_pending,
        stopped_during_pending_overflow,
        pending_selection,
    } = ctx;
    let mut sel = pending_selection
        .map(super::selection::PendingSelection::into_reply_parts)
        .unwrap_or_default();
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    match result {
        #[cfg(not(target_arch = "wasm32"))]
        Ok(Reply::Paired(b, projects, server_id, saved, version_meta)) => {
            if !stale_connection {
                l.remember_pairing(saved);
                apply_connected_with_meta(
                    s,
                    b,
                    Some(projects),
                    server_id,
                    version_meta,
                    selected,
                    tx,
                );
            }
        }
        Ok(Reply::Connected(b, projects, server_id, version_meta)) => {
            if !stale_connection {
                apply_connected_with_meta(
                    s,
                    b,
                    Some(projects),
                    server_id,
                    version_meta,
                    selected,
                    tx,
                );
            }
        }
        Ok(Reply::SavedServerConnected(
            backend,
            projects,
            server_id,
            version_meta,
            recents,
            browse,
        )) => {
            if !stale_connection && let Some(server) = &mut l.saved_server {
                server.recent_folders = saved_server::SavedHistory::connected(
                    &mut l.saved_histories,
                    &backend,
                    recents,
                );
                server.profile.tls_pin = backend.client.relay_tls_pin().cloned();
                apply_connected_with_meta(
                    s,
                    backend,
                    Some(projects),
                    server_id,
                    version_meta,
                    selected,
                    tx,
                );
                if browse
                    && s.screen.is_launcher()
                    && s.screen
                        .launcher()
                        .is_some_and(|l| l.saved_server.is_some() && l.project.is_none())
                {
                    super::browse(s, tx);
                }
            }
        }
        Ok(Reply::SavedServerForgotten) => {
            if !stale_connection && l.saved_server.is_some() && l.project.is_none() {
                l.connection = None;
                l.server_id = None;
                l.catalogue_watch = None;
                l.authentication_required = false;
                saved_server::connect(l);
            }
        }
        Ok(Reply::ConnectFailed {
            error,
            password_required,
            clear_saved_pairing,
        }) => {
            l.adopt_recovered_for = None;
            if sel.rebinding_failed && s.phase == Phase::Reconnecting {
                s.phase = Phase::Failed;
            }
            l.error = Some(error);
            l.password_required = password_required;
            #[cfg(not(target_arch = "wasm32"))]
            if l.saved_server.is_none() && error == "remoteBrowse.tlsPinMismatch" {
                l.pin_mismatch_origin =
                    crate::platform::paired_device::normalize_https_origin(&l.address.text);
            }
            #[cfg(not(target_arch = "wasm32"))]
            if clear_saved_pairing && !stale_connection {
                l.saved_pairing_origin = None;
                l.saved_pairing = None;
            }
            #[cfg(target_arch = "wasm32")]
            let _ = clear_saved_pairing;
        }
        Ok(Reply::AuthenticationExpired(expired)) => {
            if sel.rebinding_failed && s.phase == Phase::Reconnecting {
                s.phase = Phase::Failed;
            }
            crate::settings::authentication_required(s, &expired);
        }
        Ok(Reply::Opened(opening, rows, restored)) => {
            let project = opening.project.clone();
            if stale_connection && temporary_cleanup.is_some() {
                drop(opening);
                if let Some((backend, path, req_id)) = temporary_cleanup {
                    let abandon = s.temporary.queue_abandon_fn();
                    abandon(s, backend, path, req_id);
                }
                tx.instant();
                return true;
            }
            if opening.adopt().is_err() {
                l.error = Some("rune.open_error");
                if let Some((backend, path, req_id)) = temporary_cleanup {
                    let abandon = s.temporary.queue_abandon_fn();
                    abandon(s, backend, path, req_id);
                }
                tx.instant();
                return true;
            }
            // Only an explicit open records recent history; restoring a saved tab does not.
            if !project.temporary
                && !restoring
                && !stale_connection
                && !stopped_during_pending.contains_key(&project.id)
            {
                super::menus::remember_recent(s, &project.path, super::recent::now_epoch_ms());
            }
            finish_opened(
                s,
                project,
                rows,
                restored,
                stale_connection,
                pending_stream_generation,
                &stopped_during_pending,
                stopped_during_pending_overflow,
                tx,
            );
        }
        Ok(Reply::RestoredProject(project, rows, restored)) => {
            finish_opened(
                s,
                project,
                rows,
                restored,
                stale_connection,
                pending_stream_generation,
                &stopped_during_pending,
                stopped_during_pending_overflow,
                tx,
            );
        }
        Ok(Reply::Listed(workspace_id, rows, cursor)) => {
            let matches_current = l.project.as_ref().is_some_and(|p| p.id == workspace_id);
            let stopped_in_flight = stopped_during_pending_overflow
                || stopped_during_pending.contains_key(&workspace_id);
            if matches_current && !stopped_in_flight {
                let listed_ids: HashSet<String> =
                    rows.rows.iter().map(|row| row.id.clone()).collect();
                let record_present = !l.authentication_required && !stale_connection;
                if let Some(cursor) = cursor {
                    l.consume_cursor(&cursor);
                    l.apply_listing(rows, true, selected.as_deref());
                    if l.next.is_none() {
                        l.check_omitted_visits();
                    }
                } else if cfg!(target_os = "windows")
                    || l.creation_uncertain_linked.is_some() && cfg!(not(target_arch = "wasm32"))
                {
                    l.apply_directory_refresh_preserving(rows, selected.as_deref(), &protected_ids);
                    crate::workspace::schedule_catalogue(s);
                } else {
                    l.apply_listing_preserving(rows, false, selected.as_deref(), &protected_ids);
                    if l.next.is_none() {
                        l.check_omitted_visits();
                    }
                    #[cfg(target_arch = "wasm32")]
                    linked::load(s);
                    // Child sessions come only with the full inventory.
                    #[cfg(not(target_arch = "wasm32"))]
                    crate::workspace::schedule_catalogue(s);
                }
                if record_present && !listed_ids.is_empty() {
                    crate::workspace::note_restored_draft_sessions_present(s, &listed_ids);
                }
            }
        }
        Ok(Reply::Created(b, title, slug, submitted, dismiss, ticket, proof)) => {
            if !submitted.is_empty() && l.title.text == submitted {
                l.title = TextEdit::new("");
                l.show_title = false;
            }
            let superseded = ticket.is_some_and(|t| t != s.notifications.navigation_ticket());
            let stopped_in_flight = stopped_during_pending_overflow
                || stopped_during_pending.contains_key(&b.workspace);
            let created_id = b.session.clone();
            let auth_required_now = l.authentication_required;
            if blocked || superseded || auth_required_now || stopped_in_flight {
                if !stopped_in_flight {
                    l.insert_created(Session {
                        id: b.session,
                        title,
                    });
                    l.search_results.invalidate();
                }
            } else if stale_connection {
                let session_id = b.session;
                l.insert_created(Session {
                    id: session_id.clone(),
                    title,
                });
                l.search_results.invalidate();
                l.rebind_after_send = None;
                l.adopt_recovered_for = Some((session_id.clone(), ticket));
                dismiss_origin_panel(s, dismiss, tx);
                choose_destination(s, session_id, ticket, tx);
            } else {
                dismiss_origin_panel(s, dismiss, tx);
                bind_created(s, b, title, &slug, proof, tx);
            }
            if !stopped_in_flight && !auth_required_now && !stale_connection {
                let mut present = HashSet::new();
                present.insert(created_id.clone());
                crate::workspace::note_restored_draft_sessions_present(s, &present);
            }
            if !stopped_in_flight {
                crate::workspace::schedule_blank_cleanup(s, &created_id);
            }
        }
        Ok(Reply::CreatedUnbound(session, submitted)) => {
            if !submitted.is_empty() && l.title.text == submitted {
                l.title = TextEdit::new("");
                l.show_title = false;
            }
            let stopped_in_flight = stopped_during_pending_overflow
                || l.project
                    .as_ref()
                    .is_some_and(|p| stopped_during_pending.contains_key(&p.id));
            let created_id = session.id.clone();
            if !stopped_in_flight {
                l.insert_created(session);
                l.search_results.invalidate();
            }
            l.error = Some("sessionList.reload.error");
            notify_error(s, Category::Sessions, "sessionList.reload.error");
            if !stopped_in_flight {
                crate::workspace::schedule_blank_cleanup(s, &created_id);
            }
        }
        Ok(Reply::CreatePrecheckFailed) => {
            l.error = Some("sessionList.reload.error");
            notify_error(s, Category::Sessions, "sessionList.reload.error");
        }
        Ok(Reply::CreateRejected) => {
            l.error = Some("rune.create_error");
            notify_error(s, Category::Sessions, "rune.create_error");
        }
        Ok(Reply::CreateUncertainLinked(directory)) => {
            l.creation_uncertain = true;
            l.creation_uncertain_linked = Some(directory);
            l.linked.mark_reload();
            l.error = Some("rune.create_error");
            notify_error(s, Category::Sessions, "rune.create_error");
        }
        Ok(Reply::Selected(_occurrence, missing, selection, dismiss)) => {
            let selection_blocked = blocked;
            // A manual reload can prove a move before the stream reports it.
            let moved = selected.as_ref().filter(|id| {
                selection.is_none() && missing.iter().any(|(m, deleted)| m == *id && !deleted)
            });
            if let Some(id) = moved
                && (stale_connection || s.composer.pending() || s.status_permissions.writing())
            {
                l.rebind_after_send = Some(id.clone());
                tx.instant();
                return true;
            }
            let unavailable_ids: Vec<String> = missing.iter().map(|(id, _)| id.clone()).collect();
            l.sessions.retain(|row| !unavailable_ids.contains(&row.id));
            l.linked
                .rows
                .retain(|row| !unavailable_ids.contains(&row.id));
            if !unavailable_ids.is_empty() {
                l.bump_sessions_revision();
            }
            if let Some(pages) = &mut l.linked.pages {
                pages.rows.retain(|row| !unavailable_ids.contains(&row.id));
            }
            l.search_results
                .rows
                .retain(|row| !unavailable_ids.contains(&row.id));
            l.listed_sessions.retain(|id| !unavailable_ids.contains(id));
            let unavailable_project = (!unavailable_ids.is_empty())
                .then(|| l.project.as_ref().map(|project| project.id.clone()))
                .flatten();
            if let (Some(conn), Some(project)) = (&l.connection, &l.project) {
                for id in &unavailable_ids {
                    conn.client.remove_session_node(&project.id, id);
                }
            }
            l.visits.forget(&unavailable_ids);
            if let Some((backend, _, _, verified, _)) = &selection {
                l.visits.verified(&backend.session, *verified);
            }
            if l.adopt_recovered_for
                .as_ref()
                .is_some_and(|(id, _)| unavailable_ids.contains(id))
            {
                l.adopt_recovered_for = None;
            }
            if let Some(project_id) = unavailable_project {
                for id in &unavailable_ids {
                    s.session_snapshots.remove_session(&project_id, id);
                }
            }
            if let Some(id) = selected.as_deref().filter(|id| {
                (s.phase == Phase::Failed || sel.rebinding_failed || moved.is_some())
                    && unavailable_ids.iter().any(|m| m == id)
            }) {
                let is_deleted = missing.iter().any(|(m, deleted)| m == id && *deleted);
                retire_session(s, id, is_deleted);
                for (other, deleted) in &missing {
                    if *deleted && other != id {
                        crate::workspace::recover_missing_session_draft(s, other);
                    }
                }
                tx.instant();
                return true;
            }
            let mut recovered_any = false;
            for (id, deleted) in &missing {
                if *deleted {
                    recovered_any |= crate::workspace::recover_missing_session_draft(s, id);
                }
            }
            let auth_required = s
                .screen
                .launcher()
                .is_some_and(|l| l.authentication_required);
            #[cfg(target_arch = "wasm32")]
            let auth_required = auth_required || pairing_required;
            if let Some((b, title, visit, _, slug)) = selection.filter(|(b, _, _, _, _)| {
                !auth_required
                    && !stopped_during_pending_overflow
                    && !stopped_during_pending.contains_key(&b.workspace)
                    && (!selection_blocked
                        || (s.phase == Phase::Failed || sel.rebinding_failed)
                            && selected.as_deref() == Some(b.session.as_str()))
            }) {
                let retry_ticket = if let Some(l) = s.screen.launcher_mut() {
                    l.show_title = false;
                    if l.adopt_recovered_for
                        .as_ref()
                        .is_some_and(|(id, _)| id == b.session.as_str())
                    {
                        l.adopt_recovered_for
                            .as_ref()
                            .and_then(|(_, ticket)| *ticket)
                    } else {
                        l.adopt_recovered_for = None;
                        None
                    }
                } else {
                    None
                };
                if stale_connection {
                    if sel.rebinding_failed && s.phase == Phase::Reconnecting {
                        s.phase = Phase::Failed;
                    }
                    dismiss_origin_panel(s, dismiss, tx);
                    select_again(
                        s,
                        b.session,
                        sel.ticket.or(retry_ticket),
                        sel.close_mission_reader,
                        sel.mission_navigation,
                        tx,
                    );
                } else {
                    if sel.cold.as_ref().is_some_and(|c| c.needs_retry()) {
                        let ticket = sel
                            .ticket
                            .unwrap_or_else(|| s.notifications.navigation_ticket());
                        sessions::retry_cold_selection(
                            s,
                            sel.cold.take().unwrap(),
                            dismiss,
                            ticket,
                            sel.close_mission_reader,
                            sel.mission_navigation.take(),
                            sel.rebinding_failed,
                        );
                        tx.instant();
                        return true;
                    }
                    let restored = sel.cold.as_ref().is_some_and(|c| c.restored);
                    let cold = sel.cold.and_then(|pending| pending.confirmed(&b));
                    dismiss_origin_panel(s, dismiss, tx);
                    if sel.close_mission_reader {
                        crate::workspace::close_mission_reader(s);
                    }
                    sessions::bind_selected(s, b, title, visit, &slug, cold, tx);
                    if !restored && !sel.rebinding_failed {
                        super::menus::touch_active_recent(s);
                    }
                    sessions::reveal_mission_question(
                        s,
                        sel.mission_navigation.and_then(|nav| nav.question),
                    );
                }
            } else if let Some((id, step)) = sel.unanswered.take().filter(|(id, _)| {
                // The conversation on screen keeps what it shows; only another one is awaited.
                !auth_required
                    && !selection_blocked
                    && !stopped_during_pending_overflow
                    && s.screen
                        .launcher()
                        .and_then(|l| l.project.as_ref())
                        .is_some_and(|p| !stopped_during_pending.contains_key(&p.id))
                    && !sel.rebinding_failed
                    && (s.screen.is_launcher() || selected.as_deref() != Some(id.as_str()))
            }) {
                dismiss_origin_panel(s, dismiss, tx);
                sessions::await_answer(s, id, step, sel, stale_connection, tx);
            } else {
                if let Some(l) = s.screen.launcher_mut() {
                    l.adopt_recovered_for = None;
                }
                if sel.rebinding_failed && s.phase == Phase::Reconnecting {
                    s.phase = Phase::Failed;
                }
                super::selection::restore_aborted_warm_preview(s, sel.had_warm_preview, tx);
                if !selection_blocked {
                    if let Some(l) = s.screen.launcher_mut() {
                        l.error = Some("sessionList.reload.error");
                    }
                    if !recovered_any {
                        notify_error(s, Category::Sessions, "sessionList.reload.error");
                    }
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        Ok(Reply::Reopened(opening, backend, title, slug)) => {
            if !l.authentication_required && !pairing_required && !stale_connection {
                let id = opening.project.id.clone();
                l.failed_detached_workspaces.remove(&id);
                let stopped_in_flight = stopped_during_pending.contains_key(&id);
                let current_stream_generation = l.workspace_stream_generation;
                let needs_reconcile = !stopped_in_flight
                    && (stopped_during_pending_overflow
                        || (current_stream_generation % 2 == 1
                            && pending_stream_generation != current_stream_generation));
                if !stopped_in_flight {
                    if !stopped_during_pending_overflow
                        && let Some((reconcile_generation, opened_after, _)) =
                            &mut l.detached_reconcile
                        && pending_stream_generation == *reconcile_generation
                    {
                        opened_after.insert(id.clone());
                    } else if let Some((reconcile_generation, mut opened_after, _)) =
                        l.detached_reconcile.take()
                    {
                        opened_after.remove(&id);
                        spawn_detached_reconcile_with(l, reconcile_generation, opened_after);
                    }
                }
                if !stopped_in_flight {
                    reopen::apply(s, opening, backend, title, &slug);
                } else {
                    s.phase = Phase::RestoreFailed;
                    s.status_permissions.detach();
                    if let Some(agent) = s.agent.as_mut() {
                        agent.mark_scope_missing();
                    }
                }
                if stopped_in_flight {
                    crate::workspace::deliver_detached_events(
                        s,
                        &[codenomad_client::transport::WorkspaceEvent::Stopped {
                            workspace_id: id,
                            deleted: false,
                            temporary_retained: false,
                        }],
                    );
                } else if needs_reconcile
                    && current_stream_generation % 2 == 1
                    && crate::workspace::has_detached_panels(s)
                    && s.screen
                        .launcher()
                        .is_some_and(|l| l.detached_reconcile.is_none())
                {
                    let _ = crate::workspace::set_detached_online(s, false);
                    if let Some(l) = s.screen.launcher_mut() {
                        spawn_detached_reconcile(l, current_stream_generation);
                    }
                }
            } else if pairing_required && !stale_connection {
                s.phase = Phase::WorkspaceMissing;
            }
        }
        Ok(Reply::Placed(backend, title, slug, confirmed, attempted)) => {
            if selected.as_deref() == Some(backend.session.as_str()) {
                let auth_required = l.authentication_required;
                l.error = (!confirmed).then_some("sessionList.worktreeMove.error");
                crate::workspace::schedule_catalogue(s);
                if !auth_required
                    && !stopped_during_pending_overflow
                    && !stopped_during_pending.contains_key(&backend.workspace)
                    && (attempted
                        || crate::git::placement(s) != Some(slug.as_str())
                        || s.phase == Phase::Failed)
                {
                    if stale_connection {
                        choose_destination(s, backend.session, None, tx);
                    } else {
                        bind(s, backend, title, None, &slug, tx);
                    }
                }
            }
        }
        Ok(Reply::PlacementUnconfirmed(origin, family)) => {
            let current = l
                .connection
                .as_ref()
                .is_some_and(|backend| super::placement::server(backend) == origin);
            s.git.hold_placement_for(origin, family);
            if current {
                l.error = Some("sessionList.worktreeMove.error");
                crate::workspace::schedule_catalogue(s);
            }
        }
        Ok(Reply::PlacementReconciled(backend, title, slug, family)) => {
            let auth_required = l.authentication_required;
            if !stale_connection && !auth_required && super::placement::can_reconcile(&backend) {
                crate::git::release_placement(s, &backend.base, &family);
            }
            crate::workspace::schedule_catalogue(s);
            if !auth_required
                && !stopped_during_pending_overflow
                && !stopped_during_pending.contains_key(&backend.workspace)
                && (crate::git::placement(s) != Some(slug.as_str()) || s.phase == Phase::Failed)
            {
                if stale_connection {
                    choose_destination(s, backend.session, None, tx);
                } else {
                    bind(s, backend, title, None, &slug, tx);
                }
            }
        }
        Err(error) => {
            l.adopt_recovered_for = None;
            if sel.rebinding_failed && s.phase == Phase::Reconnecting {
                s.phase = Phase::Failed;
            }
            if stale_connection && l.resume_after_job {
                l.error = None;
                super::selection::restore_aborted_warm_preview(s, sel.had_warm_preview, tx);
            } else {
                let key = match error.to_string().as_str() {
                    "rune.connect_error" => "rune.connect_error",
                    "rune.list_error" => "rune.list_error",
                    "rune.create_error" => "rune.create_error",
                    "rune.restore_error" => "rune.restore_error",
                    "sessionList.reload.error" => "sessionList.reload.error",
                    "sessionList.worktreeMove.error" => "sessionList.worktreeMove.error",
                    _ => "rune.open_error",
                };
                if key == "rune.create_error" {
                    l.creation_uncertain = true;
                }
                if key == "rune.list_error" && l.connection.is_some() {
                    l.projects_stale = true;
                }
                l.error = Some(key);
                super::opencode_update::record(l, &error, temporary_cleanup.is_some());
                super::selection::restore_aborted_warm_preview(s, sel.had_warm_preview, tx);
                if key == "rune.restore_error" {
                    crate::workspace::clear_failed_background_restore(s);
                }
                if matches!(key, "rune.restore_error" | "rune.open_error") {
                    notify_error(s, Category::Projects, key);
                } else if matches!(key, "sessionList.reload.error" | "rune.create_error") {
                    notify_error(s, Category::Sessions, key);
                }
                // Opening again under a conversation on screen failed: Retry takes it up.
                if key == "rune.restore_error" && !s.screen.is_launcher() {
                    #[cfg(target_arch = "wasm32")]
                    {
                        s.phase = Phase::RestoreFailed;
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        s.phase = Phase::Failed;
                    }
                    s.status_permissions.detach();
                    if let Some(agent) = s.agent.as_mut() {
                        agent.mark_scope_missing();
                    }
                }
                super::opencode_update::reread(s);
                #[cfg(target_arch = "wasm32")]
                if !crate::platform::pairing::required(s) {
                    crate::platform::pairing::observe(s);
                }
            }
        }
    }
    false
}

/// A project with no conversation to bind is ready; a conversation still on screen keeps its phase.
fn show_empty(s: &mut State) {
    if s.screen.is_launcher() {
        s.phase = Phase::Ready;
    }
    crate::files::project_opened(s);
    crate::workspace::restore_files_mode(s);
}

#[allow(clippy::too_many_arguments)]
fn finish_opened(
    s: &mut State,
    project: Project,
    rows: Sessions,
    restored: Restored,
    stale_connection: bool,
    pending_stream_generation: u64,
    stopped_during_pending: &HashMap<String, (bool, bool)>,
    stopped_during_pending_overflow: bool,
    tx: &mut Tx,
) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    l.reset_folder_fields(&project);
    l.removed_recents
        .retain(|path| !codenomad_client::same_server_path(path, &project.path));
    l.set_project(Some(project.clone()));
    l.linked = Default::default();
    l.creation_uncertain = false;
    l.creation_uncertain_linked = None;
    l.rebind_after_send = None;
    l.failed_detached_workspaces.remove(&project.id);
    let stopped_meta = stopped_during_pending.get(&project.id).copied();
    let stopped_in_flight = stopped_meta.is_some();
    let current_stream_generation = l.workspace_stream_generation;
    let needs_reconcile = !stopped_in_flight
        && (stopped_during_pending_overflow
            || (current_stream_generation % 2 == 1
                && pending_stream_generation != current_stream_generation));
    if !stopped_in_flight {
        if !stopped_during_pending_overflow
            && let Some((reconcile_generation, opened_after, _)) = &mut l.detached_reconcile
            && pending_stream_generation == *reconcile_generation
        {
            opened_after.insert(project.id.clone());
        } else if !l.authentication_required
            && let Some((reconcile_generation, mut opened_after, _)) = l.detached_reconcile.take()
        {
            opened_after.remove(&project.id);
            spawn_detached_reconcile_with(l, reconcile_generation, opened_after);
        }
    }
    connection::watch_catalogue(l);
    l.apply_listing(rows, false, None);
    let auth_required = l.authentication_required;
    crate::workspace::opened(s, &project);
    match restored {
        Restored::Bound(bound) if !auth_required && !stopped_in_flight => {
            let (backend, title, slug, proof) = *bound;
            if stale_connection {
                choose_destination(s, backend.session, None, tx);
            } else {
                sessions::bind_restored(s, backend, title, &slug, proof, tx);
            }
        }
        Restored::Bound(..) if stopped_in_flight => {
            crate::files::project_opened(s);
            crate::workspace::restore_files_mode(s);
        }
        Restored::Bound(..) => {}
        Restored::Missing(id, is_deleted) => {
            retire_session(s, &id, is_deleted);
            show_empty(s);
        }
        Restored::Empty => show_empty(s),
    }
    if !auth_required
        && stopped_meta.is_none()
        && let Some((backend, listed)) = s
            .screen
            .launcher()
            .and_then(|l| Some((l.connection.clone()?, l.listed_sessions.clone())))
    {
        let empty = HashSet::new();
        let verified_listed = if stale_connection { &empty } else { &listed };
        crate::workspace::check_restored_draft_sessions(s, &backend, &project, verified_listed);
    }
    disconnected::clear_for_workspace(s, &project.id);
    if let Some((deleted, temporary_retained)) = stopped_meta {
        let _ = crate::workspace::detach_stopped_temporary(
            s,
            &project.id,
            deleted,
            temporary_retained,
            tx,
        );
        crate::workspace::deliver_detached_events(
            s,
            &[codenomad_client::transport::WorkspaceEvent::Stopped {
                workspace_id: project.id,
                deleted,
                temporary_retained,
            }],
        );
    } else if needs_reconcile
        && !auth_required
        && current_stream_generation % 2 == 1
        && crate::workspace::has_detached_panels(s)
        && s.screen
            .launcher()
            .is_some_and(|l| l.detached_reconcile.is_none())
    {
        let _ = crate::workspace::set_detached_online(s, false);
        if let Some(l) = s.screen.launcher_mut() {
            spawn_detached_reconcile(l, current_stream_generation);
        }
    }
    #[cfg(target_arch = "wasm32")]
    linked::load(s);
}
