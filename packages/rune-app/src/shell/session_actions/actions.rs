use super::{DeleteDialog, RENAME_FOCUS, RenameDialog, active_scope, is_open};
use crate::{
    State, launcher, platform,
    shell::{blank_cleanup, blocked_by_higher_modal},
    workspace,
};
use codenomad_client::{bounded, session_actions::is_unauthorized};
use rune::{Tx, edit::TextEdit};
use rune_theme_codenomad::shell::dialogs as theme;
use std::{collections::HashSet, rc::Rc};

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
        || s.session_actions.deleting.contains(session_id)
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
    if s.session_actions.deleting.contains(session_id) {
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
    s.session_actions.deleting.contains(session_id) || active_scope(s).is_none()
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
        backend,
        project,
        session_id,
        label,
        input,
        submitting: false,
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

pub(crate) fn commit_rename(s: &mut State, tx: &mut Tx) {
    if !s
        .session_actions
        .rename
        .as_ref()
        .is_some_and(|d| s.current_scope(&d.scope) && !d.submitting)
    {
        return;
    }
    let Some(dialog) = s.session_actions.rename.as_mut() else {
        return;
    };
    let trimmed = dialog.input.text.trim().to_owned();
    if trimmed.is_empty() {
        return;
    }
    dialog.submitting = true;
    let backend = dialog.backend.clone();
    let project = dialog.project.clone();
    let session_id = dialog.session_id.clone();
    let next_title = trimmed.clone();
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = backend
            .rename_session(&project, &session_id, &next_title)
            .await
            .map(|()| next_title)
            .map_err(|err| is_unauthorized(err.as_ref()));
        let _ = done_tx.send(result).await;
        wake();
    });
    dialog.flight = Some(done_rx);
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
    s.session_actions
        .archive_writes
        .push((session_id, next_archived, backend, done_rx));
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
        backend,
        project,
        session_ids: vec![session_id],
        is_bulk: false,
        label,
        favorite_warning,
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
        backend,
        project,
        session_ids,
        is_bulk: true,
        label: String::new(),
        favorite_warning,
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
    let titles = if let Some(dialog) = &s.session_actions.delete_confirm
        && dialog.is_bulk
    {
        let visible = crate::shell::sidebar::visible_session_titles(s);
        if s.screen
            .launcher()
            .is_none_or(|l| !l.show_search || !crate::launcher::search::Search::confirmed(s, l))
            || dialog
                .session_ids
                .iter()
                .any(|id| !visible.contains_key(id))
        {
            cancel_delete(s, tx);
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
    let backend = dialog.backend;
    let project = dialog.project;
    let is_bulk = dialog.is_bulk;
    let mut return_focus = dialog.return_focus;
    let mut ids = dialog.session_ids;
    if is_bulk {
        ids.sort_by_cached_key(|id| {
            let mut seen = HashSet::new();
            let mut parent = backend.session_parent_id(&project, id);
            while let Some(id) = parent {
                if !seen.insert(id.clone()) {
                    break;
                }
                parent = backend.session_parent_id(&project, &id);
            }
            std::cmp::Reverse(seen.len())
        });
    }
    let mut writes = Vec::new();
    for session_id in ids {
        if delete_disabled(s, &session_id) {
            continue;
        }
        let snapshot = if is_bulk {
            let Some(title) = titles.get(&session_id).cloned() else {
                continue;
            };
            let Some(directory) = backend.cached_session_directory(&project, &session_id) else {
                continue;
            };
            Some((
                directory,
                title,
                backend.is_session_archived(&project, &session_id),
            ))
        } else {
            None
        };
        blank_cleanup::abort_for_session(s, &session_id);
        s.session_actions.selected_sessions.remove(&session_id);
        let subtree = collect_deleted_subtree(s, &session_id);
        s.session_actions.deleting.insert(session_id.clone());
        s.session_actions
            .deleting_subtrees
            .insert(session_id.clone(), subtree);
        let (done_tx, done_rx) = bounded(1);
        writes.push((session_id.clone(), snapshot, done_tx));
        s.session_actions.delete_writes.push((
            session_id,
            return_focus.take(),
            is_bulk,
            backend.clone(),
            done_rx,
        ));
    }
    let wake = s.wake.clone();
    platform::spawn(async move {
        let mut writes = writes.into_iter();
        while let Some((id, snapshot, done)) = writes.next() {
            let result = match snapshot {
                Some((directory, title, archived)) => {
                    backend
                        .delete_matching_session(&project, &id, &directory, &title, archived)
                        .await
                }
                None => backend.delete_session(&project, &id).await,
            };
            let outcome = match result {
                Ok(()) => super::DeleteOutcome::Deleted,
                Err(err) if is_unauthorized(err.as_ref()) => super::DeleteOutcome::Unauthorized,
                Err(_) => super::DeleteOutcome::Failed,
            };
            let failed = !matches!(outcome, super::DeleteOutcome::Deleted);
            let _ = done.send(outcome).await;
            if failed {
                for (_, _, remaining_done) in writes {
                    let _ = remaining_done.send(super::DeleteOutcome::Aborted).await;
                }
                wake();
                break;
            }
            wake();
        }
    });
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

fn detach_deleted_active_session(s: &mut State, session_id: &str) {
    let _ = workspace::unselect_session(s, session_id);
    s.notifications.supersede_navigation();
    crate::timeline::search::close(s);
    s.attachments.cancel();
    s.composer.picker.reset();
    s.composer.device.cancel();
    s.commands = None;
    s.incoming = None;
    s.reader = None;
    s.agent = None;
    s.attachments = Default::default();
    s.composer = Default::default();
    s.transcript_display.messages = Default::default();
    s.transcript_display.pictures.unbind();
    s.transcript_display.usage_family = Default::default();
    s.status_permissions.detach();
    s.status_services.attach(None);
    s.panel_scripts.bind(None);
    s.status_usage.invalidate();
    s.history_detached = false;
    s.stream_offline = false;
    s.messages.clear();
    s.chat_title.clear();
    s.draft = TextEdit::new("");
    s.phase = crate::Phase::Ready;
    s.show_launcher();
    if let Some(files) = &mut s.files {
        files.close_reader();
        files.online(false);
    }
    s.input_scope = Rc::new(());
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
    if s.screen.launcher().is_some_and(|l| l.pending)
        || s.session_actions.deleting.contains(id)
        || s.session_actions
            .deleting_subtrees
            .values()
            .any(|ids| ids.contains(id))
    {
        return false;
    }
    let Some((backend, _, _)) = active_scope(s) else {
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
    apply_deleted_session(s, &backend, &id, None, tx);
    true
}

pub(super) fn apply_deleted_session(
    s: &mut State,
    backend: &crate::backend::Backend,
    session_id: &str,
    return_focus: Option<String>,
    tx: &mut Tx,
) {
    let captured = s
        .session_actions
        .deleting_subtrees
        .remove(session_id)
        .unwrap_or_default();
    let deleted_ids = collect_deleted_subtree_with_captured(s, session_id, captured);
    let deleted_set: HashSet<&str> = deleted_ids.iter().map(String::as_str).collect();
    let source = backend.into();
    for id in &deleted_ids {
        crate::preview::on_session_deleted(s, id, &source);
    }
    let active_id = workspace::active_session(s).map(str::to_owned);
    let active = active_id
        .as_deref()
        .is_some_and(|id| deleted_set.contains(id));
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
    if let Some((backend, project, _)) = active_scope(s) {
        for id in &deleted_ids {
            s.session_snapshots.remove_session(&project.id, id);
            s.saved_form_drafts.remove_session(&project.id, id);
            backend.client.remove_session_archived_flag(&project.id, id);
            backend.client.remove_session_node(&project.id, id);
        }
    }
    workspace::forget_deleted_session_markers(s, &deleted_ids);
    for id in &deleted_ids {
        crate::launcher::clear_pending_warm_preview(s, Some(id));
        workspace::recover_missing_session_draft(s, id);
    }
    let batch_done = s.session_actions.deleting.is_empty();
    let mut deleting_subtrees: HashSet<String> = s
        .session_actions
        .deleting
        .iter()
        .flat_map(|id| collect_deleted_subtree(s, id))
        .collect();
    for ids in s.session_actions.deleting_subtrees.values() {
        deleting_subtrees.extend(ids.iter().cloned());
    }
    let mut fallback = None;
    let mut focus_fallback = None;
    if let Some(l) = s.screen.launcher_mut() {
        let is_surviving = |id: &String| {
            !deleted_set.contains(id.as_str()) && !deleting_subtrees.contains(id.as_str())
        };
        if let Some(pos) = visible.iter().position(|id| id == session_id) {
            let neighbor = visible
                .iter()
                .skip(pos + 1)
                .chain(visible.iter().take(pos).rev())
                .find(|id| is_surviving(id))
                .cloned();
            if active {
                fallback = neighbor.clone();
            }
            focus_fallback = neighbor;
        }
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
        let first_remaining = visible
            .iter()
            .find(|id| is_surviving(id))
            .cloned()
            .or_else(|| {
                l.sessions
                    .iter()
                    .chain(l.linked.rows.iter())
                    .find(|r| !deleting_subtrees.contains(&r.id))
                    .map(|r| r.id.clone())
            });
        if active && fallback.is_none() {
            fallback = first_remaining.clone();
        }
        if focus_fallback.is_none() {
            focus_fallback = first_remaining;
        }
    }
    if active {
        let active_target = active_id.as_deref().unwrap_or(session_id);
        let switched = if let Some(next_id) = fallback {
            launcher::choose(s, next_id.clone(), tx);
            let mut switched = s.screen.launcher().is_some_and(|l| l.pending);
            if !switched {
                detach_deleted_active_session(s, active_target);
                if s.screen.launcher().is_some_and(|l| !l.pending) {
                    launcher::choose(s, next_id, tx);
                    switched = s.screen.launcher().is_some_and(|l| l.pending);
                }
            }
            switched
        } else {
            launcher::close_session(s, tx)
        };
        if !switched && workspace::active_session(s) == Some(active_target) {
            detach_deleted_active_session(s, active_target);
        }
    } else if let Some(target) = focus_fallback {
        tx.return_focus(format!("session-{target}"), tx.focus_visible());
    } else if let Some(target) = return_focus
        && crate::shell::sidebar::parse_row_focus_id(&target)
            .is_none_or(|id| !deleted_set.contains(id) && !deleting_subtrees.contains(id))
    {
        tx.return_focus(target, tx.focus_visible());
    }
    if batch_done {
        s.session_actions.delete_refresh_pending = false;
        workspace::schedule_catalogue_refresh(s);
    } else {
        s.session_actions.delete_refresh_pending = true;
    }
}
