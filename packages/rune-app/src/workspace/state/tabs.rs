mod activation;
mod close;
mod closed_archive;
mod lookup;
mod navigation;
mod recents;
mod sidecar;

pub(super) use activation::{activate, stash};
#[cfg(test)]
pub(super) use close::close_with_uuid;
pub use close::{close, close_ordinary};
pub(super) use close::{close_blocked, detach_local_without_release, selection_after_removal};
pub(super) use closed_archive::{
    archive_or_purge_closed_workspace, normalize_closed_parallel_vecs,
    propagate_closed_locks_to_entries, purge_closed_scope,
};
#[cfg(test)]
pub use lookup::open_tab_for_workspace;
pub(super) use lookup::path_basename;
pub use lookup::{
    active_project_title, has_tab_key, open_tab_for_folder,
    open_tab_for_workspace_or_unbound_folder, tab_folder, tab_rename_seed,
};
pub(super) use navigation::{append_tab_on_server, select_destination};
pub use navigation::{
    can_close_active, can_new, can_switch_tabs, new_tab, select, select_index, select_relative,
};
pub(crate) use navigation::{move_tab, server_browse_slot};
pub use recents::{
    hidden_temporary_recent_folders, local_temporary_recent_folder, remove_closed_recent,
    rename_folder, rename_tab, workspace_recent_folders,
};
pub(super) use sidecar::poll_sidecar_activation;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use sidecar::sidecar_tab_active;
pub(crate) use sidecar::{
    active_sidecar_tab_key, close_unlisted_sidecar_tabs, open_host_sidecar_tabs,
    open_remote_sidecar_in_tab, open_sidecar_in_tab, open_sidecar_tab, open_tab_for_host_sidecar,
    open_tab_for_remote_sidecar,
};
