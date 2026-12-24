mod tabs;
use tabs::{activate, close_blocked};
pub use tabs::{
    active_project_title, can_close_active, can_new, can_switch_tabs, close, close_ordinary,
    has_tab_key, hidden_temporary_recent_folders, local_temporary_recent_folder, new_tab,
    open_tab_for_folder, open_tab_for_workspace_or_unbound_folder, remove_closed_recent,
    rename_folder, rename_tab, select, select_index, select_relative, tab_folder, tab_rename_seed,
    workspace_recent_folders,
};
pub(crate) use tabs::{
    active_sidecar_tab_key, close_unlisted_sidecar_tabs, move_tab, open_host_sidecar_tabs,
    open_remote_sidecar_in_tab, open_sidecar_in_tab, open_sidecar_tab, open_tab_for_host_sidecar,
    open_tab_for_remote_sidecar, server_browse_slot,
};

mod background_restore;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod background_restore_tests;
mod background_watches;
pub(crate) use background_watches::take_background_attention;
mod blank_cleanup;
mod cleanup;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod surface_restore_tests;
pub(crate) use cleanup::{remove_cleaned_session, session_cleanup_protected};
mod drafts;
mod elsewhere;
#[cfg(test)]
pub(crate) use elsewhere::fixture_drafts;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use elsewhere::local_project_ids;
pub(crate) use elsewhere::{forget_deleted_in, project_binding};
mod idle_markers;
#[cfg(test)]
pub(crate) use idle_markers::Tracker;
pub(crate) use idle_markers::{
    SessionRowStatus, SessionStatus, active_has_clearable_badges, clear_session_badge,
    forget_deleted_session_markers, icon_session_status, session_badge_state, session_children_ids,
    session_live_ids, session_parent_id, session_pending_input_ids, session_status_version,
    viewed_session,
};
#[cfg(test)]
pub(crate) use idle_markers::{fixture_confirm_session_absent, fixture_session_marker};
mod lifecycle;
mod notification;
mod observation;
mod panel_state;
mod persistence_state;
mod polling;
pub(super) use polling::settle_prompt_receipts_for_finish;
mod session_targets;
#[cfg(test)]
use session_targets::can_open_session_target;
pub(crate) use session_targets::{
    SessionTarget, directory_backend, open_session_target, visit_loaded_session_targets,
};
mod snapshot;
mod snapshot_fallback;
mod snapshot_packing;
mod strip;
mod temporary;
#[cfg(not(target_arch = "wasm32"))]
mod wake_lock;
pub(crate) use temporary::{
    StashedTemporary, TemporaryTabInfo, active_temporary_workspace, clear_temporary_mark,
    close_after_keep, detach_dead_temporary, detach_stopped_temporary, finish_discarded,
    has_temporary_tabs, reconcile_temporary_folders, restore_stashed, stash_for_discard,
    stashed_has_in_memory_state, temporary_tab_info,
};

pub(crate) use blank_cleanup::{
    abort_for_project as auto_cleanup_abort_for_project,
    abort_for_session as auto_cleanup_abort_for_session,
    abort_if_protected as auto_cleanup_abort_if_protected,
    is_deleting_session as auto_cleanup_is_deleting_session, schedule as schedule_blank_cleanup,
};
pub(crate) use catalogue::refresh_in_flight as catalogue_refresh_in_flight;
#[cfg(any(test, target_arch = "wasm32", feature = "test-support"))]
pub(crate) use drafts::bound;
#[cfg(test)]
pub(crate) use drafts::{
    MAX_WINDOW_DEVICE_FILES, adopt_recovered_draft, bound_with_adopt, has_unconfirmed,
    matches_saved_command, session_deleted_hook,
};
pub(crate) use drafts::{
    attachment_draft_admissible, bound_with_adopt_and_checkout, capture,
    check_restored_draft_sessions, confirm_unconfirmed, draft_changed, finish_saved_command,
    note_restored_draft_sessions_present, note_session_deleted, note_unconfirmed,
    pasted_draft_admissible, reconcile_saved_shells, recover_missing_session_draft, release_prompt,
    resume_restored_draft_checks, settle_unconfirmed_pending, sync_no_session_draft,
    window_inline_usage_without_history,
};
pub(crate) use lifecycle::busy;
#[cfg(all(test, not(any(target_arch = "wasm32", mobile))))]
pub(crate) use lifecycle::profile_policy_changed;
pub use lifecycle::{
    active_session, connected, input_ready, opened, prepare_open, resume, retry,
    schedule_catalogue, schedule_catalogue_refresh, unselect_missing, unselect_session,
};
pub(crate) use lifecycle::{
    active_workspace, cancel_saved_server_restore, clear_failed_background_restore,
    contains_project, renew_connection, resume_saved_server, unbind_pictures_for_connection,
};
#[cfg(test)]
pub use lifecycle::{conversation_stream_clients, has_conversation_stream};
#[cfg(test)]
pub(crate) use notification::workspace_notification;
pub(crate) use notification::{
    Activation, NotificationTarget, can_switch_for_notification, check_notification,
    notification_target, observes_notification, open_notification, owns_notification,
    switch_tab_for_child, workspace_notification_for,
};
#[cfg(target_arch = "wasm32")]
pub(crate) use observation::poll_cached_notifications;
#[cfg(all(any(test, feature = "test-support"), not(target_arch = "wasm32")))]
pub use panel_state::file_wrap;
#[cfg(any(test, all(feature = "test-support", not(target_arch = "wasm32"))))]
pub(crate) use panel_state::set_files_tab;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub use panel_state::toggle_file_wrap;
pub use panel_state::{capture_files_mode, panel_width, poll_surface_capture, restore_files_mode};
pub(crate) use panel_state::{
    close_mission_reader, deliver_detached_events, detached_workspace_ids, has_detached_panels,
    has_unopened_detached_panels, mission_confirmation, mission_delete_open, mission_event,
    mission_has_reader, mission_navigation_still_valid, mission_panel, mission_reader,
    mission_supported, missions_composing, reconcile_detached_online, restore_mission_reader_focus,
    retry_stale_mission_follow, right_panel_tab, set_detached_online, set_right_panel_tab,
    stop_unlisted_detached,
};
#[cfg(test)]
pub(crate) use panel_state::{files_tab, mission_observation_project};
pub(crate) use polling::event_workspace_id;
pub use polling::{file_draft_status, poll, poll_file_drafts, status};
pub(crate) use strip::{tab_is_temporary_workspace, tab_strip_projection};
#[cfg(test)]
pub(crate) use tabs::open_tab_for_workspace;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use tabs::sidecar_tab_active;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use wake_lock::has_wake_lock_eligible_work;

use super::{Snapshot, Tab, Workspace, cache::Cache, persistence::Persistence};
use crate::{
    State,
    backend::Backend,
    catalog::{Project, Session},
    platform,
};
use codenomad_client::same_server_path as same_folder;
use rune::{Tx, edit::TextEdit};
use std::collections::HashSet;

pub(super) struct Entry {
    selected_server: Option<super::saved_server::Selection>,
    /// A saved server's SideCar shown in this tab, with that server's connection. Kept for this
    /// run only: the tab saves as a blank tab.
    remote_sidecar: Option<(codenomad_client::sidecars::SideCar, Backend)>,
    remote_sidecar_removed: bool,
    server_restore_cancelled: bool,
    key: String,
    saved: Tab,
    cache: Option<Cache>,
    history_touched: u64,
    last_selected: u64,
    project: Option<Project>,
    sessions: Vec<Session>,
    listed_sessions: HashSet<String>,
    owned_directories: Option<(String, HashSet<(bool, String)>)>,
    creation_uncertain: bool,
    creation_uncertain_linked: Option<String>,
    rebind_after_send: Option<String>,
    next: Option<String>,
    linked: super::linked::Linked,
    consumed_cursors: HashSet<u64>,
    visits: super::Visits,
    catalogue: catalogue::Refresh,
    blank_cleanup: blank_cleanup::Runner,
    idle_markers: idle_markers::Tracker,
    wanted_panels: [Option<[bool; 2]>; 2],
    sidebar_edits: Option<(TextEdit, bool, TextEdit, bool)>,
    binding: Option<Backend>,
    missions: Option<crate::missions::Panel>,
    cleared: HashSet<String>,
    pending_drafts: HashSet<String>,
    restored_drafts: std::collections::BTreeMap<String, drafts::DraftCopy>,
    derived_from: std::collections::BTreeMap<String, drafts::DraftCopy>,
    clear_authority: std::collections::BTreeMap<String, drafts::ClearAuthority>,
    superseded_on_delete: HashSet<String>,
    pending_deleted: std::collections::BTreeSet<String>,
    closing_deferred: bool,
    live_drafts: std::collections::BTreeMap<String, drafts::LiveDraft>,
    unmarked_by_registry: bool,
    background_only: bool,
    background_restore: Option<background_restore::InFlight>,
    background_restore_attempted: Option<u64>,
    restore_open_file: Option<super::SavedOpenFile>,
    restore_preview: bool,
    pending_scroll_y: Option<u32>,
    pending_scroll_due: f64,
}
impl Entry {
    pub(in crate::workspace) fn key_str(&self) -> &str {
        &self.key
    }
    pub(in crate::workspace) fn saved_ref(&self) -> &Tab {
        &self.saved
    }
    pub(in crate::workspace) fn cache_ref(&self) -> Option<&Cache> {
        self.cache.as_ref()
    }
    pub(in crate::workspace) fn last_touched(&self) -> u64 {
        self.history_touched
    }
    pub(in crate::workspace) fn project_root(&self) -> Option<&str> {
        self.project
            .as_ref()
            .map(|project| project.path.as_str())
            .or_else(|| match &self.saved {
                Tab::Workspace(saved) if !saved.folder.is_empty() => Some(saved.folder.as_str()),
                _ => None,
            })
    }
    pub(in crate::workspace) fn binding_ref(&self) -> Option<&Backend> {
        self.binding.as_ref()
    }
    fn current_owned_directories(&self) -> Option<&HashSet<(bool, String)>> {
        let project = self.project.as_ref()?;
        self.owned_directories
            .as_ref()
            .filter(|(id, _)| id == &project.id)
            .map(|(_, dirs)| dirs)
    }
    pub(super) fn invalidate_owned_directories(&mut self) -> bool {
        self.catalogue.invalidate_inventory();
        self.idle_markers.invalidate_owned_dirs();
        self.owned_directories.take().is_some()
    }
    pub(in crate::workspace) fn missions_ref(&self) -> Option<&crate::missions::Panel> {
        self.missions.as_ref()
    }
    pub(in crate::workspace) fn live_drafts_bytes(
        &self,
        seen: &mut std::collections::HashSet<usize>,
    ) -> usize {
        self.live_drafts.values().fold(0usize, |total, draft| {
            total.saturating_add(draft.retained_bytes(seen))
        })
    }
    pub(in crate::workspace) fn inactive_secondary_bytes(
        &self,
        active_outline_ptr: Option<usize>,
    ) -> usize {
        let cache_secondary = self.cache.as_ref().map_or(0, |cache| {
            cache.evictable_secondary_bytes(active_outline_ptr)
        });
        let missions = self
            .missions
            .as_ref()
            .map_or(0, crate::missions::Panel::evictable_inactive_bytes);
        cache_secondary.saturating_add(missions)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProjectScope {
    pub(super) backend_id: Option<String>,
    pub(super) server_id: Option<String>,
    pub(super) folder: String,
}

impl ProjectScope {
    /// From a connection's `(backend, server)` pair and the project's folder.
    pub(crate) fn of(
        (backend_id, server_id): (Option<String>, Option<String>),
        folder: String,
    ) -> Self {
        Self {
            server_id: server_id.filter(|_| backend_id.is_some()),
            backend_id,
            folder,
        }
    }

    pub(super) fn from_workspace(w: &Workspace) -> Self {
        Self {
            backend_id: w.backend_id.clone(),
            server_id: if w.backend_id.is_some() {
                w.server_id.clone()
            } else {
                None
            },
            folder: w.folder.clone(),
        }
    }

    pub(super) fn matches(&self, w: &Workspace) -> bool {
        same_folder(&self.folder, &w.folder)
            && self.backend_id == w.backend_id
            && (self.backend_id.is_none() || self.server_id == w.server_id)
    }

    pub(crate) fn same_scope(&self, other: &Self) -> bool {
        same_folder(&self.folder, &other.folder)
            && self.backend_id == other.backend_id
            && (self.backend_id.is_none() || self.server_id == other.server_id)
    }
}

type SessionDeletion = (ProjectScope, String, codenomad_client::http::ServerSource);

pub struct Ui {
    pub(super) openings: super::opening::Openings,
    mission_lifecycle: Box<crate::missions::Lifecycle>,
    mission_recovery: Box<crate::missions::Recovery>,
    mission_task_seen: Option<crate::missions::task_seen::SeenProjects>,
    entries: Vec<Entry>,
    sidecar_activation: Option<(String, bool)>,
    active: usize,
    selection_clock: u64,
    next_key: u64,
    revision: u64,
    saved_at: u64,
    panel_widths: [Option<u16>; 2],
    file_wrap: Option<bool>,
    clock: f64,
    pub(super) persistence: Box<Persistence>,
    ready: bool,
    touched: bool,
    staged_revision: Option<u64>,
    staged_stashed: Option<(String, String)>,
    closed: Vec<Workspace>,
    closed_restored: Vec<HashSet<String>>,
    closed_derived_from: Vec<std::collections::BTreeMap<String, drafts::DraftCopy>>,
    // Per-closed-tab untouched unconfirmed attempt provenance (session_id -> attempt_id),
    // kept out of Snapshot to preserve the v1 codec while preventing late confirmations from
    // erasing independent closed drafts that happen to have identical text.
    closed_unconfirmed_attempts: Vec<std::collections::BTreeMap<String, String>>,
    closed_pending_deleted: Vec<(ProjectScope, String)>,
    outgoing_prompts: Vec<drafts::OutgoingPrompt>,
    deleted_sessions: (
        codenomad_client::Sender<SessionDeletion>,
        codenomad_client::Receiver<SessionDeletion>,
    ),
    restored_draft_presence_epoch: std::sync::Arc<std::sync::atomic::AtomicU64>,
    restored_draft_seen_present: Vec<(ProjectScope, String, u64)>,
    restored_draft_checked: Vec<(ProjectScope, String, drafts::RestoredProbeOutcome)>,
    restored_draft_in_flight: Vec<(ProjectScope, String, u64)>,
    restored_draft_targets: Vec<drafts::RestoredProbeTarget>,
    restored_draft_checks: (
        codenomad_client::Sender<drafts::RestoredProbeResult>,
        codenomad_client::Receiver<drafts::RestoredProbeResult>,
    ),
    // Bounded in-memory lock registry across tabs (kept out of Snapshot to preserve the v1 client-state-codec schema).
    closed_unconfirmed: Vec<ClosedUnconfirmed>,
    memory_budget: Box<super::memory_budget::Coordinator>,
    background_watches: background_watches::BackgroundWatches,
}
pub(super) const MAX_UNCONFIRMED_LOCKS: usize = super::MAX_DRAFTS;
struct ClosedUnconfirmed {
    backend_id: Option<String>,
    server_id: Option<String>,
    folder: String,
    session_id: String,
    unconfirmed: crate::composer::UnconfirmedPrompt,
}
impl ClosedUnconfirmed {
    fn matches(&self, workspace: &Workspace, session_id: &str) -> bool {
        self.session_id == session_id
            && self.backend_id == workspace.backend_id
            && (self.backend_id.is_none() || self.server_id == workspace.server_id)
    }
    fn matches_project_scope(&self, scope: &ProjectScope) -> bool {
        same_folder(&self.folder, &scope.folder)
            && self.backend_id == scope.backend_id
            && (self.backend_id.is_none() || self.server_id == scope.server_id)
    }
}
impl Ui {
    pub(super) fn remember_closed_unconfirmed(
        &mut self,
        workspace: &Workspace,
        session_id: String,
        unconfirmed: crate::composer::UnconfirmedPrompt,
    ) {
        if let Some(existing) = self
            .closed_unconfirmed
            .iter_mut()
            .find(|item| item.matches(workspace, &session_id))
        {
            existing.folder = workspace.folder.clone();
            if existing.unconfirmed.id() == unconfirmed.id() {
                if existing.unconfirmed.is_edited() && !unconfirmed.is_edited() {
                    existing.unconfirmed = unconfirmed;
                }
            } else {
                existing.unconfirmed = unconfirmed;
            }
            return;
        }
        if self.closed_unconfirmed.len() >= MAX_UNCONFIRMED_LOCKS {
            return;
        }
        self.closed_unconfirmed.push(ClosedUnconfirmed {
            backend_id: workspace.backend_id.clone(),
            server_id: workspace.server_id.clone(),
            folder: workspace.folder.clone(),
            session_id,
            unconfirmed,
        });
    }
    pub(super) fn closed_unconfirmed_entry(
        &self,
        workspace: &Workspace,
        session_id: &str,
    ) -> Option<&crate::composer::UnconfirmedPrompt> {
        self.closed_unconfirmed
            .iter()
            .find(|item| item.matches(workspace, session_id))
            .map(|item| &item.unconfirmed)
    }
    pub(super) fn closed_unconfirmed_id(
        &self,
        workspace: &Workspace,
        session_id: &str,
    ) -> Option<&str> {
        self.closed_unconfirmed_entry(workspace, session_id)
            .map(crate::composer::UnconfirmedPrompt::id)
    }
    pub(super) fn closed_unconfirmed_count(&self) -> usize {
        self.closed_unconfirmed.len()
    }
    pub(super) fn has_closed_unconfirmed_for(
        &self,
        workspace: &Workspace,
        session_id: &str,
    ) -> bool {
        self.closed_unconfirmed
            .iter()
            .any(|item| item.matches(workspace, session_id))
    }
    pub(super) fn forget_closed_unconfirmed(
        &mut self,
        workspace: &Workspace,
        session_id: &str,
        attempt_id: &str,
    ) -> Option<crate::composer::UnconfirmedPrompt> {
        let mut removed = None;
        self.closed_unconfirmed.retain(|item| {
            if item.matches(workspace, session_id) && item.unconfirmed.id() == attempt_id {
                if removed.is_none() {
                    removed = Some(item.unconfirmed.clone());
                }
                false
            } else {
                true
            }
        });
        removed
    }
    pub(super) fn forget_closed_unconfirmed_session(
        &mut self,
        workspace: &Workspace,
        session_id: &str,
    ) {
        self.closed_unconfirmed
            .retain(|item| !item.matches(workspace, session_id));
    }
    pub(super) fn forget_closed_unconfirmed_for_scope(
        &mut self,
        scope: &ProjectScope,
        session_id: &str,
    ) {
        self.closed_unconfirmed.retain(|item| {
            !(item.session_id == session_id
                && item.backend_id == scope.backend_id
                && (item.backend_id.is_none() || item.server_id == scope.server_id))
        });
    }
    pub(super) fn forget_closed_unconfirmed_for_project_scope(&mut self, scope: &ProjectScope) {
        self.closed_unconfirmed
            .retain(|item| !item.matches_project_scope(scope));
    }
    pub(in crate::workspace) fn entries_slice(&self) -> &[Entry] {
        &self.entries
    }
    pub(in crate::workspace) fn active_tab_index(&self) -> usize {
        self.active
    }
    pub(in crate::workspace) fn entry_cache_mut(&mut self, index: usize) -> Option<&mut Cache> {
        self.entries.get_mut(index)?.cache.as_mut()
    }
    pub(in crate::workspace) fn evict_entry_secondary_caches(
        &mut self,
        index: usize,
        active_outline_ptr: Option<usize>,
    ) -> usize {
        let Some(entry) = self.entries.get_mut(index) else {
            return 0;
        };
        let mut freed = entry.cache.as_mut().map_or(0, |cache| {
            super::memory_budget::evict_cache_secondary(cache, active_outline_ptr)
        });
        if let Some(missions) = &mut entry.missions {
            freed = freed.saturating_add(missions.evict_inactive_caches());
        }
        freed
    }
    pub(in crate::workspace) fn evict_active_closed_mission_cache(&mut self) -> usize {
        self.entries
            .get_mut(self.active)
            .and_then(|entry| entry.missions.as_mut())
            .map_or(0, crate::missions::Panel::evict_closed_reader_cache)
    }
    pub(in crate::workspace) fn memory_budget_mut(
        &mut self,
    ) -> &mut super::memory_budget::Coordinator {
        &mut self.memory_budget
    }
    #[cfg(test)]
    pub(in crate::workspace) fn push_fixture_entry(
        &mut self,
        key: &str,
        touched: u64,
        cache: Cache,
        missions: Option<crate::missions::Panel>,
    ) {
        let mut item = entry(key.into(), Tab::Blank);
        item.history_touched = touched;
        item.cache = Some(cache);
        item.missions = missions;
        self.entries.push(item);
    }
    #[cfg(test)]
    pub(in crate::workspace) fn take_entry_cache(&mut self, index: usize) -> Option<Cache> {
        self.entries.get_mut(index)?.cache.take()
    }
    #[cfg(test)]
    pub(in crate::workspace) fn entry_missions_ref(
        &self,
        index: usize,
    ) -> Option<&crate::missions::Panel> {
        self.entries.get(index)?.missions.as_ref()
    }
    #[cfg(test)]
    pub(crate) fn mark_ready(&mut self) {
        self.ready = true;
    }
    #[cfg(test)]
    pub(crate) fn with_cached_git(&mut self, key: &str, f: impl FnOnce(&mut crate::git::Binding)) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.key == key)
            && let Some(cache) = entry.cache.as_mut()
        {
            f(cache.git_mut());
        }
    }
    pub(crate) fn active_key(&self) -> &str {
        &self.entries[self.active].key
    }
    pub(crate) fn active_is_blank(&self) -> bool {
        self.entries
            .get(self.active)
            .is_some_and(|entry| matches!(entry.saved, Tab::Blank))
    }
    pub(crate) fn clear_active_selected_server(&mut self) {
        if let Some(entry) = self.entries.get_mut(self.active) {
            entry.selected_server = None;
        }
    }
    #[cfg(test)]
    pub(crate) fn fixture_push_closed(
        &mut self,
        mut workspace: Workspace,
        hidden_from_recents: bool,
    ) {
        workspace.view.hidden_from_recents = hidden_from_recents;
        self.closed.push(workspace);
        self.closed_restored.push(Default::default());
        self.closed_derived_from.push(Default::default());
        self.closed_unconfirmed_attempts.push(Default::default());
    }
    #[cfg(test)]
    pub(crate) fn fixture_tab_saved(&self, index: usize) -> Option<&Tab> {
        self.entries.get(index).map(|entry| &entry.saved)
    }
    pub(crate) fn has_tab_key(&self, key: &str) -> bool {
        self.entries.iter().any(|entry| entry.key == key)
    }
    pub(crate) fn open_recent_workspaces(&self) -> impl Iterator<Item = (usize, &Workspace)> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let Tab::Workspace(saved) = &entry.saved else {
                    return None;
                };
                let is_primary_host =
                    matches!(saved.backend_id.as_deref(), None | Some("external" | "web"))
                        && entry.selected_server.is_none();
                (is_primary_host
                    && !saved.temporary
                    && !entry.project.as_ref().is_some_and(|p| p.temporary))
                .then_some((index, saved))
            })
    }
    pub(crate) fn open_host_sidecars(&self) -> impl Iterator<Item = (usize, &str)> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| match &entry.saved {
                Tab::SideCar(id) if entry.remote_sidecar.is_none() => Some((index, id.as_str())),
                _ => None,
            })
    }
    #[cfg(test)]
    pub(crate) fn fixture_ready(&mut self) {
        self.ready = true;
    }
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn fixture_store(&mut self, store: crate::platform::storage::Store) {
        self.persistence.store = Some(store);
    }
    #[cfg(test)]
    pub(crate) fn fixture_hydrate(&mut self, saved: Snapshot) {
        self.hydrate(saved);
    }
    #[cfg(test)]
    pub(crate) fn active_index(&self) -> usize {
        self.active
    }
    pub(crate) fn tab_count(&self) -> usize {
        self.entries.len()
    }
    pub fn new() -> Self {
        let mut initial = entry("tab-0".into(), Tab::Blank);
        initial.last_selected = 1;
        Self {
            openings: Default::default(),
            mission_lifecycle: Default::default(),
            mission_recovery: Default::default(),
            mission_task_seen: None,
            entries: vec![initial],
            sidecar_activation: None,
            active: 0,
            selection_clock: 1,
            next_key: 1,
            revision: 0,
            saved_at: 0,
            panel_widths: [None; 2],
            file_wrap: None,
            clock: 0.0,
            persistence: Box::new(Persistence::new()),
            ready: false,
            touched: false,
            staged_revision: None,
            staged_stashed: None,
            closed: Vec::new(),
            closed_restored: Vec::new(),
            closed_derived_from: Vec::new(),
            closed_unconfirmed_attempts: Vec::new(),
            closed_pending_deleted: Vec::new(),
            outgoing_prompts: Vec::new(),
            deleted_sessions: codenomad_client::bounded(256),
            restored_draft_presence_epoch: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(
                0,
            )),
            restored_draft_seen_present: Vec::new(),
            restored_draft_checked: Vec::new(),
            restored_draft_in_flight: Vec::new(),
            restored_draft_targets: Vec::new(),
            restored_draft_checks: codenomad_client::bounded(256),
            closed_unconfirmed: Vec::new(),
            memory_budget: Box::new(super::memory_budget::Coordinator::new()),
            background_watches: background_watches::BackgroundWatches::default(),
        }
    }
    fn changed(&mut self) {
        self.revision = self.revision.saturating_add(1);
        self.saved_at = platform::storage::unix_millis();
        self.touched = true;
        self.persistence.dirty(self.clock);
    }
    pub(crate) fn snapshot(&self) -> Snapshot {
        self.snapshot_with_stashed(None)
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        self.openings.close();
        #[cfg(target_arch = "wasm32")]
        {
            if let Some(store) = &self.persistence.store {
                store.depart();
            }
            platform::storage::cancel_openings(&self.openings);
        }
    }
}

pub(super) fn same_backend(a: &Workspace, b: &Workspace) -> bool {
    a.backend_id == b.backend_id && (a.backend_id.is_none() || a.server_id == b.server_id)
}

fn same_project(a: &Workspace, b: &Workspace) -> bool {
    same_folder(&a.folder, &b.folder) && same_backend(a, b)
}

fn entry(key: String, mut saved: Tab) -> Entry {
    let mut cleared = HashSet::new();
    let mut restored_drafts = std::collections::BTreeMap::new();
    let mut derived_from = std::collections::BTreeMap::new();
    let mut clear_authority = std::collections::BTreeMap::new();
    let mut idle_markers = idle_markers::Tracker::default();
    if let Tab::Workspace(w) = &mut saved {
        idle_markers.hydrate_seen_interrupted(&w.view.seen_interruptions);
        let attachment_drafts = &w.attachment_drafts;
        let attachment_parts = &w.attachment_parts;
        w.drafts.retain(|id, text| {
            if text.is_empty() {
                if !attachment_drafts.contains(id) && !attachment_parts.contains_key(id) {
                    cleared.insert(id.clone());
                    clear_authority.insert(id.clone(), drafts::ClearAuthority::Persisted);
                }
                false
            } else {
                true
            }
        });
        let keys: std::collections::BTreeSet<String> = w
            .drafts
            .keys()
            .chain(w.attachment_drafts.iter())
            .chain(w.attachment_parts.keys())
            .cloned()
            .collect();
        for id in keys {
            if let Some(copy) = drafts::DraftCopy::from_workspace(w, &id) {
                restored_drafts.insert(id.clone(), copy.clone());
                derived_from.insert(id, copy);
            }
        }
    }
    Entry {
        selected_server: None,
        remote_sidecar: None,
        remote_sidecar_removed: false,
        server_restore_cancelled: false,
        key,
        saved,
        cache: None,
        history_touched: 0,
        last_selected: 0,
        project: None,
        sessions: Vec::new(),
        listed_sessions: HashSet::new(),
        owned_directories: None,
        creation_uncertain: false,
        creation_uncertain_linked: None,
        rebind_after_send: None,
        next: None,
        linked: Default::default(),
        consumed_cursors: HashSet::new(),
        visits: Default::default(),
        catalogue: Default::default(),
        blank_cleanup: Default::default(),
        idle_markers,
        wanted_panels: [None; 2],
        sidebar_edits: None,
        binding: None,
        missions: None,
        cleared,
        pending_drafts: HashSet::new(),
        restored_drafts,
        derived_from,
        clear_authority,
        superseded_on_delete: HashSet::new(),
        pending_deleted: std::collections::BTreeSet::new(),
        closing_deferred: false,
        live_drafts: Default::default(),
        unmarked_by_registry: false,
        background_only: false,
        background_restore: None,
        background_restore_attempted: None,
        restore_open_file: None,
        restore_preview: false,
        pending_scroll_y: None,
        pending_scroll_due: 0.0,
    }
}

#[cfg(test)]
mod authentication_tests;
mod catalogue;
mod history_budget;
#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
pub(crate) use history_budget::evict_for_probe;
#[cfg(test)]
mod tests;
