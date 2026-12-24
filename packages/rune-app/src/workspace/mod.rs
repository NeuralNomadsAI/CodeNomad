use std::collections::{BTreeMap, BTreeSet};
mod cache;
mod hooks;
pub(crate) use hooks::{ShellHooks, ShellTabState};
pub(crate) mod linked;
pub(crate) mod memory_budget;
#[cfg(test)]
mod memory_budget_scaling_tests;
#[cfg(test)]
mod memory_budget_tests;
#[cfg(test)]
mod memory_budget_trim_tests;
pub(crate) use crate::platform::opening;
pub(crate) mod outlines;
pub(crate) use crate::panel_layout::{self, MAX_PANEL_WIDTH, PANEL_WIDTH_KEYS};
mod persistence;
mod save_snapshot;
pub(crate) mod saved_server;
pub(crate) use saved_server::{device_tab_key, now_epoch_ms, same_remote_server};
mod snapshot_budget;
mod snapshot_decode;
mod snapshot_encode;
mod snapshot_validation;
mod state;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
mod tauri_import;
pub(crate) mod visits;
#[cfg(test)]
pub(crate) use cache::Cache;
#[cfg(test)]
pub(crate) use memory_budget::enforce as enforce_memory_budget;
pub(crate) use memory_budget::enforce_for_poll as enforce_memory_budget_for_poll;
pub(crate) use memory_budget::{on_memory_warning, on_rest};
pub(crate) use persistence::finish;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use persistence::release_window_store;
#[cfg(test)]
pub(crate) use state::Tracker;
pub(crate) use state::active_workspace;
#[cfg(any(test, target_arch = "wasm32", feature = "test-support"))]
pub(crate) use state::bound;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use state::bound_with_adopt;
pub(crate) use state::busy;
pub(crate) use state::contains_project;
#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
pub(crate) use state::evict_for_probe;
#[cfg(all(any(test, feature = "test-support"), not(target_arch = "wasm32")))]
pub(crate) use state::file_wrap;
#[cfg(test)]
pub(crate) use state::fixture_drafts;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use state::has_wake_lock_eligible_work;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use state::local_project_ids;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use state::mission_event;
#[cfg(target_arch = "wasm32")]
pub(crate) use state::poll_cached_notifications;
#[cfg(all(test, not(any(target_arch = "wasm32", mobile))))]
pub(crate) use state::profile_policy_changed;
#[cfg(any(test, all(feature = "test-support", not(target_arch = "wasm32"))))]
pub(crate) use state::set_files_tab;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use state::sidecar_tab_active;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use state::toggle_file_wrap;
pub(crate) use state::{
    Activation, NotificationTarget, ProjectScope, SessionRowStatus, SessionStatus, SessionTarget,
    StashedTemporary, TemporaryTabInfo, Ui, active_has_clearable_badges, active_project_title,
    active_session, active_sidecar_tab_key, active_temporary_workspace,
    attachment_draft_admissible, auto_cleanup_abort_for_project, auto_cleanup_abort_for_session,
    auto_cleanup_abort_if_protected, auto_cleanup_is_deleting_session,
    bound_with_adopt_and_checkout, can_close_active, can_new, can_switch_for_notification,
    can_switch_tabs, cancel_saved_server_restore, capture, capture_files_mode,
    catalogue_refresh_in_flight, check_notification, check_restored_draft_sessions,
    clear_failed_background_restore, clear_session_badge, clear_temporary_mark, close,
    close_after_keep, close_mission_reader, close_ordinary, close_unlisted_sidecar_tabs, connected,
    deliver_detached_events, detach_dead_temporary, detach_stopped_temporary,
    detached_workspace_ids, directory_backend, draft_changed, event_workspace_id,
    file_draft_status, finish_discarded, forget_deleted_in, forget_deleted_session_markers,
    has_detached_panels, has_tab_key, has_temporary_tabs, has_unopened_detached_panels,
    hidden_temporary_recent_folders, icon_session_status, input_ready,
    local_temporary_recent_folder, mission_confirmation, mission_delete_open, mission_has_reader,
    mission_navigation_still_valid, mission_panel, mission_reader, mission_supported,
    missions_composing, move_tab, new_tab, note_restored_draft_sessions_present,
    notification_target, observes_notification, open_host_sidecar_tabs, open_notification,
    open_remote_sidecar_in_tab, open_session_target, open_sidecar_in_tab, open_sidecar_tab,
    open_tab_for_folder, open_tab_for_host_sidecar, open_tab_for_remote_sidecar,
    open_tab_for_workspace_or_unbound_folder, opened, owns_notification, panel_width, poll,
    poll_file_drafts, poll_surface_capture, prepare_open, project_binding,
    reconcile_detached_online, reconcile_temporary_folders, recover_missing_session_draft,
    remove_cleaned_session, remove_closed_recent, rename_folder, rename_tab, renew_connection,
    restore_files_mode, restore_mission_reader_focus, restore_stashed, resume,
    resume_restored_draft_checks, resume_saved_server, retry, retry_stale_mission_follow,
    right_panel_tab, schedule_blank_cleanup, schedule_catalogue, schedule_catalogue_refresh,
    select, select_index, select_relative, server_browse_slot, session_badge_state,
    session_children_ids, session_cleanup_protected, session_live_ids, session_pending_input_ids,
    session_status_version, set_detached_online, set_right_panel_tab, settle_unconfirmed_pending,
    stash_for_discard, stashed_has_in_memory_state, status, stop_unlisted_detached,
    sync_no_session_draft, tab_folder, tab_is_temporary_workspace, tab_rename_seed,
    tab_strip_projection, take_background_attention, temporary_tab_info,
    unbind_pictures_for_connection, unselect_missing, unselect_session, viewed_session,
    visit_loaded_session_targets, workspace_notification_for, workspace_recent_folders,
};
#[cfg(test)]
pub(crate) use state::{
    MAX_WINDOW_DEVICE_FILES, conversation_stream_clients, files_tab, has_unconfirmed,
    open_tab_for_workspace, workspace_notification,
};
#[cfg(test)]
pub(crate) use state::{fixture_confirm_session_absent, fixture_session_marker};
pub(crate) use visits::Visits;

pub(crate) fn can_change_session(s: &crate::State) -> bool {
    s.workspace
        .as_ref()
        .is_none_or(|ui| ui.can_change_session(s))
}

pub(crate) fn session_loaded(s: &crate::State) -> bool {
    s.files.is_some()
        || s.agent.is_some()
        || s.commands.is_some()
        || s.incoming.is_some()
        || s.composer.pending()
        || s.status_permissions.writing()
}

/// Pure guard deciding whether a failed active session may be rebound in place.
pub(crate) fn can_rebind_from(
    is_launcher: bool,
    phase: crate::Phase,
    composer_pending: bool,
    permissions_writing: bool,
    active_matches: bool,
) -> bool {
    !is_launcher
        && phase == crate::Phase::Failed
        && !composer_pending
        && !permissions_writing
        && active_matches
}

pub(crate) fn can_rebind_session(s: &crate::State, id: &str) -> bool {
    can_rebind_from(
        s.screen.is_launcher(),
        s.phase,
        s.composer.pending(),
        s.status_permissions.writing(),
        active_session(s) == Some(id),
    )
}

pub(crate) fn preview_hooks() -> crate::preview::WorkspaceHooks {
    crate::preview::WorkspaceHooks {
        #[cfg(any(
            test,
            target_arch = "wasm32",
            target_os = "windows",
            target_os = "macos",
            target_os = "linux"
        ))]
        draft_changed,
        select_tab: select,
        close_tab: close,
    }
}

#[cfg(all(any(test, feature = "test-support"), not(target_arch = "wasm32")))]
pub(crate) fn attach_files_to_shell_fixture(s: &mut crate::State, ui: crate::files::Ui) {
    let backend = ui.fixture_backend();
    let project = crate::catalog::Project {
        id: backend.workspace.clone(),
        path: ui.tree.directory().into(),
        temporary: false,
    };
    s.screen.launcher_mut().unwrap().project = Some(project.clone());
    s.workspace = Some(Ui::new());
    opened(s, &project);
    bound(s, &backend);
    set_files_tab(s, true);
    s.shell.wanted = [Some([false, ui.panel]); 2];
    s.files = Some(ui);
    crate::git::connected(s, &backend);
}

use crate::composer::draft_storage::SavedParts;
use save_snapshot::encode_for_save;
#[cfg(test)]
use serde_json::{Value, json};
pub use snapshot_decode::decode;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use snapshot_decode::integer;
pub use snapshot_encode::encode;
use snapshot_encode::snapshot_bytes;
pub(crate) use snapshot_validation::{
    NO_SESSION_DRAFT_ID, RECOVERED_DRAFT_PREFIX, is_local_draft_id, is_recovered_draft_id,
    is_uuid_recovered_draft_id,
};
use snapshot_validation::{
    draft_id, drop_excess_project_names, normalize_project_name, project_name_drop_order,
    snapshot_string_units, valid_expansion_id, validate,
};
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use snapshot_validation::{id_character, safe_key};

pub(crate) use crate::composer::draft_storage::MAX_DRAFTS;
pub(crate) use crate::platform::storage::{FILE_WRAP_KEY, MAX_BYTES};
const MAX_SAFE: u64 = 9_007_199_254_740_991;
const MAX_TABS: usize = 32;
pub(crate) const MAX_TABS_LIMIT: usize = MAX_TABS;
const MAX_RECENT_ARCHIVES: usize = 16;
const MAX_SAVED_ARCHIVES: usize = MAX_DRAFTS + MAX_RECENT_ARCHIVES;
const MAX_DRAFT: usize = 32 * 1024;
const MAX_STRINGS: usize = 96 * 1024;
pub(super) const MAX_PROJECT_NAME: usize = 4096;
pub(crate) const MAX_SEEN_INTERRUPTIONS: usize = 512;
pub(crate) const MAX_SESSION_TREE_DEPTH: usize = 10;
const MAX_EXPANDED_SESSIONS: usize = 256;

/// Keep the newest `MAX_SEEN_INTERRUPTIONS` entries by `(boundary, id)` so clearing many
/// interruptions never causes workspace persistence to fail with `Error::Limit`.
pub(crate) fn trim_seen_interruptions(map: &mut BTreeMap<String, u64>) {
    while map.len() > MAX_SEEN_INTERRUPTIONS {
        let Some(oldest_key) = map
            .iter()
            .min_by(|(id_a, b_a), (id_b, b_b)| b_a.cmp(b_b).then_with(|| id_a.cmp(id_b)))
            .map(|(id, _)| id.clone())
        else {
            break;
        };
        map.remove(&oldest_key);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub revision: u64,
    pub saved_at: u64,
    pub panel_widths: [Option<u16>; 2],
    pub file_wrap: Option<bool>,
    pub tabs: Vec<Tab>,
    pub active: Option<usize>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Snapshot {
    fn draft_attachment_parts(&self) -> impl Iterator<Item = &SavedParts> {
        // Keep the selected tab first if a snapshot reaches the aggregate budget.
        self.active
            .into_iter()
            .chain((0..self.tabs.len()).filter(|index| Some(*index) != self.active))
            .filter_map(|index| match self.tabs.get(index)? {
                Tab::Workspace(workspace) => Some(workspace.attachment_parts.values()),
                Tab::Blank | Tab::SideCar(_) => None,
            })
            .flatten()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl crate::platform::storage::DraftSnapshot for Snapshot {
    fn decode_saved(bytes: &[u8]) -> crate::history::Result<Self> {
        decode(bytes).map_err(|_| "invalid saved workspace".into())
    }

    fn draft_blob_payloads(&self) -> BTreeMap<String, std::sync::Arc<[u8]>> {
        self.draft_attachment_parts()
            .flat_map(SavedParts::blobs)
            .filter_map(|blob| Some((blob.digest.clone(), blob.bytes.as_ref()?.clone())))
            .collect()
    }

    fn draft_blob_digests(&self) -> BTreeSet<String> {
        self.draft_attachment_parts()
            .flat_map(SavedParts::blobs)
            .map(|blob| blob.digest.clone())
            .collect()
    }

    fn admitted_draft_blobs(
        &self,
        mut read: impl FnMut(&str, usize) -> Option<std::sync::Arc<[u8]>>,
    ) -> BTreeMap<String, std::sync::Arc<[u8]>> {
        let mut payloads = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut remaining = crate::composer::draft_storage::MAX_DEVICE_BYTES;
        for blob in self.draft_attachment_parts().flat_map(SavedParts::blobs) {
            if payloads.len() == crate::composer::draft_storage::MAX_DEVICE_FILES {
                break;
            }
            if seen.insert(blob.digest.as_str())
                && let Some(bytes) = read(
                    &blob.digest,
                    remaining.min(crate::platform::storage::MAX_DRAFT_BLOB_FILE),
                )
            {
                remaining -= bytes.len();
                payloads.insert(blob.digest.clone(), bytes);
            }
        }
        payloads
    }

    fn attach_draft_blob_bytes(&mut self, payloads: &BTreeMap<String, std::sync::Arc<[u8]>>) {
        for workspace in self.tabs.iter_mut().filter_map(|tab| match tab {
            Tab::Workspace(workspace) => Some(workspace),
            Tab::Blank | Tab::SideCar(_) => None,
        }) {
            for parts in workspace.attachment_parts.values_mut() {
                parts.set_blob_bytes(|digest| payloads.get(digest).cloned());
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tab {
    Blank,
    SideCar(String),
    Workspace(Workspace),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    pub backend_id: Option<String>,
    pub server_id: Option<String>,
    pub folder: String,
    pub project_name: Option<String>,
    pub temporary: bool,
    pub occurrence: u64,
    pub workspace_id: Option<String>,
    pub active_session_id: Option<String>,
    pub drafts: BTreeMap<String, String>,
    pub(crate) attachment_drafts: BTreeSet<String>,
    pub(crate) attachment_parts: BTreeMap<String, SavedParts>,
    pub(crate) view: ViewState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SavedOpenFile {
    pub(crate) directory: String,
    pub(crate) path: String,
    pub(crate) source: bool,
    pub(crate) session_preview: bool,
    pub(crate) scroll_y: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ViewState {
    pub(crate) restore_parent_session: Option<String>,
    right_panel: RightPanelTab,
    files_mode: Option<&'static str>,
    selected_mission: Option<String>,
    pub(crate) preview_open: bool,
    pub(crate) open_file: Option<SavedOpenFile>,
    pub(crate) seen_interruptions: BTreeMap<String, u64>,
    pub(crate) expanded_session_ids: BTreeSet<String>,
    pending_prompts: BTreeMap<String, SavedPrompt>,
    pending_commands: BTreeMap<String, SavedCommand>,
    shell_drafts: BTreeSet<String>,
    archived_for_prompt_receipts: bool,
    hidden_from_recents: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SavedPrompt {
    id: String,
    draft_fingerprint: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SavedCommand {
    pub(crate) session: String,
    pub(crate) fingerprint: String,
    draft_fingerprint: Option<String>,
    shell: bool,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            restore_parent_session: None,
            right_panel: RightPanelTab::Files,
            files_mode: Some("workspace"),
            selected_mission: None,
            preview_open: false,
            open_file: None,
            seen_interruptions: BTreeMap::new(),
            expanded_session_ids: BTreeSet::new(),
            pending_prompts: BTreeMap::new(),
            pending_commands: BTreeMap::new(),
            shell_drafts: BTreeSet::new(),
            archived_for_prompt_receipts: false,
            hidden_from_recents: false,
        }
    }
}

impl ViewState {
    fn has_panel_view_state(&self) -> bool {
        self.right_panel != RightPanelTab::Files
            || self.files_mode != Some("workspace")
            || self.selected_mission.is_some()
            || self.preview_open
            || self.open_file.is_some()
    }
}

impl Workspace {
    fn persist_closed_drafts(&self) -> bool {
        self.view.has_pending_inputs()
            || self.view.archived_for_prompt_receipts && self.has_saved_draft()
    }

    fn has_saved_draft(&self) -> bool {
        self.drafts.values().any(|text| !text.is_empty()) || !self.attachment_drafts.is_empty()
    }
}

impl ViewState {
    fn has_pending_inputs(&self) -> bool {
        !self.pending_prompts.is_empty() || !self.pending_commands.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RightPanelTab {
    Status,
    Files,
    Missions,
}

impl Default for RightPanelTab {
    fn default() -> Self {
        Self::Files
    }
}

impl RightPanelTab {
    fn key(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Files => "files",
            Self::Missions => "missions",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Malformed,
    Unsupported,
    Limit,
}

#[cfg(test)]
mod tests;
