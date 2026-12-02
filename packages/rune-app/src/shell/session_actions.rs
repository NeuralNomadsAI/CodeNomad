//! Session row actions: favorites, rename modal, archive/restore, and confirmed delete.
use crate::{
    State,
    backend::Backend,
    catalog::{Project, Sessions},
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
    Receiver, Sender, TryRecvError, bounded,
    session_actions::{SessionFavoritesSnapshot, is_unauthorized},
};
use rune::{El, Key, KeyEvent, Mods, Tx, edit::TextEdit};
use rune_theme_codenomad::{catalogue, field_kit, layout, shell::dialogs as theme};
use std::{
    collections::{HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    rc::Rc,
};

const MAX_AUTO_PAGES: usize = 128;
const MAX_AUTO_BYTES: usize = 16 * 1024 * 1024;

type AutoPageFlight = (
    String,
    u64,
    u64,
    String,
    Backend,
    Sender<()>,
    Receiver<Result<Sessions, bool>>,
);

fn cursor_fingerprint(cursor: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    cursor.hash(&mut hasher);
    hasher.finish()
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArchiveFilter {
    Active,
    Archived,
    All,
}

impl ArchiveFilter {
    pub(crate) fn constraint(self) -> Option<bool> {
        match self {
            Self::Active => Some(false),
            Self::Archived => Some(true),
            Self::All => None,
        }
    }
}

impl Default for ArchiveFilter {
    fn default() -> Self {
        Self::Active
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionSort {
    Activity,
    Name,
    Worktree,
}

impl Default for SessionSort {
    fn default() -> Self {
        Self::Activity
    }
}

struct FilterBarState {
    sort_by: SessionSort,
    sort_open: bool,
    worktree_directory: String,
    worktree_open: bool,
    archive_filter: ArchiveFilter,
    archive_filter_open: bool,
    include_main_sessions: bool,
    include_subsessions: bool,
    favorites_only: bool,
}

impl Default for FilterBarState {
    fn default() -> Self {
        Self {
            sort_by: SessionSort::Activity,
            sort_open: false,
            worktree_directory: String::new(),
            worktree_open: false,
            archive_filter: ArchiveFilter::Active,
            archive_filter_open: false,
            include_main_sessions: true,
            include_subsessions: false,
            favorites_only: false,
        }
    }
}

impl FilterBarState {
    fn close_menus(&mut self) -> bool {
        let changed = self.sort_open || self.worktree_open || self.archive_filter_open;
        self.sort_open = false;
        self.worktree_open = false;
        self.archive_filter_open = false;
        changed
    }
}

struct DeleteDialog {
    scope: Rc<()>,
    backend: Backend,
    project: Project,
    session_ids: Vec<String>,
    is_bulk: bool,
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
    delete_writes: Vec<(
        String,
        Option<String>,
        bool,
        Backend,
        Receiver<Result<(), bool>>,
    )>,
    rename: Option<Box<RenameDialog>>,
    delete_confirm: Option<Box<DeleteDialog>>,
    focused_row: Option<String>,
    expanded: HashSet<String>,
    filters: FilterBarState,
    collation: std::cell::OnceCell<Option<crate::platform::collation::Collation>>,
    selected_sessions: HashSet<String>,
    pub(super) selection_sweep: rune_theme_codenomad::toggle_sweep::Sweep<Vec<String>>,
    last_active_session: Option<String>,
    auto_page: Option<AutoPageFlight>,
    auto_page_epoch: u64,
    auto_page_seen_cursors: HashSet<u64>,
    auto_page_count: usize,
    auto_page_halted: bool,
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
        self.expanded.clear();
        self.filters = FilterBarState::default();
        self.selected_sessions.clear();
        self.selection_sweep = Default::default();
        self.last_active_session = None;
        self.auto_page = None;
        self.auto_page_epoch = 0;
        self.auto_page_seen_cursors.clear();
        self.auto_page_count = 0;
        self.auto_page_halted = false;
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

pub(crate) fn favorite_ids(s: &State) -> HashSet<String> {
    s.session_actions.favorites.clone()
}

pub(crate) fn is_expanded(s: &State, session_id: &str) -> bool {
    s.session_actions.expanded.contains(session_id)
}

pub(crate) fn is_auto_paging(s: &State) -> bool {
    s.session_actions.auto_page.is_some()
}

pub(crate) fn sort_by(s: &State) -> SessionSort {
    s.session_actions.filters.sort_by
}

pub(crate) fn sort_open(s: &State) -> bool {
    s.session_actions.filters.sort_open
}

pub(crate) fn toggle_sort_open(s: &mut State) {
    let next = !s.session_actions.filters.sort_open;
    s.session_actions.filters.close_menus();
    s.session_actions.filters.sort_open = next;
}

pub(crate) fn close_sort(s: &mut State) {
    s.session_actions.filters.sort_open = false;
}

pub(crate) fn set_sort_by(s: &mut State, sort: SessionSort, tx: &mut Tx) {
    s.session_actions.filters.sort_by = sort;
    s.session_actions.filters.sort_open = false;
    tx.instant();
}

pub(crate) fn worktree_filter(s: &State) -> &str {
    &s.session_actions.filters.worktree_directory
}

pub(crate) fn worktree_filter_open(s: &State) -> bool {
    s.session_actions.filters.worktree_open
}

pub(crate) fn toggle_worktree_filter_open(s: &mut State) {
    let next = !s.session_actions.filters.worktree_open;
    s.session_actions.filters.close_menus();
    s.session_actions.filters.worktree_open = next;
}

pub(crate) fn close_worktree_filter(s: &mut State) {
    s.session_actions.filters.worktree_open = false;
}

pub(crate) fn set_worktree_filter(s: &mut State, directory: String, tx: &mut Tx) {
    s.session_actions.filters.worktree_directory = directory;
    s.session_actions.filters.worktree_open = false;
    prune_filtered_selection(s);
    tx.instant();
}

pub(crate) fn archive_filter(s: &State) -> ArchiveFilter {
    s.session_actions.filters.archive_filter
}

pub(crate) fn archive_filter_open(s: &State) -> bool {
    s.session_actions.filters.archive_filter_open
}

pub(crate) fn toggle_archive_filter_open(s: &mut State) {
    let next = !s.session_actions.filters.archive_filter_open;
    s.session_actions.filters.close_menus();
    s.session_actions.filters.archive_filter_open = next;
}

pub(crate) fn close_archive_filter(s: &mut State) {
    s.session_actions.filters.archive_filter_open = false;
}

pub(crate) fn set_archive_filter(s: &mut State, filter: ArchiveFilter, tx: &mut Tx) {
    s.session_actions.filters.archive_filter = filter;
    s.session_actions.filters.archive_filter_open = false;
    prune_filtered_selection(s);
    tx.instant();
}

pub(crate) fn archive_changed(s: &mut State, id: &str, archived: bool) {
    if archive_filter(s)
        .constraint()
        .is_some_and(|want| want != archived)
    {
        s.session_actions.selected_sessions.remove(id);
    }
    if let Some(l) = s.screen.launcher_mut() {
        l.search_results.invalidate();
    }
}

pub(crate) fn include_main_sessions(s: &State) -> bool {
    s.session_actions.filters.include_main_sessions
}

pub(crate) fn toggle_include_main_sessions(s: &mut State, tx: &mut Tx) {
    s.session_actions.filters.include_main_sessions =
        !s.session_actions.filters.include_main_sessions;
    prune_filtered_selection(s);
    tx.instant();
}

pub(crate) fn include_subsessions(s: &State) -> bool {
    s.session_actions.filters.include_subsessions
}

pub(crate) fn toggle_include_subsessions(s: &mut State, tx: &mut Tx) {
    s.session_actions.filters.include_subsessions = !s.session_actions.filters.include_subsessions;
    prune_filtered_selection(s);
    tx.instant();
}

pub(crate) fn favorites_only(s: &State) -> bool {
    s.session_actions.filters.favorites_only
}

pub(crate) fn toggle_favorites_only(s: &mut State, tx: &mut Tx) {
    // Match Solid `session-list.tsx`: turning on Favorites only also enables Subsessions
    // so favorited child sessions are surfaced immediately.
    if !s.session_actions.filters.favorites_only {
        s.session_actions.filters.include_subsessions = true;
    }
    s.session_actions.filters.favorites_only = !s.session_actions.filters.favorites_only;
    prune_filtered_selection(s);
    tx.instant();
}

pub(crate) fn show_hidden_matches(s: &mut State, tx: &mut Tx) {
    s.session_actions.filters.include_main_sessions = true;
    s.session_actions.filters.include_subsessions = true;
    tx.instant();
}

pub(crate) fn reset_filter_bar(s: &mut State) {
    s.session_actions.filters = FilterBarState::default();
    s.session_actions.selected_sessions.clear();
}

pub(crate) fn compare_locale(s: &State, a: &str, b: &str) -> std::cmp::Ordering {
    s.session_actions
        .collation
        .get_or_init(|| crate::platform::collation::Collation::try_default().ok())
        .as_ref()
        .and_then(|collation| collation.compare(a, b).ok())
        .unwrap_or_else(|| {
            a.to_lowercase()
                .cmp(&b.to_lowercase())
                .then_with(|| a.cmp(b))
        })
}

pub(crate) fn is_selected(s: &State, session_id: &str) -> bool {
    s.session_actions.selected_sessions.contains(session_id)
}

pub(crate) fn close_filter_bar(s: &mut State) -> bool {
    let changed = !s.session_actions.selected_sessions.is_empty();
    s.session_actions.selected_sessions.clear();
    s.session_actions.selection_sweep = Default::default();
    s.session_actions.filters.close_menus() || changed
}

pub(crate) fn prune_filtered_selection(s: &mut State) -> bool {
    if s.session_actions.selected_sessions.is_empty() {
        return false;
    }
    let visible: HashSet<_> = super::sidebar::visible_session_ids(s).into_iter().collect();
    let selected = &mut s.session_actions.selected_sessions;
    let before = selected.len();
    selected.retain(|id| visible.contains(id));
    selected.len() != before
}

pub(crate) fn toggle_selected_many(s: &mut State, ids: Vec<String>, selected: bool, tx: &mut Tx) {
    for id in ids {
        if selected {
            s.session_actions.selected_sessions.insert(id);
        } else {
            s.session_actions.selected_sessions.remove(&id);
        }
    }
    tx.instant();
}

pub(crate) fn toggle_select_all(s: &mut State, visible_ids: Vec<String>, tx: &mut Tx) {
    if visible_ids.is_empty() {
        return;
    }
    let all_selected = visible_ids
        .iter()
        .all(|id| s.session_actions.selected_sessions.contains(id));
    if all_selected {
        for id in visible_ids {
            s.session_actions.selected_sessions.remove(&id);
        }
    } else {
        for id in visible_ids {
            s.session_actions.selected_sessions.insert(id);
        }
    }
    tx.instant();
}

pub(crate) fn clear_selection(s: &mut State, tx: &mut Tx) {
    if !s.session_actions.selected_sessions.is_empty() {
        s.session_actions.selected_sessions.clear();
        tx.instant();
    }
}

pub(crate) fn toggle_expanded(s: &mut State, session_id: String) {
    if !s.session_actions.expanded.remove(&session_id) {
        s.session_actions.expanded.insert(session_id);
    }
}

#[cfg(test)]
pub(crate) fn seed_favorites_for_test(s: &mut State, ids: &[&str]) {
    s.session_actions.favorites = ids.iter().map(|id| (*id).to_owned()).collect();
    s.session_actions.favorites_ready = true;
}

fn find_ancestor_path(
    backend: &Backend,
    project: &Project,
    parent_id: &str,
    target_id: &str,
    depth: usize,
    visited: &mut HashSet<String>,
    path: &mut Vec<String>,
) -> bool {
    if depth >= 8 || !visited.insert(parent_id.to_owned()) {
        return false;
    }
    for child in backend.session_children(project, parent_id) {
        if child.id == target_id {
            path.push(parent_id.to_owned());
            return true;
        }
        if find_ancestor_path(
            backend,
            project,
            &child.id,
            target_id,
            depth + 1,
            visited,
            path,
        ) {
            path.push(parent_id.to_owned());
            return true;
        }
    }
    false
}

fn expand_ancestors_for_active(s: &mut State) -> bool {
    let active = workspace::active_session(s).map(str::to_owned);
    if active.is_none() {
        s.session_actions.last_active_session = None;
        return false;
    }
    if s.session_actions.last_active_session == active {
        return false;
    }
    let Some(target_id) = active else {
        return false;
    };
    let Some((backend, project, _)) = active_scope(s) else {
        return false;
    };
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    let roots: Vec<String> = l
        .sessions
        .iter()
        .chain(l.linked.rows.iter())
        .map(|row| row.id.clone())
        .collect();
    if roots.iter().any(|id| id == &target_id) {
        s.session_actions.last_active_session = Some(target_id);
        return false;
    }
    let mut visited = HashSet::new();
    let mut path = Vec::new();
    for root in roots {
        if find_ancestor_path(
            &backend,
            &project,
            &root,
            &target_id,
            0,
            &mut visited,
            &mut path,
        ) {
            break;
        }
    }
    if path.is_empty() {
        // Leave `last_active_session` unlatched so a later background page can still expand it.
        return false;
    }
    s.session_actions.last_active_session = Some(target_id);
    let mut changed = false;
    for ancestor in path {
        changed |= s.session_actions.expanded.insert(ancestor);
    }
    changed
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
        let visible = super::sidebar::visible_session_titles(s);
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
    s.status_permissions.attach(None);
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

fn apply_deleted_session(
    s: &mut State,
    session_id: &str,
    return_focus: Option<String>,
    tx: &mut Tx,
) {
    crate::preview::on_session_deleted(s, session_id);
    let active = workspace::active_session(s) == Some(session_id);
    // Compute displayed order before mutating favorite/expansion state so delete fallback picks
    // the visual neighbor rather than re-sorting the deleted favorite among non-favorites.
    let visible = super::sidebar::visible_session_ids(s);
    s.session_actions.favorites.remove(session_id);
    s.session_actions.expanded.remove(session_id);
    s.session_actions.selected_sessions.remove(session_id);
    if let Some((backend, project, _)) = active_scope(s) {
        s.session_snapshots.remove_session(&project.id, session_id);
        s.saved_form_drafts.remove_session(&project.id, session_id);
        backend
            .client
            .remove_session_archived_flag(&project.id, session_id);
        backend.client.remove_session_node(&project.id, session_id);
    }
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

    if s.screen.launcher().is_none_or(|l| !l.show_search) {
        changed |= close_filter_bar(s);
    } else if !s.shell.visible(0) {
        changed |= s.session_actions.filters.close_menus();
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
                archive_changed(s, &id, archived);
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
    let mut single_delete_failed = false;
    let mut bulk_delete_failed = 0usize;
    let mut deleted_ids = Vec::new();
    let mut remaining_del = Vec::new();
    let del_writes = std::mem::take(&mut s.session_actions.delete_writes);
    for (id, return_focus, is_bulk, backend, rx) in del_writes {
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
                if is_bulk {
                    bulk_delete_failed += 1;
                } else {
                    single_delete_failed = true;
                }
                changed = true;
            }
            Err(TryRecvError::Empty) => {
                remaining_del.push((id, return_focus, is_bulk, backend, rx))
            }
        }
    }
    s.session_actions.delete_writes = remaining_del;
    for (id, return_focus) in deleted_ids {
        apply_deleted_session(s, &id, return_focus, tx);
    }
    if single_delete_failed {
        notifications::emit_outcome(
            s,
            Category::Sessions,
            None,
            t("sessionList.delete.error"),
            true,
        );
    }
    if bulk_delete_failed > 0 {
        let count_text = bulk_delete_failed.to_string();
        let message = catalogue::format(
            locale(),
            if bulk_delete_failed == 1 {
                "sessionList.bulkDelete.error.one"
            } else {
                "sessionList.bulkDelete.error.other"
            },
            &[("count", &count_text)],
        );
        notifications::emit_outcome(s, Category::Sessions, None, message, true);
    }
    // SH9: non-blocking background pagination (never sets `l.pending` or locks the sidebar).
    let current_epoch = s.screen.launcher().map_or(0, |l| l.listing_epoch);
    if s.session_actions.auto_page_epoch != current_epoch {
        s.session_actions.auto_page_epoch = current_epoch;
        s.session_actions.auto_page = None;
        s.session_actions.auto_page_halted = false;
        s.session_actions.auto_page_seen_cursors.clear();
        s.session_actions.auto_page_count = 0;
    }

    let page_outcome = s
        .session_actions
        .auto_page
        .as_ref()
        .map(|(_, _, _, _, _, _, rx)| rx.try_recv());
    if let Some(outcome) = page_outcome {
        match outcome {
            Ok(Ok(mut page)) => {
                if let Some((pid, gen_id, epoch, cursor, _, _, _)) =
                    s.session_actions.auto_page.take()
                {
                    let scope_matches =
                        active_scope(s).is_some_and(|(_, p, g)| p.id == pid && g == gen_id);
                    let selected = workspace::active_session(s).map(str::to_owned);
                    let mut note_present = None;
                    if scope_matches
                        && let Some(l) = s.screen.launcher_mut()
                        && l.listing_epoch == epoch
                        && l.next.as_deref() == Some(cursor.as_str())
                    {
                        let mut existing: HashSet<String> =
                            l.sessions.iter().map(|r| r.id.clone()).collect();
                        let mut bytes: usize =
                            l.sessions.iter().map(|r| r.id.len() + r.title.len()).sum();
                        let mut hit_byte_cap = false;
                        let mut bounded_rows = Vec::with_capacity(page.rows.len());
                        for row in page.rows {
                            let row_bytes = row.id.len() + row.title.len();
                            if bytes.saturating_add(row_bytes) > MAX_AUTO_BYTES {
                                hit_byte_cap = true;
                                break;
                            }
                            if existing.insert(row.id.clone()) {
                                bytes = bytes.saturating_add(row_bytes);
                            }
                            bounded_rows.push(row);
                        }
                        page.rows = bounded_rows;
                        if hit_byte_cap {
                            page.next = None;
                        }
                        let listed_ids =
                            l.apply_background_page(&cursor, page, selected.as_deref());
                        if !l.authentication_required && !listed_ids.is_empty() {
                            note_present = Some(listed_ids);
                        }
                        s.session_actions.auto_page_count += 1;
                        if let Some(next) = l.next.as_deref() {
                            let fp = cursor_fingerprint(next);
                            if hit_byte_cap
                                || s.session_actions.auto_page_seen_cursors.contains(&fp)
                                || s.session_actions.auto_page_count >= MAX_AUTO_PAGES
                                || bytes >= MAX_AUTO_BYTES
                            {
                                l.next = None;
                                s.session_actions.auto_page_halted = true;
                            }
                        } else if hit_byte_cap {
                            s.session_actions.auto_page_halted = true;
                        } else {
                            s.session_actions.auto_page_seen_cursors.clear();
                            s.session_actions.auto_page_count = 0;
                        }
                        changed = true;
                    }
                    if let Some(ids) = note_present {
                        workspace::note_restored_draft_sessions_present(s, &ids);
                    }
                }
            }
            Ok(Err(true)) => {
                let backend = s
                    .session_actions
                    .auto_page
                    .take()
                    .map(|(_, _, _, _, b, _, _)| b);
                s.session_actions.auto_page_halted = true;
                unauthorized_backend = unauthorized_backend.or(backend);
                changed = true;
            }
            Ok(Err(false)) | Err(TryRecvError::Closed) => {
                // Keep all already-loaded rows usable, surface list error + Retry, and halt auto-paging.
                if let Some((pid, gen_id, epoch, _, _, _, _)) = s.session_actions.auto_page.take() {
                    let scope_matches =
                        active_scope(s).is_some_and(|(_, p, g)| p.id == pid && g == gen_id);
                    if scope_matches
                        && let Some(l) = s.screen.launcher_mut()
                        && l.listing_epoch == epoch
                    {
                        l.error = Some("rune.list_error");
                    }
                }
                s.session_actions.auto_page_halted = true;
                changed = true;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    if s.session_actions.auto_page.is_none()
        && s.screen.launcher().is_some_and(|l| l.next.is_none())
    {
        s.session_actions.auto_page_halted = false;
        s.session_actions.auto_page_seen_cursors.clear();
        s.session_actions.auto_page_count = 0;
    }

    if s.session_actions.auto_page.is_none()
        && !s.session_actions.auto_page_halted
        && workspace::input_ready(s)
        && let Some((backend, project, generation)) = active_scope(s)
        && let Some((cursor, bytes, epoch)) = s.screen.launcher().and_then(|l| {
            (!l.pending
                && !l.authentication_required
                && l.error.is_none()
                && l.can_page()
                && !(l.show_search && !l.search.text.trim().is_empty()))
            .then(|| {
                let cursor = l.next.clone()?;
                let bytes: usize = l.sessions.iter().map(|r| r.id.len() + r.title.len()).sum();
                Some((cursor, bytes, l.listing_epoch))
            })
            .flatten()
        })
    {
        let fp = cursor_fingerprint(&cursor);
        if s.session_actions.auto_page_count >= MAX_AUTO_PAGES
            || bytes >= MAX_AUTO_BYTES
            || !s.session_actions.auto_page_seen_cursors.insert(fp)
        {
            if let Some(l) = s.screen.launcher_mut() {
                l.next = None;
            }
            s.session_actions.auto_page_halted = true;
        } else {
            let (done_tx, done_rx) = bounded(1);
            let (cancel_tx, cancel_rx) = bounded(1);
            let req_backend = backend.clone();
            let req_project = project.clone();
            let req_cursor = cursor.clone();
            let reads = s.reads.clone();
            let wake = s.wake.clone();
            platform::spawn(async move {
                let work = async {
                    let _permit = reads.background(&cancel_rx).await?;
                    Some(
                        req_backend
                            .sessions(&req_project, Some(&req_cursor))
                            .await
                            .map_err(|err| is_unauthorized(err.as_ref())),
                    )
                };
                if let Some(Some(result)) =
                    codenomad_client::runtime::until_closed(&done_tx, work).await
                {
                    let _ = done_tx.send(result).await;
                    wake();
                }
            });
            s.session_actions.auto_page = Some((
                project.id, generation, epoch, cursor, backend, cancel_tx, done_rx,
            ));
            changed = true;
        }
    }

    if let Some(backend) = unauthorized_backend {
        handle_unauthorized(s, &backend);
    }

    // SH7: expand ancestor rows when navigating directly to a sub-session.
    changed |= expand_ancestors_for_active(s);
    if changed {
        prune_filtered_selection(s);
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
        let (title, message, cancel_label, confirm_label) = if dialog.is_bulk {
            let count = dialog.session_ids.len();
            let count_text = count.to_string();
            let msg = catalogue::format(
                render_locale,
                if count == 1 {
                    "sessionList.bulkDelete.confirmMessage.one"
                } else {
                    "sessionList.bulkDelete.confirmMessage.other"
                },
                &[("count", &count_text)],
            );
            (
                t("sessionList.bulkDelete.title"),
                msg,
                t("sessionList.bulkDelete.cancelLabel"),
                t("sessionList.bulkDelete.confirmLabel"),
            )
        } else {
            let msg = catalogue::format(
                render_locale,
                "sessionList.delete.confirmMessage",
                &[("label", dialog.label.as_str())],
            );
            (
                t("sessionList.delete.title"),
                msg,
                t("sessionList.delete.cancelLabel"),
                t("sessionList.delete.confirmLabel"),
            )
        };
        let detail = dialog
            .favorite_warning
            .then(|| t("sessionList.favorite.deleteWarning"));
        return Some(theme::delete_dialog(
            title,
            &message,
            detail,
            cancel_label,
            confirm_label,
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
        listener.set_nonblocking(true).unwrap();
        let addr = format!("http://{}/", listener.local_addr().unwrap());
        let worker = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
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
                        return;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => return,
                }
            }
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

        // Serve bind_session_placed for surviving neighbor "second".
        let bind_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        bind_listener.set_nonblocking(true).unwrap();
        let bind_addr = format!("http://{}/", bind_listener.local_addr().unwrap());
        let stop_bind = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bind_srv = stop_bind.clone();
        let bind_worker = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !stop_bind_srv.load(std::sync::atomic::Ordering::Relaxed)
                && Instant::now() < deadline
            {
                match bind_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = [0u8; 4096];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let line = req.lines().next().unwrap_or("");
                        let payload = if line.contains("/instance/api/session/second") {
                            br#"{"data":{"id":"second","title":"Second","location":{"directory":"/repo"},"listWorktreeSlug":"root"}}"#.to_vec()
                        } else {
                            br#"{"data":[]}"#.to_vec()
                        };
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            payload.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.write_all(&payload);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        // 1. Active-session deletion in normal state switches active session to surviving neighbor "second".
        let mut s2 = state_with_sessions(&bind_addr);
        let pid = s2
            .screen
            .launcher()
            .unwrap()
            .project
            .as_ref()
            .unwrap()
            .id
            .clone();
        let backend2 = Backend {
            workspace: pid.clone(),
            session: "first".into(),
            ..Backend::unauthenticated(&bind_addr).unwrap()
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
        let bind_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < bind_deadline {
            rt2.update(|s, tx| {
                let _ = launcher::poll(s, tx);
                let _ = poll(s, tx);
            });
            rt2.frame(1.0 / 60.0);
            if workspace::active_session(&rt2.state) == Some("second") {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            rt2.state
                .screen
                .launcher()
                .is_some_and(|l| l.sessions.iter().all(|r| r.id != "first"))
        );
        assert!(!is_favorite(&rt2.state, "first"));
        assert_eq!(
            workspace::active_session(&rt2.state),
            Some("second"),
            "deleting the active session must switch active_session to the surviving neighbor"
        );

        // 2. While streaming, deleting the active session is disabled (non-active remains enabled),
        //    and if an in-flight delete completes during streaming it detaches and switches to "second".
        let mut s3 = state_with_sessions(&bind_addr);
        let backend3 = Backend {
            workspace: pid,
            session: "first".into(),
            ..Backend::unauthenticated(&bind_addr).unwrap()
        };
        let _ = workspace::bound(&mut s3, &backend3);
        s3.phase = crate::Phase::Streaming;
        let mut rt3 = Runtime::new(
            s3,
            |s, cx| strings::with_locale("en", || crate::view(s, cx)),
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        assert!(
            delete_disabled(&rt3.state, "first"),
            "active streaming session must disable Delete"
        );
        assert!(
            !delete_disabled(&rt3.state, "second"),
            "non-active session remains deletable while another session streams"
        );
        rt3.update(|s, tx| {
            request_delete(s, "first".into(), "First".into(), None, tx);
        });
        assert!(
            !is_open(&rt3.state),
            "request_delete must refuse to open for a streaming active session"
        );
        // Simulate an already in-flight DELETE completing while streaming: must detach and move to "second".
        rt3.update(|s, tx| {
            apply_deleted_session(s, "first", None, tx);
        });
        let stream_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < stream_deadline {
            rt3.update(|s, tx| {
                let _ = launcher::poll(s, tx);
                let _ = poll(s, tx);
            });
            rt3.frame(1.0 / 60.0);
            if workspace::active_session(&rt3.state) == Some("second") {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        stop_bind.store(true, std::sync::atomic::Ordering::Relaxed);
        bind_worker.join().unwrap();
        assert_eq!(
            workspace::active_session(&rt3.state),
            Some("second"),
            "in-flight active-session deletion during streaming must detach and switch to neighbor"
        );
    }
}
