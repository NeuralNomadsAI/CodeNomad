//! Session row actions: favorites, rename modal, archive/restore, and confirmed delete.
mod actions;
mod deletion;
mod dialogs;
mod filters;
mod poll;
#[cfg(test)]
mod tests;

pub(crate) use actions::{
    archive_disabled, delete_disabled, favorite_disabled, is_archived, open_rename,
    rename_disabled, request_bulk_delete, request_delete, toggle_archive, toggle_favorite,
};
pub(crate) use dialogs::{handle_key, overlay};
pub(crate) use filters::{
    archive_changed, archive_filter, archive_filter_open, clear_selection, close_archive_filter,
    close_filter_bar, close_sort, close_worktree_filter, compare_locale, favorites_only,
    include_main_sessions, include_subsessions, is_selected, reset_filter_bar, set_archive_filter,
    set_sort_by, set_worktree_filter, show_hidden_matches, sort_by, sort_open,
    toggle_archive_filter_open, toggle_expanded, toggle_favorites_only,
    toggle_include_main_sessions, toggle_include_subsessions, toggle_select_all,
    toggle_selected_many, toggle_sort_open, toggle_worktree_filter_open, worktree_filter,
    worktree_filter_open,
};
pub(crate) use poll::poll;

#[cfg(test)]
pub(crate) fn auto_page_in_flight(s: &State) -> bool {
    s.session_actions.auto_page.is_some()
}

use crate::{
    State,
    backend::Backend,
    catalog::{Project, Sessions},
};
use codenomad_client::{
    Receiver, Sender,
    session_actions::{FavoritesReadError, SessionFavoritesSnapshot},
};
use rune::{Tx, edit::TextEdit};
use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    rc::Rc,
    time::Duration,
};

const MAX_AUTO_PAGES: usize = 128;
const MAX_AUTO_BYTES: usize = 16 * 1024 * 1024;
pub(super) const FAVORITES_MAX_RETRY_ATTEMPTS: u8 = 4;
const FAVORITES_RETRY_BASE_SECS: u64 = 2;
const FAVORITES_RETRY_MAX_SECS: u64 = 30;

pub(super) fn favorites_retry_delay(attempt: u8) -> Duration {
    let secs = FAVORITES_RETRY_BASE_SECS
        .saturating_mul(1u64 << attempt.min(4))
        .min(FAVORITES_RETRY_MAX_SECS);
    Duration::from_secs(secs)
}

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
    /// The server and folder it was opened on, to know another one. Nothing is sent from them.
    server: Backend,
    folder: String,
    session_id: String,
    label: String,
    input: TextEdit,
    submitting: bool,
    /// The last confirmation went nowhere.
    failed: bool,
    /// The request out, with the connection it left on.
    flight: Option<(Backend, Receiver<Result<String, bool>>)>,
    return_focus: Option<String>,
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
    Created,
    Name,
    Worktree,
}

impl SessionSort {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Activity => "activity",
            Self::Created => "created",
            Self::Name => "name",
            Self::Worktree => "worktree",
        }
    }

    pub(crate) fn from_str(value: &str) -> Self {
        match value {
            "created" => Self::Created,
            "name" => Self::Name,
            "worktree" => Self::Worktree,
            _ => Self::Activity,
        }
    }
}

impl Default for SessionSort {
    fn default() -> Self {
        Self::Activity
    }
}

struct FilterBarState {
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
    server: Backend,
    folder: String,
    session_ids: Vec<String>,
    is_bulk: bool,
    label: String,
    favorite_warning: bool,
    /// The last confirmation went nowhere.
    failed: bool,
    return_focus: Option<String>,
}

#[derive(PartialEq, Eq)]
struct ExpandAttemptKey {
    target_id: String,
    sessions_revision: u64,
    sessions_len: usize,
    linked_len: usize,
    children_version: u64,
}

#[derive(Default)]
struct BranchActivity {
    revision: Option<(u64, u64, u64, (u64, u64, u64, u64, u64))>,
    seen: HashMap<String, crate::workspace::SessionRowStatus>,
}

struct ActivePath {
    session: String,
    provisional_root: Option<String>,
}

#[derive(Default)]
struct SavedExpansion {
    expanded: HashSet<String>,
    active_path: Option<ActivePath>,
    activity: BranchActivity,
}

enum DeleteOutcome {
    Deleted,
    Failed,
    Unauthorized,
    /// Neither the server nor OpenCode could be asked what became of it.
    Unknown,
}

/// An archive or restore OpenCode has not answered yet.
struct ArchiveWrite {
    id: String,
    archived: bool,
    backend: Backend,
    /// The list as it stood with this row in it.
    visible: Vec<String>,
    reply: Receiver<Result<(), bool>>,
}

#[derive(Default)]
pub(crate) struct Host {
    scope_key: Option<(String, String, u64)>,
    favorites: HashSet<String>,
    favorites_version: u64,
    favorites_ready: bool,
    favorites_attempted: bool,
    favorites_refresh_needed: bool,
    favorites_retry_after: Option<codenomad_client::runtime::Instant>,
    favorites_retry_attempts: u8,
    favorites_source: Option<String>,
    favorites_revision: u64,
    favorites_retired_sources: HashSet<String>,
    favorites_read: Option<(
        Backend,
        Receiver<Result<SessionFavoritesSnapshot, FavoritesReadError>>,
    )>,
    favorites_pending: HashSet<String>,
    favorite_writes: Vec<(
        String,
        Backend,
        Receiver<Result<SessionFavoritesSnapshot, bool>>,
    )>,
    archiving: HashSet<String>,
    archive_writes: Vec<ArchiveWrite>,
    /// Cancellations of a quota wait not answered yet: one arrives only when it failed.
    quota_cancels: Vec<Receiver<()>>,
    deletions: Vec<deletion::Deletion>,
    /// Bulk deletions confirmed so far, and what failed in those still under way.
    batches: u64,
    batch_failures: HashMap<u64, usize>,
    delete_refresh_pending: bool,
    /// The shown conversation OpenCode says was deleted, until `poll` leaves it.
    deleted_elsewhere: Option<String>,
    rename: Option<Box<RenameDialog>>,
    delete_confirm: Option<Box<DeleteDialog>>,
    focused_row: Option<String>,
    expanded: HashSet<String>,
    expanded_version: u64,
    /// Each other project's expanded rows and the active session it last opened the path of,
    /// kept while another project's list shows.
    expanded_by_project: HashMap<(String, String), SavedExpansion>,
    activity: BranchActivity,
    filters: FilterBarState,
    collation: std::cell::OnceCell<Option<crate::platform::collation::Collation>>,
    pub(in crate::shell) projection_cache:
        std::cell::RefCell<Option<crate::shell::sidebar::ProjectionCache>>,
    selected_sessions: HashSet<String>,
    pub(super) selection_sweep: rune_theme_codenomad::toggle_sweep::Sweep<String>,
    pub(super) badge_sweep: rune_theme_codenomad::toggle_sweep::Sweep<String>,
    active_path: Option<ActivePath>,
    last_expand_attempt: Option<ExpandAttemptKey>,
    auto_page: Option<AutoPageFlight>,
    auto_page_epoch: u64,
    auto_page_seen_cursors: HashSet<u64>,
    auto_page_count: usize,
    auto_page_halted: bool,
    pub(in crate::shell) viewport: (f32, f32),
}

impl Host {
    /// The requested deletions, for the caches of lists that leave them out.
    pub(crate) fn deleting_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.deletions.iter().map(|d| d.id.clone()).collect();
        ids.sort_unstable();
        ids
    }

    pub(crate) fn note_deleted_elsewhere(&mut self, session_id: &str) {
        self.deleted_elsewhere = Some(session_id.to_owned());
    }

    fn reset_scope(&mut self, next: Option<(String, String, u64)>) {
        // Switching projects keeps each one's expanded rows, as the web app does, and the active
        // session whose path it already opened, so a row the user folded since stays folded.
        if let Some((backend, project, _)) = self.scope_key.take() {
            let expanded = std::mem::take(&mut self.expanded);
            let active_path = self.active_path.take();
            let activity = std::mem::take(&mut self.activity);
            if !expanded.is_empty() || active_path.is_some() {
                self.expanded_by_project.insert(
                    (backend, project),
                    SavedExpansion {
                        expanded,
                        active_path,
                        activity,
                    },
                );
            }
        }
        let restored = next
            .as_ref()
            .and_then(|(backend, project, _)| {
                self.expanded_by_project
                    .remove(&(backend.clone(), project.clone()))
            })
            .unwrap_or_default();
        self.scope_key = next;
        self.favorites.clear();
        self.favorites_version = self.favorites_version.wrapping_add(1);
        self.favorites_ready = false;
        self.favorites_attempted = false;
        self.favorites_refresh_needed = false;
        self.favorites_retry_after = None;
        self.favorites_retry_attempts = 0;
        self.favorites_source = None;
        self.favorites_revision = 0;
        self.favorites_retired_sources.clear();
        self.favorites_read = None;
        self.favorites_pending.clear();
        self.favorite_writes.clear();
        self.archiving.clear();
        self.archive_writes.clear();
        // Deletions under way outlive the scope, each with the project it belongs to.
        self.delete_refresh_pending = false;
        self.expanded = restored.expanded;
        self.activity = restored.activity;
        self.activity.revision = None;
        self.expanded_version = self.expanded_version.wrapping_add(1);
        self.filters = FilterBarState::default();
        self.projection_cache.borrow_mut().take();
        self.selected_sessions.clear();
        self.selection_sweep = Default::default();
        self.badge_sweep = Default::default();
        self.active_path = restored.active_path;
        self.last_expand_attempt = None;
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
        let records_changed = self.favorites != snap.records;
        let changed = records_changed || !self.favorites_ready;
        self.favorites = snap.records;
        if records_changed {
            self.favorites_version = self.favorites_version.wrapping_add(1);
        }
        self.favorites_ready = true;
        changed
    }

    pub(super) fn request_favorites_refresh(&mut self) {
        self.favorites_refresh_needed = true;
        self.favorites_retry_after = None;
        self.favorites_retry_attempts = 0;
    }

    pub(super) fn reset_favorites_retry(&mut self) {
        self.favorites_retry_after = None;
        self.favorites_retry_attempts = 0;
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

/// The server announces the outcome; a request that fails says so and leaves the notice to press again.
pub(in crate::shell) fn cancel_quota_wait(s: &mut State, session_id: &str) {
    let Some((backend, ..)) = active_scope(s) else {
        return;
    };
    let (failed, reply) = codenomad_client::bounded(1);
    let (session_id, wake) = (session_id.to_owned(), s.wake.clone());
    crate::platform::spawn(async move {
        if backend.cancel_quota_wait(&session_id).await.is_err() {
            let _ = failed.send(()).await;
        }
        wake();
    });
    s.session_actions.quota_cancels.push(reply);
}

fn scope_key(backend: &Backend, project: &Project, generation: u64) -> (String, String, u64) {
    (backend.base.clone(), project.id.clone(), generation)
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

pub(in crate::shell) fn favorites_version(s: &State) -> u64 {
    s.session_actions.favorites_version
}

impl Host {
    pub(crate) fn favorite_ids(&self) -> HashSet<String> {
        self.favorites.clone()
    }

    pub(crate) fn worktree_filter(&self) -> &str {
        &self.filters.worktree_directory
    }

    pub(crate) fn archive_constraint(&self) -> Option<bool> {
        self.filters.archive_filter.constraint()
    }

    pub(crate) const fn prune_filtered_selection_fn(&self) -> fn(&mut State) -> bool {
        filters::prune_filtered_selection
    }
}

pub(crate) fn is_expanded(s: &State, session_id: &str) -> bool {
    s.session_actions.expanded.contains(session_id)
}

pub(in crate::shell) fn expanded_version(s: &State) -> u64 {
    s.session_actions.expanded_version
}

pub(crate) fn is_auto_paging(s: &State) -> bool {
    s.session_actions.auto_page.is_some()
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

#[cfg(test)]
pub(crate) fn seed_favorites_for_test(s: &mut State, ids: &[&str]) {
    s.session_actions.favorites = ids.iter().map(|id| (*id).to_owned()).collect();
    s.session_actions.favorites_version = s.session_actions.favorites_version.wrapping_add(1);
    s.session_actions.favorites_ready = true;
}

#[cfg(test)]
pub(crate) fn fixture_favorites(s: &mut State, ids: &[&str]) {
    if let Some((backend, project, generation)) = active_scope(s) {
        s.session_actions.scope_key = Some(scope_key(&backend, &project, generation));
    }
    s.session_actions.favorites = ids.iter().map(|id| (*id).to_owned()).collect();
    s.session_actions.favorites_version = s.session_actions.favorites_version.wrapping_add(1);
    s.session_actions.favorites_ready = true;
    s.session_actions.favorites_attempted = true;
    s.session_actions.favorites_source = Some("fixture".into());
    s.session_actions.favorites_revision = 1;
}
