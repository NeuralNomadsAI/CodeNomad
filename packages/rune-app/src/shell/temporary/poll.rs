use super::{QueuedAbandon, actions, dialog, emit_temporary_error};
use crate::{
    State, launcher,
    shell::{blocked_by_higher_modal, shortcuts},
    workspace,
};
use codenomad_client::temporary_workspaces::TemporaryError;
use rune::Tx;

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    if !s.temporary.stale_creates.is_empty() {
        let mut remaining = Vec::new();
        for pending in std::mem::take(&mut s.temporary.stale_creates) {
            match pending.rx.try_recv() {
                Ok(Ok(created)) => {
                    actions::queue_abandon(s, pending.backend, created.path, None);
                    changed = true;
                }
                Ok(Err(_)) | Err(codenomad_client::TryRecvError::Closed) => {}
                Err(codenomad_client::TryRecvError::Empty) => remaining.push(pending),
            }
        }
        s.temporary.stale_creates = remaining;
    }
    if !s.temporary.in_flight_abandons.is_empty() {
        let mut remaining = Vec::new();
        for pending in std::mem::take(&mut s.temporary.in_flight_abandons) {
            match pending.rx.try_recv() {
                Ok(Err(TemporaryError::Unauthorized)) => {
                    changed = true;
                    let _ = crate::settings::authentication_required(s, &pending.backend);
                    let should_requeue = s.screen.launcher().is_some_and(|l| {
                        l.authentication_required
                            || l.connection.as_ref().is_some_and(|conn| {
                                actions::same_abandon_target(conn, &pending.backend)
                                    && !conn.client.same_connection(&pending.backend.client)
                            })
                    });
                    if should_requeue && s.temporary.pending_abandons.len() < 16 {
                        s.temporary.pending_abandons.push(QueuedAbandon {
                            backend: pending.backend,
                            path: pending.path,
                            request_id: pending.request_id,
                        });
                    }
                }
                Ok(_) | Err(codenomad_client::TryRecvError::Closed) => {
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Empty) => remaining.push(pending),
            }
        }
        s.temporary.in_flight_abandons = remaining;
    }
    if !s.temporary.pending_abandons.is_empty()
        && let Some(conn) = s
            .screen
            .launcher()
            .filter(|l| !l.authentication_required)
            .and_then(|l| l.connection.clone())
    {
        let mut keep = Vec::new();
        let mut dispatched = false;
        for item in std::mem::take(&mut s.temporary.pending_abandons) {
            if actions::same_abandon_target(&conn, &item.backend)
                && s.temporary.in_flight_abandons.len() < 16
            {
                actions::spawn_abandon(s, conn.clone(), item.path, item.request_id);
                dispatched = true;
            } else if keep.len() < 16 {
                keep.push(item);
            }
        }
        s.temporary.pending_abandons = keep;
        changed |= dispatched;
    }
    if let Some(stashed) = s.temporary.pending_restore.take() {
        let _ = workspace::restore_stashed(s, *stashed, false, tx);
        changed = true;
    }
    if !s.temporary.stopped_queue.is_empty() {
        let stopped = std::mem::take(&mut s.temporary.stopped_queue);
        for (workspace_id, deleted, temporary_retained) in stopped {
            changed |= workspace::detach_stopped_temporary(
                s,
                &workspace_id,
                deleted,
                temporary_retained,
                tx,
            );
        }
    }
    if let Some(folders) = s.temporary.pending_temporary_folders.take() {
        s.temporary.reconcile_epoch = s.temporary.reconcile_epoch.wrapping_add(1);
        changed |= workspace::reconcile_temporary_folders(s, &folders);
    }
    if let Some(result) = s
        .temporary
        .reconcile_folders
        .as_ref()
        .and_then(|pending| pending.rx.try_recv().ok())
    {
        let pending = s.temporary.reconcile_folders.take().unwrap();
        let same_connection = s.screen.launcher().is_some_and(|l| {
            l.connection.is_some()
                && !l.authentication_required
                && l.connection_generation() == pending.connection_generation
        });
        if same_connection && pending.epoch == s.temporary.reconcile_epoch {
            match result {
                Ok(folders) => {
                    changed |= workspace::reconcile_temporary_folders(s, &folders);
                }
                Err(TemporaryError::Unauthorized) => {
                    changed |= crate::settings::authentication_required(s, &pending.backend);
                }
                Err(_) => {}
            }
        }
    }
    if let Some(result) = s
        .temporary
        .creating
        .as_ref()
        .and_then(|pending| pending.rx.try_recv().ok())
    {
        let pending = s.temporary.creating.take().unwrap();
        if pending.generation == s.temporary.generation {
            changed = true;
            match result {
                Ok(created) => {
                    let same_connection = s.screen.launcher().is_some_and(|l| {
                        l.connection.is_some()
                            && !l.authentication_required
                            && l.connection_generation() == pending.connection_generation
                    });
                    if !same_connection || !launcher::open_temporary_folder(s, created.clone(), tx)
                    {
                        actions::queue_abandon(s, pending.backend, created.path, None);
                    }
                }
                Err(TemporaryError::Unauthorized) => {
                    let _ = crate::settings::authentication_required(s, &pending.backend);
                }
                Err(err) => {
                    emit_temporary_error(s, "commands.newTemporaryInstance.label", &err);
                }
            }
        } else if let Ok(created) = result {
            actions::queue_abandon(s, pending.backend, created.path, None);
        }
    }
    if let Some(result) = s
        .temporary
        .keeping
        .as_ref()
        .and_then(|pending| pending.rx.try_recv().ok())
    {
        let pending = s.temporary.keeping.take().unwrap();
        if pending.generation == s.temporary.generation {
            changed = true;
            match result {
                Ok(()) => {
                    s.temporary.reconcile_epoch = s.temporary.reconcile_epoch.wrapping_add(1);
                    workspace::clear_temporary_mark(
                        s,
                        &pending.folder,
                        pending.backend_id.as_deref(),
                        pending.server_id.as_deref(),
                    );
                    if matches!(
                        pending.backend_id.as_deref(),
                        None | Some("external" | "web")
                    ) {
                        launcher::remember_kept_recent(
                            s,
                            &pending.backend,
                            &pending.folder,
                            launcher::recent::now_epoch_ms(),
                            pending.project_name.as_deref(),
                        );
                    } else if s.screen.launcher().is_some_and(|l| {
                        l.backend_scope() == (pending.backend_id.clone(), pending.server_id.clone())
                    }) {
                        // A saved server's folder is recorded as its opening is.
                        launcher::remember_recent_with_name(
                            s,
                            &pending.folder,
                            launcher::recent::now_epoch_ms(),
                            pending.project_name.as_deref(),
                        );
                    }
                    if pending.close_after {
                        let _ = workspace::close_after_keep(s, &pending.tab_key, tx);
                    }
                }
                Err(TemporaryError::Unauthorized) => {
                    let _ = crate::settings::authentication_required(s, &pending.backend);
                }
                Err(err) if err.is_not_temporary() => {
                    s.temporary.reconcile_epoch = s.temporary.reconcile_epoch.wrapping_add(1);
                    workspace::clear_temporary_mark(
                        s,
                        &pending.folder,
                        pending.backend_id.as_deref(),
                        pending.server_id.as_deref(),
                    );
                    if pending.close_after {
                        let _ = workspace::close_after_keep(s, &pending.tab_key, tx);
                    }
                }
                Err(err) if err.is_not_found() => {
                    if pending.close_after {
                        let _ = workspace::detach_dead_temporary(s, &pending.tab_key, tx);
                    }
                    emit_temporary_error(s, "temporaryInstance.keep.failedTitle", &err);
                }
                Err(err) => {
                    emit_temporary_error(s, "temporaryInstance.keep.failedTitle", &err);
                }
            }
        }
    }
    if let Some(result) = s
        .temporary
        .discarding
        .as_ref()
        .and_then(|pending| pending.rx.try_recv().ok())
    {
        let pending = *s.temporary.discarding.take().unwrap();
        if pending.generation == s.temporary.generation {
            changed = true;
            match result {
                Ok(()) => {
                    s.temporary.reconcile_epoch = s.temporary.reconcile_epoch.wrapping_add(1);
                    workspace::finish_discarded(s, *pending.stashed, false, false, tx);
                }
                Err(TemporaryError::Unauthorized) => {
                    let backend = pending.stashed.backend.clone();
                    let _ = workspace::restore_stashed(s, *pending.stashed, true, tx);
                    let _ = crate::settings::authentication_required(s, &backend);
                }
                Err(err) if err.is_not_temporary() => {
                    s.temporary.reconcile_epoch = s.temporary.reconcile_epoch.wrapping_add(1);
                    let folder = pending.stashed.folder.clone();
                    let backend_id = pending.stashed.backend_id.clone();
                    let server_id = pending.stashed.server_id.clone();
                    workspace::clear_temporary_mark(
                        s,
                        &folder,
                        backend_id.as_deref(),
                        server_id.as_deref(),
                    );
                    if !pending.quiet {
                        emit_temporary_error(s, "temporaryInstance.discard.failedTitle", &err);
                    }
                    let mut stashed = pending.stashed;
                    stashed.clear_temporary();
                    if workspace::stashed_has_in_memory_state(s, &stashed) {
                        let _ = workspace::restore_stashed(s, *stashed, !pending.quiet, tx);
                    } else {
                        workspace::finish_discarded(s, *stashed, true, true, tx);
                    }
                }
                Err(err) if err.is_not_found() => {
                    // The workspace occurrence is gone on the server (404 proves the occurrence is
                    // absent, not the folder). Preserve any in-memory-only drafts/attachments or
                    // unsaved file edits by restoring the tab without its dead server binding;
                    // otherwise detach locally without sending a duplicate DELETE or stripping
                    // sibling marks.
                    if !pending.quiet || workspace::stashed_has_in_memory_state(s, &pending.stashed)
                    {
                        emit_temporary_error(s, "temporaryInstance.discard.failedTitle", &err);
                    }
                    if workspace::stashed_has_in_memory_state(s, &pending.stashed) {
                        let mut stashed = pending.stashed;
                        stashed.clear_dead_binding();
                        let _ = workspace::restore_stashed(s, *stashed, !pending.quiet, tx);
                    } else {
                        workspace::finish_discarded(s, *pending.stashed, true, false, tx);
                    }
                }
                Err(err) => {
                    let tab_key = pending.stashed.tab_key.clone();
                    let return_focus = pending.stashed.return_focus.clone();
                    let still_temporary = pending.stashed.is_temporary();
                    let neighbour_idle = workspace::restore_stashed(
                        s,
                        *pending.stashed,
                        !pending.quiet || !still_temporary,
                        tx,
                    );
                    if !pending.quiet
                        || !still_temporary
                        || !neighbour_idle
                        || shortcuts::modal_open(s)
                        || !dialog::open_dialog(s, &tab_key, return_focus, tx)
                    {
                        emit_temporary_error(s, "temporaryInstance.discard.failedTitle", &err);
                    }
                }
            }
        }
    }
    if let Some(tab_key) = s.temporary.pending_close_tab.clone() {
        let is_active_tab = s
            .workspace
            .as_ref()
            .is_some_and(|ui| ui.active_key() == tab_key);
        if !is_active_tab {
            s.temporary.pending_close_tab = None;
        } else if workspace::temporary_tab_info(s, &tab_key).is_some() {
            if !workspace::busy(s)
                && !s.temporary.in_flight()
                && !blocked_by_higher_modal(s)
                && !dialog::is_open(s)
                && actions::request_close(s, &tab_key, tx)
            {
                s.temporary.pending_close_tab = None;
                changed = true;
            }
        } else if s.screen.launcher().is_some_and(|l| {
            l.error.is_some() || l.authentication_required || (!l.pending && l.connection.is_none())
        }) {
            s.temporary.pending_close_tab = None;
        } else if s
            .screen
            .launcher()
            .is_some_and(|l| !l.pending && l.project.as_ref().is_some_and(|p| !p.temporary))
            && !workspace::busy(s)
            && !s.temporary.in_flight()
        {
            workspace::close_ordinary(s, &tab_key, tx);
            if s.workspace
                .as_ref()
                .is_none_or(|ui| ui.active_key() != tab_key)
            {
                s.temporary.pending_close_tab = None;
                changed = true;
            }
        }
    }
    changed
}
