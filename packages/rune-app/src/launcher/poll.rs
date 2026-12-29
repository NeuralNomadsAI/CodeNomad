use super::{
    Reply, VersionMeta, can_change_session, choose_destination, clone, connection, disconnected,
    linked, menus, meta, reply, search, selection, server_add, sessions::protected_session_ids,
    stream, visits,
};
use crate::{Phase, State, backend::Backend, catalog::Project};
use rune::{Tx, edit::TextEdit};
use std::collections::HashSet;

pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let meta_changed = meta::poll(s);
    let menu_unavailable = !s.launcher_replaces_project()
        || s.screen
            .launcher()
            .is_none_or(|l| l.connection.is_none() || l.authentication_required);
    let sidecars_started = if !menu_unavailable
        || s.screen
            .launcher()
            .is_some_and(|l| l.connection.is_none() || l.authentication_required)
    {
        crate::settings::ensure_sidecars_loaded(s)
    } else {
        false
    };
    let wake = s.wake.clone();
    let home_visible = !menu_unavailable;
    #[cfg(target_arch = "wasm32")]
    let home_visible = home_visible && !crate::platform::notifications_web::hidden();
    let catalogue_visible = home_visible || s.shell.new_instance_launcher.is_open(&s.input_scope);
    let remote_sidecars_changed = s
        .screen
        .launcher_mut()
        .is_some_and(|l| super::remote_sidecars::poll(l, catalogue_visible, &wake, tx));
    let menu_changed = meta_changed
        | remote_sidecars_changed
        | rune_theme_codenomad::action_menu::poll(s, menus::recent_menu_state, tx)
        | clone::poll(s, tx)
        | disconnected::poll(s, tx)
        | sidecars_started;
    // Drop reads overlapping a write before poll_recent_save retires that write.
    let history_changed = s
        .screen
        .launcher_mut()
        .is_some_and(|l| super::remote_recents::poll(l, catalogue_visible));
    let save_changed = menus::poll_recent_save(s) | menus::poll_sidecar_recent_save(s);
    let dismiss_menu = s
        .screen
        .launcher()
        .and_then(|l| l.open_recent_menu.as_ref())
        .is_some_and(|key| {
            menu_unavailable
                || !super::recent::collect_recent_entries(s)
                    .iter()
                    .any(|entry| entry.menu_key() == *key)
        });
    if dismiss_menu {
        menus::dismiss_recent_menu(s, tx);
    }
    let search_changed = search::poll(s);
    if search_changed {
        let prune = s.session_actions.prune_filtered_selection_fn();
        prune(s);
    }
    let browser_changed = super::remote_sidecars::poll_device_tabs(s, tx)
        | menu_changed
        | dismiss_menu
        | history_changed
        | save_changed
        | search_changed
        | (cfg!(target_arch = "wasm32") && linked::poll(s));
    let selected = crate::workspace::active_session(s).map(str::to_owned);
    let mut relayed = stream::poll_catalogue_stream(s, tx);
    relayed |= super::opencode_update::poll(s, tx);
    // Before a deferred rebind, which would ask for the folder the server dropped.
    #[cfg(not(target_arch = "wasm32"))]
    {
        relayed |= reopen_lost(s);
    }
    let loaded = crate::workspace::session_loaded(s);
    let deferred_rebind = s.screen.launcher().and_then(|l| {
        let id = l.rebind_after_send.as_ref()?;
        if l.authentication_required
            || (loaded && s.screen.is_launcher())
            || crate::workspace::active_session(s) != Some(id.as_str())
        {
            return Some(None);
        }
        // Rebinding the conversation on screen would drop the one still awaited.
        if !s.composer.pending()
            && !l.pending
            && !s.status_permissions.writing()
            && !l.awaits_selection()
        {
            return Some(Some(id.clone()));
        }
        None
    });
    let mut defer_reply = false;
    if let Some(action) = deferred_rebind {
        if let Some(l) = s.screen.launcher_mut() {
            l.rebind_after_send = None;
        }
        if let Some(id) = action {
            s.incoming = None;
            if loaded {
                s.phase = Phase::Failed;
            }
            choose_destination(s, id, None, tx);
            defer_reply = s.screen.launcher().is_some_and(|l| l.pending);
            relayed = true;
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if connection::poll_local_server(s) {
            relayed = true;
        }
    }
    if connection::poll_managed_renewal(s, selected.clone(), tx) {
        tx.instant();
        return true;
    }
    let stars_changed = s
        .screen
        .launcher_mut()
        .is_some_and(|l| l.github_stars.poll());
    #[cfg(not(target_arch = "wasm32"))]
    if connection::poll_qr_scan(s) {
        relayed = true;
    }
    if connection::poll_projects_refresh(s) | server_add::poll(s) | stars_changed {
        relayed = true;
    }
    let blocked = !can_change_session(s)
        || s.screen
            .launcher()
            .is_some_and(|l| l.authentication_required);
    let checked = {
        let Some(l) = s.screen.launcher_mut() else {
            return relayed | browser_changed;
        };
        if !l.pending {
            l.visits.poll_checks()
        } else {
            visits::PollChecks {
                changed: false,
                deleted: Vec::new(),
            }
        }
    };
    for id in &checked.deleted {
        crate::workspace::recover_missing_session_draft(s, id);
    }
    #[cfg(target_arch = "wasm32")]
    let pairing_required = crate::platform::pairing::required(s);
    let Some(l) = s.screen.launcher_mut() else {
        return relayed | browser_changed;
    };
    let mut changed = relayed | browser_changed | checked.changed;
    #[cfg(not(target_arch = "wasm32"))]
    {
        changed |= super::access_request::poll(l);
    }
    let boot_changed = connection::poll_boot(l);
    changed |= boot_changed;
    if boot_changed {
        crate::workspace::connected(s);
    }
    changed |= super::sessions::poll_awaited(s, tx);
    let Some(l) = s.screen.launcher_mut() else {
        if changed {
            tx.instant();
        }
        return changed;
    };
    // The folder can reopen before the file arrives. Binding now would record the end
    // over the saved place. The file read wakes the window when it finishes.
    #[cfg(not(target_arch = "wasm32"))]
    if l.pending_restore_intent.is_some()
        && s.session_snapshots.awaiting_saved_places()
        && s.workspace
            .as_ref()
            .is_some_and(|ui| ui.transcript_cache_store().is_some())
    {
        defer_reply = true;
    }
    let Some(result) = (!defer_reply)
        .then(|| l.result.as_ref().and_then(|rx| rx.try_recv().ok()))
        .flatten()
    else {
        changed |= selection::poll_pending_prefetch(s, tx);
        if changed {
            tx.instant();
        }
        return changed;
    };
    let protected_ids = if matches!(
        result,
        Ok(Reply::Opened(..) | Reply::RestoredProject(..) | Reply::Listed(..))
    ) {
        protected_session_ids(s)
    } else {
        HashSet::new()
    };
    let mission_stale = s
        .screen
        .launcher()
        .and_then(|l| l.pending_selection.as_ref())
        .filter(|pending| !pending.awaited())
        .and_then(|pending| pending.mission_navigation.as_ref())
        .is_some_and(|navigation| {
            !crate::workspace::mission_navigation_still_valid(
                s,
                navigation.epoch,
                &navigation.session_id,
                navigation.question.as_ref(),
            )
        });
    let current_ticket = s.notifications.navigation_ticket();
    let Some(l) = s.screen.launcher_mut() else {
        return changed;
    };
    l.result = None;
    #[cfg(not(target_arch = "wasm32"))]
    {
        l.access_request = Default::default();
    }
    l.pending = false;
    // The reopening that waited for this job is taken up by the next poll.
    if l.lost_projects.values().any(|due| *due) {
        (l.wake)();
    }
    l.listing = false;
    l.saved_server_connecting = false;
    let restoring = l.pending_restore_intent.take().is_some();
    let temporary_cleanup = l.pending_temporary_cleanup.take();
    let current_connection_generation = l.connection_generation;
    let stale_connection = l.pending_connection_generation != current_connection_generation;
    let pending_stream_generation = l.pending_stream_generation;
    let stopped_during_pending = std::mem::take(&mut l.stopped_during_pending);
    let stopped_during_pending_overflow = std::mem::take(&mut l.stopped_during_pending_overflow);
    // An awaited selection is not the job that just replied.
    let pending_selection = l.pending_selection.take_if(|pending| !pending.awaited());
    let selection_admit = match (&result, &pending_selection) {
        (Ok(Reply::Selected(occurrence, ..)), Some(pending)) => {
            Some(pending.decide(*occurrence, current_ticket, current_connection_generation))
        }
        (Ok(Reply::Selected(..)), None) => Some(selection::SelectionAdmit::Superseded),
        (_, Some(pending)) if pending.ticket_stale(current_ticket) => {
            Some(selection::SelectionAdmit::Superseded)
        }
        _ => None,
    };
    let ticket_stale = matches!(selection_admit, Some(selection::SelectionAdmit::Superseded));
    let stale_connection = stale_connection
        || matches!(
            selection_admit,
            Some(selection::SelectionAdmit::StaleConnection)
        );
    if ticket_stale || mission_stale {
        l.adopt_recovered_for = None;
        let had_warm = pending_selection
            .as_ref()
            .is_some_and(selection::PendingSelection::has_warm);
        let rebinding_failed = pending_selection
            .as_ref()
            .is_some_and(|pending| pending.rebinding_failed);
        if rebinding_failed && s.phase == Phase::Reconnecting {
            s.phase = Phase::Failed;
        }
        let retry_mission = (!ticket_stale
            && mission_stale
            && !stale_connection
            && !l.authentication_required
            && l.project.is_some())
        .then(|| {
            let pending = pending_selection.as_ref()?;
            let epoch = pending.mission_navigation.as_ref()?.epoch;
            Some((epoch, pending.ticket))
        })
        .flatten();
        if std::mem::take(&mut l.resume_after_job)
            && !l.authentication_required
            && l.project.is_none()
        {
            crate::workspace::resume(s, tx);
        }
        if let Some((backend, path, req_id)) = temporary_cleanup {
            let abandon = s.temporary.queue_abandon_fn();
            abandon(s, backend, path, req_id);
        }
        if let Some((epoch, ticket)) = retry_mission {
            crate::workspace::retry_stale_mission_follow(s, epoch, ticket);
        }
        tx.instant();
        selection::restore_aborted_warm_preview(s, had_warm, tx);
        return true;
    }
    let ctx = reply::ReplyContext {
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
    };
    if reply::apply(s, result, ctx, tx) {
        return true;
    }
    if s.screen.launcher_mut().is_some_and(|l| {
        !l.pending
            && !l.authentication_required
            && std::mem::take(&mut l.resume_after_job)
            && l.project.is_none()
    }) {
        crate::workspace::resume(s, tx);
    }
    let post_missing = if let Some(l) = s.screen.launcher_mut()
        && !l.pending
    {
        l.visits.poll_checks().deleted
    } else {
        Vec::new()
    };
    for id in &post_missing {
        crate::workspace::recover_missing_session_draft(s, id);
    }
    tx.instant();
    true
}

/// Opens the folder on screen again if a restarted server dropped it, whether local or saved. One
/// kept waiting by a job, a write, a paired computer or a background tab stays due.
#[cfg(not(target_arch = "wasm32"))]
fn reopen_lost(s: &mut State) -> bool {
    if s.status_permissions.writing() || crate::workspace::active_workspace(s).is_none() {
        return false;
    }
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    if l.pending || l.authentication_required || !(l.local_connection() || l.saved_server.is_some())
    {
        return false;
    }
    let due = l
        .project
        .as_ref()
        .filter(|project| !l.closed_projects.contains(&project.id))
        .and_then(|project| l.lost_projects.get_mut(&project.id));
    if !due.is_some_and(std::mem::take) {
        return false;
    }
    l.rebind_after_send = None;
    // The old server process's stream delivers nothing more.
    s.incoming = None;
    s.commands = None;
    if s.composer.pending() {
        crate::workspace::settle_unconfirmed_pending(s);
    }
    super::reopen_missing(s, true);
    true
}

#[cfg(test)]
pub(crate) fn apply_connected_for_test(s: &mut State, b: Backend, server_id: String, tx: &mut Tx) {
    apply_connected_with_meta(s, b, None, server_id, None, None, tx);
}

#[cfg(test)]
pub(super) fn apply_connected(
    s: &mut State,
    b: Backend,
    projects: Option<Vec<Project>>,
    server_id: String,
    selected: Option<String>,
    tx: &mut Tx,
) {
    apply_connected_with_meta(s, b, projects, server_id, None, selected, tx);
}

pub(super) fn apply_connected_with_meta(
    s: &mut State,
    b: Backend,
    projects: Option<Vec<Project>>,
    server_id: String,
    version_meta: Option<VersionMeta>,
    selected: Option<String>,
    tx: &mut Tx,
) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let reauthenticated = std::mem::take(&mut l.authentication_required);
    l.server_unavailable = false;
    // Kept for the local server: a window now on a remote one leaves it.
    #[cfg(not(target_arch = "wasm32"))]
    let server_replaced = reauthenticated
        && l.local_connection()
        && l.host
            .as_ref()
            .is_some_and(crate::platform::LocalHost::take_server_replaced);
    let live_ids: Option<HashSet<String>> = if reauthenticated {
        projects
            .as_ref()
            .map(|list| list.iter().map(|p| p.id.clone()).collect())
    } else {
        None
    };
    l.catalogue_watch = None;
    l.workspace_stream_generation = 0;
    l.detached_reconcile = None;
    l.detached_reconcile_trailing = false;
    l.failed_detached_workspaces.clear();
    l.rebind_after_send = None;
    l.resume_after_job = false;
    l.managed_renewal = None;
    l.managed_renewal_failed_for = None;
    l.managed_renewal_attempts = 0;
    l.projects_refresh = None;
    l.unconfirmed_projects.clear();
    l.remote_recents = Default::default();
    let connection_changed = !reauthenticated
        && l.connection
            .as_ref()
            .is_some_and(|prev| !prev.client.same_connection(&b.client));
    if connection_changed {
        l.custom_names.clear();
        l.removed_recents.clear();
        if l.saved_server.is_none() {
            l.local_sidecar_recents.clear();
            l.removed_sidecar_recents.clear();
            l.sidecar_recent_save_job = None;
            l.pending_sidecar_recent_patch.clear();
            l.pending_sidecar_recent_notify = false;
        }
        l.version_meta = None;
        l.server_add.reset();
        l.clone.reset_for_connection_change();
        l.disconnected.clear();
    }
    l.connection_generation = l.connection_generation.wrapping_add(1);
    l.password_required = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        l.qr_scan_generation = l.qr_scan_generation.wrapping_add(1);
        l.qr_scan_pending = false;
        l.qr_scan_read = None;
    }
    l.connection = Some(b);
    l.server_id = Some(server_id);
    if let Some(meta) = &version_meta {
        l.version_meta = Some(meta.clone());
    }
    if let Some(projects) = projects {
        l.projects = projects;
        l.projects_stale = false;
    }
    l.password = TextEdit::new("");
    let selected_profile = l.saved_server.is_some();
    l.remote_recents.failed = l
        .saved_server
        .as_ref()
        .is_some_and(|server| server.recent_folders.lock().unwrap().is_none());
    if reauthenticated || selected_profile {
        connection::watch_catalogue(l);
    }
    let has_project = l.project.is_some();
    let job_pending = l.pending;
    l.openings.retry_cleanup(l.connection.as_ref());
    if connection_changed || reauthenticated {
        if let Some(pending) = l.pending_selection.as_mut() {
            pending.clear_warm(None);
        }
        s.session_snapshots.clear();
    }
    meta::sync_with_attested(s, version_meta);
    if connection_changed {
        s.renew_scope();
    }
    crate::workspace::connected(s);
    if selected_profile && !has_project {
        crate::workspace::resume_saved_server(s);
    }
    if reauthenticated || (selected_profile && !has_project) {
        crate::workspace::renew_connection(s);
    }
    if reauthenticated {
        if let Some(live_ids) = &live_ids {
            let live: HashSet<&str> = live_ids.iter().map(String::as_str).collect();
            crate::workspace::stop_unlisted_detached(s, &live);
        }
        crate::workspace::resume_restored_draft_checks(s, live_ids.as_ref());
        // The old server process's stream delivers nothing more.
        #[cfg(not(target_arch = "wasm32"))]
        if server_replaced {
            s.incoming = None;
            s.commands = None;
        }
        if has_project && s.composer.pending() && s.incoming.is_none() {
            crate::workspace::settle_unconfirmed_pending(s);
        }
        // A restarted server gives each folder a new ID: each is opened again, as Retry does, once
        // on screen. Unlisted projects count as new ones. A saved server that no longer lists a
        // folder it never announced as closed has restarted.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let saved_server = s
                .screen
                .launcher()
                .and_then(|l| l.saved_server.as_ref())
                .map(|server| server.profile.id.clone());
            if server_replaced || (saved_server.is_some() && live_ids.is_some()) {
                let mut ids = crate::workspace::server_project_ids(s, saved_server.as_deref());
                if let Some(l) = s.screen.launcher_mut() {
                    ids.extend(l.project.as_ref().map(|project| project.id.clone()));
                    l.lose_unlisted(ids, live_ids.as_ref());
                }
            }
            let waiting = s.screen.launcher().is_some_and(|l| {
                l.project
                    .as_ref()
                    .is_some_and(|project| l.lost_projects.get(&project.id) == Some(&true))
            });
            if waiting {
                reopen_lost(s);
                return;
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !s.composer.pending()
            && !s.status_permissions.writing()
            && !job_pending
            && s.screen
                .launcher()
                .and_then(|l| l.project.as_ref())
                .zip(live_ids.as_ref())
                .is_some_and(|(project, live)| !live.contains(&project.id))
            && let Some(agent) = s.agent.as_mut()
        {
            // Someone closed the project: only Retry opens it again.
            agent.mark_scope_missing();
            s.phase = Phase::Failed;
            s.screen.show_chat();
            s.renew_scope();
            return;
        }
        if has_project && let Some(id) = selected {
            if (s.composer.pending() && s.incoming.is_some())
                || s.status_permissions.writing()
                || job_pending
            {
                if let Some(l) = s.screen.launcher_mut() {
                    l.rebind_after_send = Some(id);
                }
                s.phase = Phase::Failed;
                s.show_chat();
            } else if crate::workspace::session_loaded(s) {
                s.incoming = None;
                s.phase = Phase::Failed;
                s.show_chat();
                choose_destination(s, id, None, tx);
            } else {
                s.incoming = None;
                choose_destination(s, id, None, tx);
            }
        } else {
            let active_live = s
                .screen
                .launcher()
                .and_then(|l| l.project.as_ref())
                .is_some_and(|p| {
                    live_ids
                        .as_ref()
                        .is_none_or(|ids| ids.contains(p.id.as_str()))
                });
            if active_live {
                crate::files::project_opened(s);
                crate::workspace::restore_files_mode(s);
            }
            if job_pending {
                if let Some(l) = s.screen.launcher_mut() {
                    l.resume_after_job = true;
                }
            } else if !selected_profile {
                crate::workspace::resume(s, tx);
            }
        }
    } else if !selected_profile {
        crate::workspace::resume(s, tx);
    }
}
