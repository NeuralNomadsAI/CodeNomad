use crate::State;

pub(crate) fn recent_folders(s: &State) -> Vec<(String, Option<u64>, Option<String>)> {
    s.settings.shared.borrow().recent_folders()
}

pub(crate) fn last_clone_parent(s: &State) -> Option<String> {
    s.settings.shared.borrow().last_clone_parent()
}

pub(crate) fn set_last_clone_parent(s: &mut State, folder_path: &str) {
    s.settings
        .shared
        .borrow_mut()
        .set_last_clone_parent(folder_path);
}

pub(crate) fn decode_recent_folders(
    rows: Vec<serde_json::Value>,
) -> Vec<(String, Option<u64>, Option<String>)> {
    rows.iter()
        .filter_map(|row| {
            let path = row["path"].as_str()?;
            if path.trim().is_empty() {
                return None;
            }
            let name = row["projectName"]
                .as_str()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned);
            Some((path.to_owned(), row["lastAccessed"].as_u64(), name))
        })
        .collect()
}

pub(crate) fn recent_folders_raw(s: &State) -> Option<Vec<serde_json::Value>> {
    s.settings.shared.borrow().recent_folders_raw()
}

pub(crate) fn update_recent_folders_optimistic(s: &mut State, value: &serde_json::Value) {
    s.settings
        .shared
        .borrow_mut()
        .update_recent_folders_optimistic(value);
}

pub(crate) fn apply_recent_folders_snapshot(s: &mut State, value: &serde_json::Value) {
    s.settings
        .shared
        .borrow_mut()
        .apply_recent_folders_snapshot(value);
}

pub(crate) fn sidecar_recents(s: &State) -> Vec<(String, u64)> {
    s.settings.shared.borrow().sidecar_recents()
}

pub(crate) fn sidecar_recents_raw(s: &State) -> Option<serde_json::Map<String, serde_json::Value>> {
    s.settings.shared.borrow().sidecar_recents_raw()
}

pub(crate) fn update_sidecar_recents_optimistic(s: &mut State, patch: &serde_json::Value) {
    s.settings
        .shared
        .borrow_mut()
        .update_sidecar_recents_optimistic(patch);
}

pub(crate) fn apply_sidecar_recents_snapshot(s: &mut State, value: &serde_json::Value) {
    s.settings
        .shared
        .borrow_mut()
        .apply_sidecar_recents_snapshot(value);
}

pub(crate) fn apply_remote_servers_snapshot_for_owner(
    s: &mut State,
    owner: &str,
    value: serde_json::Value,
) {
    s.settings
        .shared
        .borrow_mut()
        .apply_remote_servers_snapshot_for_owner(owner, value);
}

pub(crate) fn invalidate_remote_servers_for_owner(s: &mut State, owner: &str) {
    s.settings
        .shared
        .borrow_mut()
        .invalidate_remote_servers_for_owner(owner);
}

pub(crate) fn invalidate_state_snapshot(s: &mut State) {
    s.settings
        .shared
        .borrow_mut()
        .invalidate_from_sse(codenomad_client::settings::Owner::State);
}
