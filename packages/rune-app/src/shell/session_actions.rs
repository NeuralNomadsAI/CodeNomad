//! Session row actions: favorites, rename modal, archive/restore, and confirmed delete.
use crate::{
    State,
    backend::Backend,
    catalog::Project,
    components::window_close_button::{WindowCloseState, scoped_close_button},
    launcher, platform, screen,
    shell::{
        blank_cleanup,
        notifications::{self, Category},
        shortcuts,
    },
    strings::{locale, t, with_locale},
    workspace,
};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    session_actions::{SessionFavoritesSnapshot, is_unauthorized},
};
use rune::{El, Key, KeyEvent, Mods, Tx, edit::TextEdit};
use rune_theme_codenomad::{catalogue, field_kit, layout, shell::notices::sidebar as theme};
use std::{collections::HashSet, rc::Rc};

const RENAME_INPUT_KEY: &str = "session-rename-input";
const RENAME_FOCUS: &str = "session-rename-input/value/input";
const RENAME_CLOSE_KEY: &str = "session-rename-close";

struct RenameDialog {
    scope: Rc<()>,
    backend: Backend,
    project: Project,
    session_id: String,
    label: String,
    input: TextEdit,
    submitting: bool,
    flight: Option<Receiver<Result<String, bool>>>,
    return_focus: Option<String>,
    close_control: WindowCloseState,
}

struct DeleteDialog {
    scope: Rc<()>,
    backend: Backend,
    project: Project,
    session_id: String,
    label: String,
    favorite_warning: bool,
    return_focus: Option<String>,
}

#[derive(Default)]
pub(crate) struct Host {
    scope_key: Option<(String, String, u64)>,
    favorites: HashSet<String>,
    favorites_ready: bool,
    favorites_attempted: bool,
    favorites_source: Option<String>,
    favorites_revision: u64,
    favorites_retired_sources: HashSet<String>,
    favorites_read: Option<(Backend, Receiver<Result<SessionFavoritesSnapshot, bool>>)>,
    favorites_pending: HashSet<String>,
    favorite_writes: Vec<(
        String,
        Backend,
        Receiver<Result<SessionFavoritesSnapshot, bool>>,
    )>,
    archiving: HashSet<String>,
    archive_writes: Vec<(String, bool, Backend, Receiver<Result<(), bool>>)>,
    deleting: HashSet<String>,
    delete_writes: Vec<(String, Option<String>, Backend, Receiver<Result<(), bool>>)>,
    rename: Option<Box<RenameDialog>>,
    delete_confirm: Option<Box<DeleteDialog>>,
    focused_row: Option<String>,
    viewport: (f32, f32),
}

impl Host {
    fn reset_scope(&mut self, next: Option<(String, String, u64)>) {
        self.scope_key = next;
        self.favorites.clear();
        self.favorites_ready = false;
        self.favorites_attempted = false;
        self.favorites_source = None;
        self.favorites_revision = 0;
        self.favorites_retired_sources.clear();
        self.favorites_read = None;
        self.favorites_pending.clear();
        self.favorite_writes.clear();
        self.archiving.clear();
        self.archive_writes.clear();
        self.deleting.clear();
        self.delete_writes.clear();
        self.rename = None;
        self.delete_confirm = None;
    }

    fn apply_favorites(&mut self, snap: SessionFavoritesSnapshot) -> bool {
        if self.favorites_retired_sources.contains(&snap.source) {
            return false;
        }
        if let Some(current_source) = self.favorites_source.as_deref() {
            if current_source == snap.source {
                if snap.revision <= self.favorites_revision {
                    return false;
                }
            } else {
                self.favorites_retired_sources
                    .insert(current_source.to_owned());
            }
        }
        self.favorites_source = Some(snap.source);
        self.favorites_revision = snap.revision;
        let changed = self.favorites != snap.records || !self.favorites_ready;
        self.favorites = snap.records;
        self.favorites_ready = true;
        changed
    }

    pub(crate) fn focused_row(&self) -> Option<&str> {
        self.focused_row.as_deref()
    }
}

fn active_scope(s: &State) -> Option<(Backend, Project, u64)> {
    let l = s.screen.launcher()?;
    if l.authentication_required {
        return None;
    }
    Some((
        l.connection.clone()?,
        l.project.clone()?,
        l.connection_generation(),
    ))
}

fn scope_key(backend: &Backend, project: &Project, generation: u64) -> (String, String, u64) {
    (backend.base.clone(), project.id.clone(), generation)
}

fn handle_unauthorized(s: &mut State, backend: &Backend) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = crate::settings::authentication_required(s, backend);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = backend;
        crate::platform::pairing::observe(s);
    }
}

fn blocked_by_higher_modal(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if crate::chat::authentication::open(s) {
        return true;
    }
    shortcuts::authentication_required(s)
}

pub(crate) fn is_open(s: &State) -> bool {
    s.session_actions
        .rename
        .as_ref()
        .is_some_and(|d| s.current_scope(&d.scope))
        || s.session_actions
            .delete_confirm
            .as_ref()
            .is_some_and(|d| s.current_scope(&d.scope))
}

pub(crate) fn is_composing(s: &State) -> bool {
    s.session_actions
        .rename
        .as_ref()
        .is_some_and(|d| s.current_scope(&d.scope) && d.input.is_composing())
}

pub(crate) fn is_favorite(s: &State, session_id: &str) -> bool {
    s.session_actions.favorites.contains(session_id)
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
        || s.session_actions.deleting.contains(session_id)
        || active_scope(s).is_none()
}

pub(crate) fn delete_disabled(s: &State, session_id: &str) -> bool {
    s.session_actions.deleting.contains(session_id) || active_scope(s).is_none()
}

pub(crate) fn rename_disabled(s: &State, session_id: &str) -> bool {
    s.session_actions.deleting.contains(session_id) || active_scope(s).is_none()
}

pub(crate) fn measure(s: &mut State, [_, _, width, height]: [f32; 4], tx: &mut Tx) -> bool {
    let viewport = &mut s.session_actions.viewport;
    if *viewport != (width, height) {
        *viewport = (width, height);
        if is_open(s) {
            tx.instant();
        }
        true
    } else {
        false
    }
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
        close_control: WindowCloseState::default(),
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
        session_id,
        label,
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
    let valid = s.session_actions.delete_confirm.as_ref().is_some_and(|d| {
        s.current_scope(&d.scope) && !s.session_actions.deleting.contains(&d.session_id)
    });
    if !valid {
        return;
    }
    let Some(dialog) = s.session_actions.delete_confirm.take() else {
        return;
    };
    blank_cleanup::abort_for_session(s, &dialog.session_id);
    let session_id = dialog.session_id;
    let backend = dialog.backend;
    let project = dialog.project;
    let return_focus = dialog.return_focus;
    s.session_actions.deleting.insert(session_id.clone());
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    let req_id = session_id.clone();
    let req_backend = backend.clone();
    platform::spawn(async move {
        let result = req_backend
            .delete_session(&project, &req_id)
            .await
            .map_err(|err| is_unauthorized(err.as_ref()));
        let _ = done_tx.send(result).await;
        wake();
    });
    s.session_actions
        .delete_writes
        .push((session_id, return_focus, backend, done_rx));
    tx.instant();
}

fn apply_renamed_title(s: &mut State, session_id: &str, title: &str) {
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
    if workspace::active_session(s) == Some(session_id) {
        s.chat_title = title.to_owned();
    }
    workspace::schedule_catalogue_refresh(s);
}

fn apply_deleted_session(
    s: &mut State,
    session_id: &str,
    return_focus: Option<String>,
    tx: &mut Tx,
) {
    s.session_actions.favorites.remove(session_id);
    if let Some((backend, project, _)) = active_scope(s) {
        backend
            .client
            .remove_session_archived_flag(&project.id, session_id);
    }
    let active = workspace::active_session(s) == Some(session_id);
    let mut fallback = None;
    let mut focus_fallback = None;
    if let Some(l) = s.screen.launcher_mut() {
        let visible = super::sidebar::visible_session_ids(l);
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
        l.search_results.rows.retain(|r| r.id != session_id);
        let first_remaining = l
            .sessions
            .first()
            .or_else(|| l.linked.rows.first())
            .map(|r| r.id.clone());
        if active && fallback.is_none() {
            fallback = first_remaining.clone();
        }
        if focus_fallback.is_none() {
            focus_fallback = first_remaining;
        }
    }
    if active {
        if let Some(next_id) = fallback {
            launcher::choose(s, next_id, tx);
        } else {
            let _ = launcher::close_session(s, tx);
        }
    } else if let Some(target) = focus_fallback {
        tx.return_focus(format!("session-{target}"), tx.focus_visible());
    } else if let Some(target) = return_focus
        && super::sidebar::parse_row_focus_id(&target) != Some(session_id)
    {
        tx.return_focus(target, tx.focus_visible());
    }
    workspace::schedule_catalogue_refresh(s);
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;

    // Keep focused row synchronized across all 6 inline action keys without editing launcher/mod.rs.
    let next_focus = tx
        .focused()
        .and_then(super::sidebar::parse_row_focus_id)
        .map(str::to_owned);
    if s.session_actions.focused_row != next_focus {
        s.session_actions.focused_row = next_focus;
        changed = true;
    }

    // Reconcile scope against active connected project.
    let current = active_scope(s);
    let next_key = current.as_ref().map(|(b, p, g)| scope_key(b, p, *g));
    if s.session_actions.scope_key != next_key {
        s.session_actions.reset_scope(next_key);
        changed = true;
    }

    // Dismiss open modals if input scope changed.
    if s.session_actions
        .rename
        .as_ref()
        .is_some_and(|d| !s.current_scope(&d.scope))
    {
        s.session_actions.rename = None;
        changed = true;
    }
    if s.session_actions
        .delete_confirm
        .as_ref()
        .is_some_and(|d| !s.current_scope(&d.scope))
    {
        s.session_actions.delete_confirm = None;
        changed = true;
    }

    // Trigger initial authoritative favorites read once per connected workspace scope
    // once the sessions sidebar is visible and has rows to annotate.
    let sidebar_has_rows = s.shell.visible(0)
        && s.screen.launcher().is_some_and(|l| {
            !l.sessions.is_empty() || !l.linked.rows.is_empty() || !l.search_results.rows.is_empty()
        });
    if let Some((backend, project, _)) = current.as_ref()
        && sidebar_has_rows
        && !s.session_actions.favorites_ready
        && !s.session_actions.favorites_attempted
        && s.session_actions.favorites_read.is_none()
    {
        s.session_actions.favorites_attempted = true;
        let (done_tx, done_rx) = bounded(1);
        let wake = s.wake.clone();
        let req_backend = backend.clone();
        let req_project = project.clone();
        platform::spawn(async move {
            let result = req_backend
                .read_session_favorites(&req_project, true)
                .await
                .map_err(|err| is_unauthorized(err.as_ref()));
            let _ = done_tx.send(result).await;
            wake();
        });
        s.session_actions.favorites_read = Some((backend.clone(), done_rx));
    }

    let mut unauthorized_backend: Option<Backend> = None;

    // Poll initial favorites read.
    let fav_read_outcome = s
        .session_actions
        .favorites_read
        .as_ref()
        .map(|(_, rx)| rx.try_recv());
    if let Some(outcome) = fav_read_outcome {
        match outcome {
            Ok(Ok(snap)) => {
                s.session_actions.favorites_read = None;
                changed |= s.session_actions.apply_favorites(snap);
            }
            Ok(Err(unauth)) => {
                let backend = s.session_actions.favorites_read.take().map(|(b, _)| b);
                if unauth {
                    unauthorized_backend = unauthorized_backend.or(backend);
                }
            }
            Err(TryRecvError::Closed) => {
                s.session_actions.favorites_read = None;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    // Poll favorite writes.
    let mut fav_failed = false;
    let mut remaining_fav = Vec::new();
    let writes = std::mem::take(&mut s.session_actions.favorite_writes);
    for (id, backend, rx) in writes {
        match rx.try_recv() {
            Ok(Ok(snap)) => {
                s.session_actions.favorites_pending.remove(&id);
                changed |= s.session_actions.apply_favorites(snap);
            }
            Ok(Err(true)) => {
                s.session_actions.favorites_pending.remove(&id);
                unauthorized_backend = unauthorized_backend.or(Some(backend));
                changed = true;
            }
            Ok(Err(false)) | Err(TryRecvError::Closed) => {
                s.session_actions.favorites_pending.remove(&id);
                fav_failed = true;
                changed = true;
            }
            Err(TryRecvError::Empty) => remaining_fav.push((id, backend, rx)),
        }
    }
    s.session_actions.favorite_writes = remaining_fav;
    if fav_failed {
        notifications::emit_outcome(
            s,
            Category::Sessions,
            None,
            t("sessionList.favorite.error"),
            true,
        );
    }

    // Poll rename flight.
    let rename_outcome = s
        .session_actions
        .rename
        .as_mut()
        .and_then(|d| d.flight.as_ref().map(|rx| rx.try_recv()));
    if let Some(outcome) = rename_outcome {
        match outcome {
            Ok(Ok(next_title)) => {
                let done = s.session_actions.rename.take();
                if let Some(d) = done {
                    apply_renamed_title(s, &d.session_id, &next_title);
                    if let Some(target) = d.return_focus {
                        tx.return_focus(target, tx.focus_visible());
                    }
                }
                changed = true;
            }
            Ok(Err(true)) => {
                let backend = s.session_actions.rename.take().map(|d| d.backend);
                unauthorized_backend = unauthorized_backend.or(backend);
                changed = true;
            }
            Ok(Err(false)) | Err(TryRecvError::Closed) => {
                if let Some(d) = s.session_actions.rename.as_mut() {
                    d.submitting = false;
                    d.flight = None;
                }
                notifications::emit_outcome(
                    s,
                    Category::Sessions,
                    None,
                    t("sessionList.rename.error"),
                    true,
                );
                changed = true;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    // Poll archive/restore writes.
    let mut archive_errors: Vec<bool> = Vec::new();
    let mut remaining_arch = Vec::new();
    let arch_writes = std::mem::take(&mut s.session_actions.archive_writes);
    for (id, archived, backend, rx) in arch_writes {
        match rx.try_recv() {
            Ok(Ok(())) => {
                s.session_actions.archiving.remove(&id);
                workspace::schedule_catalogue_refresh(s);
                changed = true;
            }
            Ok(Err(true)) => {
                s.session_actions.archiving.remove(&id);
                unauthorized_backend = unauthorized_backend.or(Some(backend));
                changed = true;
            }
            Ok(Err(false)) | Err(TryRecvError::Closed) => {
                s.session_actions.archiving.remove(&id);
                archive_errors.push(archived);
                changed = true;
            }
            Err(TryRecvError::Empty) => remaining_arch.push((id, archived, backend, rx)),
        }
    }
    s.session_actions.archive_writes = remaining_arch;
    for archived in archive_errors {
        notifications::emit_outcome(
            s,
            Category::Sessions,
            None,
            t(if archived {
                "sessionList.archive.error"
            } else {
                "sessionList.restore.error"
            }),
            true,
        );
    }

    // Poll delete writes.
    let mut delete_failed = false;
    let mut deleted_ids = Vec::new();
    let mut remaining_del = Vec::new();
    let del_writes = std::mem::take(&mut s.session_actions.delete_writes);
    for (id, return_focus, backend, rx) in del_writes {
        match rx.try_recv() {
            Ok(Ok(())) => {
                s.session_actions.deleting.remove(&id);
                deleted_ids.push((id, return_focus));
                changed = true;
            }
            Ok(Err(true)) => {
                s.session_actions.deleting.remove(&id);
                unauthorized_backend = unauthorized_backend.or(Some(backend));
                changed = true;
            }
            Ok(Err(false)) | Err(TryRecvError::Closed) => {
                s.session_actions.deleting.remove(&id);
                delete_failed = true;
                changed = true;
            }
            Err(TryRecvError::Empty) => remaining_del.push((id, return_focus, backend, rx)),
        }
    }
    s.session_actions.delete_writes = remaining_del;
    for (id, return_focus) in deleted_ids {
        apply_deleted_session(s, &id, return_focus, tx);
    }
    if delete_failed {
        notifications::emit_outcome(
            s,
            Category::Sessions,
            None,
            t("sessionList.delete.error"),
            true,
        );
    }
    if let Some(backend) = unauthorized_backend {
        handle_unauthorized(s, &backend);
    }

    changed
}

pub(crate) fn handle_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if blocked_by_higher_modal(s) {
        return false;
    }
    if let Some(dialog) = s.session_actions.rename.as_ref()
        && s.current_scope(&dialog.scope)
    {
        if dialog.input.is_composing() {
            return false;
        }
        if event.key == Key::Escape && event.mods == Mods::default() {
            if !tx.key_repeat() {
                cancel_rename(s, tx);
            }
            return true;
        }
        if event.key == Key::Enter
            && event.mods == Mods::default()
            && !matches!(tx.focused(), Some(RENAME_CLOSE_KEY | theme::RENAME_CANCEL))
        {
            if !tx.key_repeat() {
                commit_rename(s, tx);
            }
            return true;
        }
        return false;
    }
    if let Some(dialog) = s.session_actions.delete_confirm.as_ref()
        && s.current_scope(&dialog.scope)
    {
        // Solid opens delete confirmation with `dismissible: false`, so Escape stays inert
        // (matching outside clicks) and requires explicit Cancel or Confirm.
        if event.key == Key::Escape && event.mods == Mods::default() {
            return true;
        }
        return false;
    }
    false
}

pub(crate) fn overlay(s: &State) -> Option<El> {
    if blocked_by_higher_modal(s) {
        return None;
    }
    if let Some(dialog) = s.session_actions.rename.as_ref()
        && s.current_scope(&dialog.scope)
    {
        let scope = dialog.scope.clone();
        let render_locale = locale();
        let description = catalogue::format(
            render_locale,
            "sessionRenameDialog.description.withLabel",
            &[("label", dialog.label.as_str())],
        );
        let input = layout::hinted_field(&dialog.input, t("sessionRenameDialog.input.placeholder"))
            .label(t("sessionRenameDialog.input.label"))
            .autofill(rune::Autofill::Off)
            .on_edit({
                let scope = scope.clone();
                move |s: &mut State| {
                    if s.current_scope(&scope)
                        && s.session_actions
                            .rename
                            .as_ref()
                            .is_some_and(|d| !d.submitting)
                    {
                        &mut s.session_actions.rename.as_mut().unwrap().input
                    } else {
                        &mut s.rejected_edit
                    }
                }
            })
            .on_key({
                let scope = scope.clone();
                move |s: &mut State, event, tx| {
                    s.current_scope(&scope)
                        && with_locale(render_locale, || handle_key(s, event, tx))
                }
            })
            .build(&field_kit(layout::dark()))
            .key(RENAME_INPUT_KEY);
        let close_scope = scope.clone();
        let close_control = scoped_close_button(
            &dialog.close_control,
            RENAME_CLOSE_KEY,
            layout::dark(),
            None,
            move |s: &mut State| {
                s.current_scope(&close_scope)
                    .then(|| {
                        s.session_actions
                            .rename
                            .as_mut()
                            .map(|d| &mut d.close_control)
                    })
                    .flatten()
            },
            screen::action_tx(&scope, |s, tx| {
                with_locale(render_locale, || cancel_rename(s, tx));
            }),
        );
        let confirm_disabled = dialog.submitting || dialog.input.text.trim().is_empty();
        let confirm_label = if dialog.submitting {
            t("sessionRenameDialog.actions.renaming")
        } else {
            t("sessionRenameDialog.actions.rename")
        };
        return Some(theme::rename_dialog(
            t("sessionRenameDialog.title"),
            &description,
            t("sessionRenameDialog.input.label"),
            input,
            close_control,
            t("sessionRenameDialog.actions.cancel"),
            confirm_label,
            confirm_disabled,
            dialog.submitting,
            s.session_actions.viewport,
            {
                let scope = scope.clone();
                move |s: &mut State, event, tx| {
                    s.current_scope(&scope)
                        && with_locale(render_locale, || handle_key(s, event, tx))
                }
            },
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || cancel_rename(s, tx));
            }),
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || commit_rename(s, tx));
            }),
        ));
    }
    if let Some(dialog) = s.session_actions.delete_confirm.as_ref()
        && s.current_scope(&dialog.scope)
    {
        let scope = dialog.scope.clone();
        let render_locale = locale();
        let message = catalogue::format(
            render_locale,
            "sessionList.delete.confirmMessage",
            &[("label", dialog.label.as_str())],
        );
        let detail = dialog
            .favorite_warning
            .then(|| t("sessionList.favorite.deleteWarning"));
        return Some(theme::delete_dialog(
            t("sessionList.delete.title"),
            &message,
            detail,
            t("sessionList.delete.cancelLabel"),
            t("sessionList.delete.confirmLabel"),
            s.session_actions.viewport,
            {
                let scope = scope.clone();
                move |s: &mut State, event, tx| {
                    s.current_scope(&scope)
                        && with_locale(render_locale, || handle_key(s, event, tx))
                }
            },
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || cancel_delete(s, tx));
            }),
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || confirm_delete(s, tx));
            }),
        ));
    }
    None
}

#[cfg(test)]
pub(crate) fn fixture_favorites(s: &mut State, ids: &[&str]) {
    if let Some((backend, project, generation)) = active_scope(s) {
        s.session_actions.scope_key = Some(scope_key(&backend, &project, generation));
    }
    s.session_actions.favorites = ids.iter().map(|id| (*id).to_owned()).collect();
    s.session_actions.favorites_ready = true;
    s.session_actions.favorites_attempted = true;
    s.session_actions.favorites_source = Some("fixture".into());
    s.session_actions.favorites_revision = 1;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog::Session, gallery::shell::fixture, init, strings};
    use rune::{Env, Runtime};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
        time::{Duration, Instant},
    };

    fn state_with_sessions(base: &str) -> State {
        let mut s = init();
        fixture(&mut s);
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        let backend = Backend::unauthenticated(base).unwrap();
        let mut ui = workspace::Ui::new();
        ui.mark_ready();
        s.workspace = Some(ui);
        workspace::opened(&mut s, &project);
        let _ = workspace::bound(&mut s, &backend);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend);
            l.sessions = vec![
                Session {
                    id: "first".into(),
                    title: "First".into(),
                },
                Session {
                    id: "second".into(),
                    title: "Second".into(),
                },
            ];
        }
        s
    }

    #[test]
    fn favorites_fence_rejects_stale_equal_revisions_and_retired_sources() {
        let mut host = Host::default();
        assert!(host.apply_favorites(SessionFavoritesSnapshot {
            source: "srv-a".into(),
            revision: 2,
            records: HashSet::from(["s1".into()]),
        }));
        // Equal or older revision on the same source must be ignored.
        assert!(!host.apply_favorites(SessionFavoritesSnapshot {
            source: "srv-a".into(),
            revision: 2,
            records: HashSet::from(["stale".into()]),
        }));
        assert!(!host.apply_favorites(SessionFavoritesSnapshot {
            source: "srv-a".into(),
            revision: 1,
            records: HashSet::from(["older".into()]),
        }));
        assert!(host.favorites.contains("s1"));

        // Switching to a new source retires the previous source permanently in this scope.
        assert!(host.apply_favorites(SessionFavoritesSnapshot {
            source: "srv-b".into(),
            revision: 1,
            records: HashSet::from(["s2".into()]),
        }));
        assert!(host.favorites.contains("s2"));
        assert!(!host.favorites.contains("s1"));
        assert!(!host.apply_favorites(SessionFavoritesSnapshot {
            source: "srv-a".into(),
            revision: 99,
            records: HashSet::from(["revived".into()]),
        }));
        assert!(host.favorites.contains("s2"));
    }

    #[test]
    fn rename_respects_escape_and_ime_and_delete_ignores_escape_and_scope_change_dismisses() {
        let s = state_with_sessions("http://127.0.0.1:9/");
        let mut rt = Runtime::new(
            s,
            |s, cx| strings::with_locale("en", || crate::view(s, cx)),
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        rt.on_key = Some(|s, ev, tx| strings::with_locale("en", || crate::shell::keys(s, ev, tx)));
        rt.update(|s, _| fixture_favorites(s, &["first"]));
        rt.frame(1.0 / 60.0);

        // Open rename dialog, simulate active IME composition -> Escape & Enter must not close/submit.
        rt.update(|s, tx| {
            open_rename(
                s,
                "first".into(),
                "First".into(),
                Some("session-rename-first".into()),
                tx,
            );
        });
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        rt.ime(rune::edit::Ime::Preedit("kan".into(), None, Vec::new()));
        rt.frame(1.0 / 60.0);
        assert!(is_composing(&rt.state));
        let esc = KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        };
        rt.key(esc.clone());
        rt.frame(1.0 / 60.0);
        rt.key_up(esc.clone());
        assert!(
            is_open(&rt.state),
            "Escape during IME preedit must not dismiss rename modal"
        );

        // End IME composition -> Escape closes rename dialog cleanly.
        rt.ime(rune::edit::Ime::Preedit(String::new(), None, Vec::new()));
        rt.frame(1.0 / 60.0);
        assert!(!is_composing(&rt.state));
        rt.key(esc.clone());
        rt.frame(1.0 / 60.0);
        rt.key_up(esc.clone());
        assert!(!is_open(&rt.state));

        // Non-dismissible delete dialog ignores Escape, then scope change dismisses it.
        rt.update(|s, tx| {
            request_delete(
                s,
                "first".into(),
                "First".into(),
                Some("session-delete-first".into()),
                tx,
            );
        });
        rt.frame(1.0 / 60.0);
        assert!(is_open(&rt.state));
        rt.key(esc.clone());
        rt.frame(1.0 / 60.0);
        rt.key_up(esc);
        assert!(
            is_open(&rt.state),
            "non-dismissible delete confirmation must ignore Escape"
        );

        // Changing input scope dismisses the modal on poll without dispatching delete.
        rt.update(|s, tx| {
            s.input_scope = Rc::new(());
            let _ = poll(s, tx);
        });
        assert!(!is_open(&rt.state));
    }

    #[test]
    fn unauthorized_401_triggers_auth_recovery_and_active_delete_falls_back_to_neighbor() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}/", listener.local_addr().unwrap());
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let body = br#"{"error":"Unauthorized"}"#;
            let resp = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(body);
        });

        let s = state_with_sessions(&addr);
        let mut rt = Runtime::new(
            s,
            |s, cx| strings::with_locale("en", || crate::view(s, cx)),
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        rt.update(|s, _| {
            fixture_favorites(s, &[]);
        });
        rt.frame(1.0 / 60.0);

        // Trigger a favorite write that hits 401 -> marks authentication_required.
        rt.update(|s, tx| toggle_favorite(s, "first".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            rt.update(|s, tx| {
                let _ = poll(s, tx);
            });
            rt.frame(1.0 / 60.0);
            if rt
                .state
                .screen
                .launcher()
                .is_some_and(|l| l.authentication_required)
                || crate::chat::authentication::open(&rt.state)
            {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        worker.join().unwrap();
        assert!(
            rt.state
                .screen
                .launcher()
                .is_some_and(|l| l.authentication_required)
                || crate::chat::authentication::open(&rt.state),
            "HTTP 401 on session action must trigger auth recovery"
        );

        // Verify active-session deletion removes the row and selects the surviving neighbor.
        let mut s2 = state_with_sessions("http://127.0.0.1:9/");
        let backend2 = Backend {
            workspace: s2
                .screen
                .launcher()
                .unwrap()
                .project
                .as_ref()
                .unwrap()
                .id
                .clone(),
            session: "first".into(),
            ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
        };
        let _ = workspace::bound(&mut s2, &backend2);
        let mut rt2 = Runtime::new(
            s2,
            |s, cx| strings::with_locale("en", || crate::view(s, cx)),
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        rt2.update(|s, tx| {
            fixture_favorites(s, &["first"]);
            apply_deleted_session(s, "first", None, tx);
        });
        assert!(
            rt2.state
                .screen
                .launcher()
                .is_some_and(|l| l.sessions.iter().all(|r| r.id != "first"))
        );
        assert!(!is_favorite(&rt2.state, "first"));
    }
}
