use super::{
    ArchiveWrite, DeleteDialog, RENAME_FOCUS, RenameDialog, active_scope, deletion, is_open,
};
use crate::{
    State,
    backend::Backend,
    catalog::Project,
    launcher, platform,
    shell::{blank_cleanup, blocked_by_higher_modal},
    workspace,
};
use codenomad_client::{bounded, session_actions::is_unauthorized};
use rune::{Tx, edit::TextEdit};
use rune_theme_codenomad::shell::dialogs as theme;
use std::collections::HashSet;

/// The conversations above `id`, its parent first.
fn ancestors(
    backend: &crate::backend::Backend,
    project: &crate::catalog::Project,
    id: &str,
) -> Vec<String> {
    let mut above = Vec::new();
    let mut parent = backend.session_parent_id(project, id);
    while let Some(id) = parent.filter(|id| !above.contains(id)) {
        parent = backend.session_parent_id(project, &id);
        above.push(id);
    }
    above
}

pub(crate) fn favorite_disabled(s: &State, session_id: &str) -> bool {
    !s.session_actions.favorites_ready
        || s.session_actions.favorites_pending.contains(session_id)
        || active_scope(s).is_none()
}

pub(crate) fn is_archived(s: &State, session_id: &str) -> bool {
    active_scope(s)
        .is_some_and(|(backend, project, _)| backend.is_session_archived(&project, session_id))
}

pub(crate) fn archive_disabled(s: &State, session_id: &str) -> bool {
    s.session_actions.archiving.contains(session_id)
        || s.being_deleted(session_id)
        || active_scope(s).is_none()
}

fn active_session_navigation_blocked(s: &State, session_id: &str) -> bool {
    workspace::active_session(s) == Some(session_id)
        && (s.phase == crate::Phase::Streaming
            || !launcher::can_change_session(s)
            || !workspace::input_ready(s)
            || s.screen.launcher().is_none_or(|l| l.pending))
}

pub(crate) fn delete_disabled(s: &State, session_id: &str) -> bool {
    let Some((backend, project, _)) = active_scope(s) else {
        return true;
    };
    if s.being_deleted(session_id) {
        return true;
    }
    let Some(active) =
        workspace::active_session(s).filter(|id| active_session_navigation_blocked(s, id))
    else {
        return false;
    };
    let mut seen = HashSet::new();
    let mut id = active.to_owned();
    while id != session_id && seen.insert(id.clone()) {
        let Some(parent) = backend.session_parent_id(&project, &id) else {
            return false;
        };
        id = parent;
    }
    id == session_id
}

pub(crate) fn rename_disabled(s: &State, session_id: &str) -> bool {
    s.being_deleted(session_id) || active_scope(s).is_none()
}

pub(crate) fn toggle_favorite(s: &mut State, session_id: String, tx: &mut Tx) {
    if favorite_disabled(s, &session_id) {
        return;
    }
    let Some((backend, project, _)) = active_scope(s) else {
        return;
    };
    let next_fav = !s.session_actions.favorites.contains(&session_id);
    s.session_actions
        .favorites_pending
        .insert(session_id.clone());
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    let req_id = session_id.clone();
    let req_backend = backend.clone();
    platform::spawn(async move {
        let result = req_backend
            .save_session_favorite(&project, &req_id, next_fav)
            .await
            .map_err(|err| is_unauthorized(err.as_ref()));
        let _ = done_tx.send(result).await;
        wake();
    });
    s.session_actions
        .favorite_writes
        .push((session_id, backend, done_rx));
    tx.instant();
}

pub(crate) fn open_rename(
    s: &mut State,
    session_id: String,
    current_title: String,
    return_focus: Option<String>,
    tx: &mut Tx,
) {
    if is_open(s) || blocked_by_higher_modal(s) || rename_disabled(s, &session_id) {
        return;
    }
    let Some((backend, project, _)) = active_scope(s) else {
        return;
    };
    let label = if current_title.trim().is_empty() {
        session_id.clone()
    } else {
        current_title.clone()
    };
    let mut input = TextEdit::new(&current_title);
    input.set_selection(0, current_title.len());
    input.focused = true;
    let scope = s.input_scope.clone();
    s.session_actions.rename = Some(Box::new(RenameDialog {
        scope,
        server: backend,
        folder: project.path,
        session_id,
        label,
        input,
        submitting: false,
        failed: false,
        flight: None,
        return_focus,
    }));
    tx.focus_when_shown(RENAME_FOCUS, true);
    tx.instant();
}

pub(crate) fn cancel_rename(s: &mut State, tx: &mut Tx) {
    let Some(dialog) = s.session_actions.rename.as_ref() else {
        return;
    };
    if dialog.submitting {
        return;
    }
    let target = s.session_actions.rename.take().and_then(|d| d.return_focus);
    if let Some(target) = target {
        tx.return_focus(target, tx.focus_visible());
    }
    tx.instant();
}

/// Where a dialog's confirmation goes, worked out as it is given. `None` while not ready: server
/// away or gone, folder being reopened, or a conversation of `read` not read on this connection.
pub(super) fn destination(
    s: &State,
    server: &Backend,
    folder: &str,
    read: &[String],
) -> Option<(Backend, Project)> {
    let l = s.screen.launcher()?;
    let (backend, project, _) = active_scope(s)?;
    let ready = !l.server_gone()
        && !l.lost_project(&project.id)
        && codenomad_client::same_server_path(folder, &project.path)
        && (server.client.same_connection(&backend.client) || server.same_server(&backend))
        && read
            .iter()
            .all(|id| backend.cached_session_directory(&project, id).is_some());
    ready.then_some((backend, project))
}

pub(crate) fn commit_rename(s: &mut State, tx: &mut Tx) {
    let Some(dialog) = s
        .session_actions
        .rename
        .as_ref()
        .filter(|d| s.current_scope(&d.scope) && !d.submitting)
    else {
        return;
    };
    let title = dialog.input.text.trim().to_owned();
    if title.is_empty() {
        return;
    }
    let to = destination(s, &dialog.server, &dialog.folder, &[]);
    let Some(dialog) = s.session_actions.rename.as_mut() else {
        return;
    };
    // Nothing is sent later on the person's behalf: they confirm again once ready.
    dialog.failed = to.is_none();
    let Some((backend, project)) = to else {
        return;
    };
    dialog.submitting = true;
    let sent = backend.clone();
    let session_id = dialog.session_id.clone();
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = sent
            .rename_session(&project, &session_id, &title)
            .await
            .map(|()| title)
            .map_err(|err| is_unauthorized(err.as_ref()));
        let _ = done_tx.send(result).await;
        wake();
    });
    dialog.flight = Some((backend, done_rx));
    tx.instant();
}

pub(crate) fn toggle_archive(s: &mut State, session_id: String, tx: &mut Tx) {
    if archive_disabled(s, &session_id) {
        return;
    }
    let Some((backend, project, _)) = active_scope(s) else {
        return;
    };
    let next_archived = !backend.is_session_archived(&project, &session_id);
    s.session_actions.archiving.insert(session_id.clone());
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    let req_id = session_id.clone();
    let req_backend = backend.clone();
    platform::spawn(async move {
        let result = req_backend
            .set_session_archived(&project, &req_id, next_archived)
            .await
            .map_err(|err| is_unauthorized(err.as_ref()));
        let _ = done_tx.send(result).await;
        wake();
    });
    let visible = crate::shell::sidebar::visible_session_ids(s);
    s.session_actions.archive_writes.push(ArchiveWrite {
        id: session_id,
        archived: next_archived,
        backend,
        visible,
        reply: done_rx,
    });
    tx.instant();
}

fn deletes_favorite(s: &State, session_id: &str) -> bool {
    !s.session_actions.favorites.is_empty()
        && collect_deleted_subtree(s, session_id)
            .iter()
            .any(|id| s.session_actions.favorites.contains(id))
}

pub(crate) fn request_delete(
    s: &mut State,
    session_id: String,
    label: String,
    return_focus: Option<String>,
    tx: &mut Tx,
) {
    if is_open(s) || blocked_by_higher_modal(s) || delete_disabled(s, &session_id) {
        return;
    }
    let Some((backend, project, _)) = active_scope(s) else {
        return;
    };
    let favorite_warning = deletes_favorite(s, &session_id);
    let scope = s.input_scope.clone();
    s.session_actions.delete_confirm = Some(Box::new(DeleteDialog {
        scope,
        server: backend,
        folder: project.path,
        session_ids: vec![session_id],
        is_bulk: false,
        label,
        favorite_warning,
        failed: false,
        return_focus,
    }));
    tx.focus_when_shown(theme::DELETE_CANCEL, true);
    tx.instant();
}

pub(crate) fn request_bulk_delete(
    s: &mut State,
    ids: Vec<String>,
    return_focus: Option<String>,
    tx: &mut Tx,
) {
    if is_open(s) || blocked_by_higher_modal(s) {
        return;
    }
    let Some((backend, project, _)) = active_scope(s) else {
        return;
    };
    let mut seen = HashSet::new();
    let session_ids: Vec<String> = ids
        .into_iter()
        .filter(|id| !delete_disabled(s, id) && seen.insert(id.clone()))
        .collect();
    if session_ids.is_empty() {
        return;
    }
    let favorite_warning = session_ids.iter().any(|id| deletes_favorite(s, id));
    let scope = s.input_scope.clone();
    s.session_actions.delete_confirm = Some(Box::new(DeleteDialog {
        scope,
        server: backend,
        folder: project.path,
        session_ids,
        is_bulk: true,
        label: String::new(),
        favorite_warning,
        failed: false,
        return_focus,
    }));
    tx.focus_when_shown(theme::DELETE_CANCEL, true);
    tx.instant();
}

pub(crate) fn cancel_delete(s: &mut State, tx: &mut Tx) {
    let target = s
        .session_actions
        .delete_confirm
        .take()
        .and_then(|d| d.return_focus);
    if let Some(target) = target {
        tx.return_focus(target, tx.focus_visible());
    }
    tx.instant();
}

pub(crate) fn confirm_delete(s: &mut State, tx: &mut Tx) {
    let Some(dialog) = s.session_actions.delete_confirm.as_ref() else {
        return;
    };
    let read: &[String] = if dialog.is_bulk {
        &dialog.session_ids
    } else {
        &[]
    };
    let Some((backend, project)) = destination(s, &dialog.server, &dialog.folder, read) else {
        if let Some(dialog) = s.session_actions.delete_confirm.as_mut() {
            dialog.failed = true;
        }
        return;
    };
    let titles = if dialog.is_bulk {
        let visible = crate::shell::sidebar::visible_session_titles(s);
        let listed = s
            .screen
            .launcher()
            .is_some_and(|l| l.show_search && crate::launcher::search::Search::confirmed(s, l))
            && dialog.session_ids.iter().all(|id| visible.contains_key(id));
        if !listed {
            // After a reattachment the search may not list them again yet.
            if backend.client.same_connection(&dialog.server.client) {
                cancel_delete(s, tx);
            } else if let Some(dialog) = s.session_actions.delete_confirm.as_mut() {
                dialog.failed = true;
            }
            return;
        }
        visible
    } else {
        Default::default()
    };
    let valid = s.session_actions.delete_confirm.as_ref().is_some_and(|d| {
        s.current_scope(&d.scope) && d.session_ids.iter().any(|id| !delete_disabled(s, id))
    });
    if !valid {
        return;
    }
    let Some(dialog) = s.session_actions.delete_confirm.take() else {
        return;
    };
    let is_bulk = dialog.is_bulk;
    let label = dialog.label;
    let return_focus = dialog.return_focus;
    let mut ids = dialog.session_ids;
    if is_bulk {
        ids.sort_by_cached_key(|id| std::cmp::Reverse(ancestors(&backend, &project, id).len()));
    }
    // The list as it stands tells which conversation comes next.
    let visible = crate::shell::sidebar::visible_session_ids(s);
    let selected: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let Some(owner) = s.screen.launcher().and_then(deletion::scope_of) else {
        return;
    };
    s.session_actions.batches += 1;
    let number = s.session_actions.batches;
    let first_new = s.session_actions.deletions.len();
    for session_id in &ids {
        if delete_disabled(s, session_id) {
            continue;
        }
        let confirmed = if is_bulk {
            let Some(title) = titles.get(session_id).cloned() else {
                continue;
            };
            let Some(directory) = backend.cached_session_directory(&project, session_id) else {
                continue;
            };
            Some((
                directory,
                title,
                backend.is_session_archived(&project, session_id),
            ))
        } else {
            None
        };
        blank_cleanup::abort_for_session(s, session_id);
        s.session_actions.selected_sessions.remove(session_id);
        let hidden = collect_deleted_subtree(s, session_id);
        let title = confirmed
            .as_ref()
            .map_or_else(|| label.clone(), |(_, title, _)| title.clone());
        // Selected conversations of one family keep their order.
        let batch = is_bulk.then(|| {
            let family = ancestors(&backend, &project, session_id)
                .into_iter()
                .rfind(|id| selected.contains(id.as_str()))
                .unwrap_or_else(|| session_id.clone());
            deletion::Batch { number, family }
        });
        s.session_actions.deletions.push(deletion::Deletion {
            id: session_id.clone(),
            hidden,
            owner: owner.clone(),
            project: project.clone(),
            backend: backend.clone(),
            title,
            batch,
            confirmed,
            stage: deletion::Stage::Waiting,
        });
    }
    // The conversation shown, or being opened, and the deletion that takes it.
    let on_screen = [
        workspace::active_session(s),
        s.screen.launcher().and_then(launcher::Launcher::opening),
    ];
    let started = &s.session_actions.deletions[first_new..];
    let root = started
        .iter()
        .find(|d| {
            d.hidden
                .iter()
                .any(|h| on_screen.contains(&Some(h.as_str())))
        })
        .or(started.last())
        .map(|d| d.id.clone());
    if let Some(root) = root {
        deletion::leave(s, &root, &visible, &HashSet::new(), return_focus, tx);
    }
    deletion::start(s);
    tx.instant();
}

pub(super) fn apply_renamed_title(s: &mut State, session_id: &str, title: &str) {
    if let Some(l) = s.screen.launcher_mut() {
        let mut catalogue_changed = false;
        for row in &mut l.sessions {
            if row.id == session_id && row.title != title {
                row.title = title.to_owned();
                catalogue_changed = true;
            }
        }
        for row in &mut l.linked.rows {
            if row.id == session_id && row.title != title {
                row.title = title.to_owned();
                catalogue_changed = true;
            }
        }
        if catalogue_changed {
            l.bump_sessions_revision();
        }
        for row in &mut l.search_results.rows {
            if row.id == session_id {
                row.title = title.to_owned();
            }
        }
    }
    if let Some((backend, project, _)) = active_scope(s) {
        backend
            .client
            .rename_session_node(&project.id, session_id, title);
    }
    if workspace::active_session(s) == Some(session_id) {
        s.chat_title = title.to_owned();
    }
    workspace::schedule_catalogue_refresh(s);
}

fn collect_deleted_subtree(s: &State, session_id: &str) -> Vec<String> {
    collect_deleted_subtree_with_captured(s, session_id, Vec::new())
}

fn collect_deleted_subtree_with_captured(
    s: &State,
    session_id: &str,
    captured: Vec<String>,
) -> Vec<String> {
    let scope = active_scope(s);
    let mut out = vec![session_id.to_owned()];
    let mut visited = HashSet::from([session_id.to_owned()]);
    for id in captured {
        if visited.insert(id.clone()) {
            out.push(id);
        }
    }
    let mut cursor = 0;
    while cursor < out.len() {
        let parent = out[cursor].clone();
        cursor += 1;
        if let Some((backend, project, _)) = &scope {
            for child in backend.session_children(project, &parent) {
                if visited.insert(child.id.clone()) {
                    out.push(child.id);
                }
            }
        }
        for child_id in workspace::session_children_ids(s, &parent) {
            if visited.insert(child_id.clone()) {
                out.push(child_id);
            }
        }
    }
    out
}

/// Leaves the shown conversation once OpenCode says it was deleted, as a deletion from the list does.
pub(super) fn leave_deleted_conversation(s: &mut State, tx: &mut Tx) -> bool {
    let Some(id) = s.session_actions.deleted_elsewhere.as_ref() else {
        return false;
    };
    // A switch, or a deletion from this window, is under way and comes first.
    if s.screen.launcher().is_some_and(|l| l.pending) || s.being_deleted(id) {
        return false;
    }
    let Some((backend, project, _)) = active_scope(s) else {
        return false;
    };
    let Some(id) = s.session_actions.deleted_elsewhere.take() else {
        return false;
    };
    if s.screen.is_launcher() || workspace::active_session(s) != Some(id.as_str()) {
        // Left meanwhile: the list kept its row only because it was shown.
        workspace::schedule_catalogue_refresh(s);
        return false;
    }
    apply_deleted_session(s, &backend, &project.id, &id, Vec::new(), tx);
    true
}

/// Erases what OpenCode says is deleted, and leaves it if it is still shown.
pub(super) fn apply_deleted_session(
    s: &mut State,
    backend: &crate::backend::Backend,
    project_id: &str,
    session_id: &str,
    captured: Vec<String>,
    tx: &mut Tx,
) {
    let deleted_ids = collect_deleted_subtree_with_captured(s, session_id, captured);
    let deleted_set: HashSet<&str> = deleted_ids.iter().map(String::as_str).collect();
    let source = backend.into();
    for id in &deleted_ids {
        crate::preview::on_session_deleted(s, id, &source);
    }
    let shown = workspace::active_session(s).is_some_and(|id| deleted_set.contains(id));
    // Snapshot displayed order before mutating favorites/session state so delete fallback picks
    // the visual neighbor rather than re-sorting the deleted favorite among non-favorites.
    let visible = crate::shell::sidebar::visible_session_ids(s);
    let mut favorites_changed = false;
    let mut expanded_changed = false;
    for id in &deleted_ids {
        favorites_changed |= s.session_actions.favorites.remove(id);
        expanded_changed |= s.session_actions.expanded.remove(id);
        s.session_actions.selected_sessions.remove(id);
    }
    if favorites_changed {
        s.session_actions.favorites_version = s.session_actions.favorites_version.wrapping_add(1);
    }
    if expanded_changed {
        s.session_actions.expanded_version = s.session_actions.expanded_version.wrapping_add(1);
    }
    for id in &deleted_ids {
        s.session_snapshots.remove_session(project_id, id);
        s.saved_form_drafts.remove_session(project_id, id);
        backend.client.remove_session_archived_flag(project_id, id);
        backend.client.remove_session_node(project_id, id);
    }
    workspace::forget_deleted_session_markers(s, &deleted_ids);
    for id in &deleted_ids {
        crate::launcher::clear_pending_warm_preview(s, Some(id));
        workspace::recover_missing_session_draft(s, id);
    }
    let batch_done = !deletion::any_shown(s);
    if let Some(l) = s.screen.launcher_mut() {
        l.sessions.retain(|r| !deleted_set.contains(r.id.as_str()));
        l.linked
            .rows
            .retain(|r| !deleted_set.contains(r.id.as_str()));
        l.bump_sessions_revision();
        for id in &deleted_ids {
            l.listed_sessions.remove(id);
        }
        l.visits.forget(&deleted_ids);
        l.search_results.forget_sessions(&deleted_ids, batch_done);
    }
    if shown {
        deletion::leave(s, session_id, &visible, &deleted_set, None, tx);
    }
    if batch_done {
        s.session_actions.delete_refresh_pending = false;
        workspace::schedule_catalogue_refresh(s);
    } else {
        s.session_actions.delete_refresh_pending = true;
    }
}
