use super::{
    DeleteDialog, RENAME_FOCUS, RenameDialog, active_scope, blocked_by_higher_modal, is_open,
};
use crate::{State, launcher, platform, shell::blank_cleanup, workspace};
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
    let favorite_warning = s.session_actions.favorites.contains(&session_id);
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
    let favorite_warning = session_ids
        .iter()
        .any(|id| s.session_actions.favorites.contains(id));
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
        s.session_actions.deleting.insert(session_id.clone());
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
        for (id, snapshot, done) in writes {
            let result = match snapshot {
                Some((directory, title, archived)) => {
                    backend
                        .delete_matching_session(&project, &id, &directory, &title, archived)
                        .await
                }
                None => backend.delete_session(&project, &id).await,
            }
            .map_err(|err| is_unauthorized(err.as_ref()));
            let failed = result.is_err();
            let _ = done.send(result).await;
            wake();
            if failed {
                break;
            }
        }
    });
    tx.instant();
}

pub(super) fn apply_renamed_title(s: &mut State, session_id: &str, title: &str) {
    if let Some(l) = s.screen.launcher_mut() {
        for row in &mut l.sessions {
            if row.id == session_id {
                row.title = title.to_owned();
            }
        }
        for row in &mut l.linked.rows {
            if row.id == session_id {
                row.title = title.to_owned();
            }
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
    s.transcript_display.pictures.clear();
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

pub(super) fn apply_deleted_session(
    s: &mut State,
    session_id: &str,
    return_focus: Option<String>,
    tx: &mut Tx,
) {
    crate::preview::on_session_deleted(s, session_id);
    let active = workspace::active_session(s) == Some(session_id);
    // Snapshot displayed order before mutating favorites/session state so delete fallback picks
    // the visual neighbor rather than re-sorting the deleted favorite among non-favorites.
    let visible = crate::shell::sidebar::visible_session_ids(s);
    if s.session_actions.favorites.remove(session_id) {
        s.session_actions.favorites_version = s.session_actions.favorites_version.wrapping_add(1);
    }
    if s.session_actions.expanded.remove(session_id) {
        s.session_actions.expanded_version = s.session_actions.expanded_version.wrapping_add(1);
    }
    s.session_actions.selected_sessions.remove(session_id);
    if let Some((backend, project, _)) = active_scope(s) {
        s.session_snapshots.remove_session(&project.id, session_id);
        s.saved_form_drafts.remove_session(&project.id, session_id);
        backend
            .client
            .remove_session_archived_flag(&project.id, session_id);
        backend.client.remove_session_node(&project.id, session_id);
    }
    crate::launcher::clear_pending_warm_preview(s, Some(session_id));
    let mut fallback = None;
    let mut focus_fallback = None;
    if let Some(l) = s.screen.launcher_mut() {
        if let Some(pos) = visible.iter().position(|id| id == session_id) {
            let neighbor = visible
                .iter()
                .skip(pos + 1)
                .chain(visible.iter().take(pos).rev())
                .find(|id| id.as_str() != session_id)
                .cloned();
            if active {
                fallback = neighbor.clone();
            }
            focus_fallback = neighbor;
        }
        l.sessions.retain(|r| r.id != session_id);
        l.linked.rows.retain(|r| r.id != session_id);
        l.bump_sessions_revision();
        l.search_results.forget_session(session_id);
        let first_remaining = visible
            .iter()
            .find(|id| id.as_str() != session_id)
            .cloned()
            .or_else(|| {
                l.sessions
                    .first()
                    .or_else(|| l.linked.rows.first())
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
        let switched = if let Some(next_id) = fallback {
            launcher::choose(s, next_id.clone(), tx);
            let mut switched = s.screen.launcher().is_some_and(|l| l.pending);
            if !switched {
                detach_deleted_active_session(s, session_id);
                if s.screen.launcher().is_some_and(|l| !l.pending) {
                    launcher::choose(s, next_id, tx);
                    switched = s.screen.launcher().is_some_and(|l| l.pending);
                }
            }
            switched
        } else {
            launcher::close_session(s, tx)
        };
        if !switched && workspace::active_session(s) == Some(session_id) {
            detach_deleted_active_session(s, session_id);
        }
    } else if let Some(target) = focus_fallback {
        tx.return_focus(format!("session-{target}"), tx.focus_visible());
    } else if let Some(target) = return_focus
        && crate::shell::sidebar::parse_row_focus_id(&target) != Some(session_id)
    {
        tx.return_focus(target, tx.focus_visible());
    }
    workspace::schedule_catalogue_refresh(s);
}
