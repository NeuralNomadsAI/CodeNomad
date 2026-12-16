//! Read-only eligibility check for Electron/Tauri client-state envelopes.
use super::selection::{Selection, read_bounded};
use serde_json::{Map, Value};
use std::{fs, io, path::Path, time::SystemTime};

pub(super) const STATE_LIMIT: u64 = 32 * 1024 * 1024;
const SNAPSHOT_LIMIT: usize = 1024 * 1024;

pub(super) fn detect(selection: &Selection) -> &'static str {
    let mut newest = None;
    for key in ["stable", "dev", "dev-v2"] {
        let modified = if let Some(scope) = selection.scope_dir(key) {
            restorable_modified(
                &selection
                    .electron_base
                    .join("scopes")
                    .join(scope)
                    .join("client-state/client-state.json"),
            )
        } else {
            default_modified(selection)
        };
        if let Some(modified) = modified
            && newest.is_none_or(|(time, _)| modified > time)
        {
            newest = Some((modified, key));
        }
    }
    newest.map_or("stable", |(_, key)| key)
}

fn default_modified(selection: &Selection) -> Option<SystemTime> {
    // Match workspace::tauri_import: the first shared root overrides both app snapshots.
    let (shared, apps) = selection.default_state_files.split_at(2);
    let current = || {
        shared.iter().find(|path| {
            !fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        })
    };
    if let Some(path) = current() {
        return restorable_modified(path);
    }
    let mut newest = None;
    for (state, modified) in apps.iter().filter_map(|path| read_state(path)) {
        let Some(version) = state["version"].as_u64() else {
            continue;
        };
        if version > 1 || (version == 1 && state["restoreEnabled"] == false) {
            newest = None;
            break;
        }
        if has_workspace(&state) == Some(true) {
            newest = newest.max(Some(modified));
        }
    }
    match current() {
        Some(path) => restorable_modified(path),
        None => newest,
    }
}

fn read_state(path: &Path) -> Option<(Value, SystemTime)> {
    let (bytes, metadata) = read_bounded(path, STATE_LIMIT)?;
    let state: Value = serde_json::from_slice(&bytes).ok()?;
    Some((state, metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
}

fn restorable_modified(path: &Path) -> Option<SystemTime> {
    let (state, modified) = read_state(path)?;
    has_workspace(&state)?.then_some(modified)
}

fn only_fields(value: &Value, fields: &[&str]) -> Option<()> {
    value
        .as_object()?
        .keys()
        .all(|key| fields.contains(&key.as_str()))
        .then_some(())
}

fn integer_is(value: &Value, expected: f64) -> bool {
    value.as_f64() == Some(expected)
}

fn window_id(value: &Value) -> Option<&str> {
    let id = value.as_str()?;
    let bytes = id.as_bytes();
    (bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, byte)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                hex(*byte)
            }
        }))
    .then_some(id)
}

fn hex(byte: u8) -> bool {
    matches!(byte, b'0'..=b'9' | b'a'..=b'f')
}

fn valid_window(value: &Value) -> Option<()> {
    only_fields(value, &["bounds", "maximized", "fullscreen", "zoomFactor"])?;
    let bounds = &value["bounds"];
    only_fields(bounds, &["x", "y", "width", "height"])?;
    for name in ["x", "y", "width", "height"] {
        let number = i32::try_from(bounds[name].as_i64()?).ok()?;
        if matches!(name, "width" | "height") && number <= 0 {
            return None;
        }
    }
    value["maximized"].as_bool()?;
    value["fullscreen"].as_bool()?;
    (0.25..=5.0)
        .contains(&value["zoomFactor"].as_f64()?)
        .then_some(())
}

fn validate_window_if_present(record: &Map<String, Value>, key: &str) -> Option<()> {
    if let Some(window) = record.get(key) {
        valid_window(window)?;
    }
    Some(())
}

fn optional_text(value: &Value, limit: usize) -> Option<()> {
    if value.is_null() {
        return Some(());
    }
    let text = value.as_str()?;
    (!text.is_empty() && text.len() <= limit).then_some(())
}

fn valid_preferences(value: &Value) -> Option<()> {
    only_fields(
        value,
        &[
            "section",
            "scrollTop",
            "instanceId",
            "serverId",
            "workspacePath",
            "location",
        ],
    )?;
    if !matches!(
        value["section"].as_str()?,
        "general"
            | "chat"
            | "hotkeys"
            | "notifications"
            | "speech"
            | "remote"
            | "servers"
            | "opencode"
            | "providers"
            | "missions"
            | "usage"
            | "sidecars"
            | "config-files"
            | "advanced"
            | "info"
    ) {
        return None;
    }
    optional_text(&value["instanceId"], 512)?;
    optional_text(&value["serverId"], 512)?;
    let workspace = &value["workspacePath"];
    optional_text(workspace, 32768)?;
    if workspace.as_str().is_some_and(|path| path.contains('\0')) {
        return None;
    }
    let top = &value["scrollTop"];
    if !top.is_null() && top.as_u64()? > 10_000_000 {
        return None;
    }
    let location = &value["location"];
    if !location.is_null() {
        only_fields(location, &["directory", "workspaceID"])?;
        location["directory"].as_str()?;
        optional_text(&location["directory"], 32768)?;
        optional_text(&location["workspaceID"], 512)?;
    }
    Some(())
}

fn record_has_workspace(value: &Value, version: u8) -> Option<bool> {
    let record = value.as_object()?;
    let protocol = if version == 2 {
        "protocolVersion"
    } else {
        "partitionProtocolVersion"
    };
    let mut allowed = vec!["restoreEnabled", "snapshot", "window"];
    if version != 3 {
        allowed.push("version");
    }
    if version != 1 {
        allowed.extend([protocol, "partitionKeys"]);
    }
    only_fields(value, &allowed)?;
    validate_window_if_present(record, "window")?;
    let restore_enabled = match record.get("restoreEnabled") {
        Some(restore) => restore.as_bool()?,
        None if version == 1 => true,
        None => return None,
    };
    let snapshot = &value["snapshot"];
    if serde_json::to_vec(snapshot).ok()?.len() > SNAPSHOT_LIMIT {
        return None;
    }
    if version == 2 || record.contains_key(protocol) || record.contains_key("partitionKeys") {
        if !integer_is(&value[protocol], 1.0)
            || !integer_is(&snapshot["version"], 2.0)
            || value["partitionKeys"] != snapshot["partitionKeys"]
        {
            return None;
        }
        let keys = value["partitionKeys"].as_array()?;
        let session = snapshot["sessionPartition"].as_str()?;
        if keys.len() > 4096 {
            return None;
        }
        let mut previous = "";
        let mut contains_session = false;
        for key in keys {
            let key = key.as_str()?;
            if key <= previous || key.len() != 64 || !key.bytes().all(hex) {
                return None;
            }
            contains_session |= key == session;
            previous = key;
        }
        return contains_session.then_some(restore_enabled && keys.len() > 1);
    }
    Some(
        restore_enabled
            && snapshot["session"]["tabs"]
                .as_array()
                .is_some_and(|tabs| tabs.iter().any(|tab| tab["kind"] == "workspace")),
    )
}

fn has_workspace(value: &Value) -> Option<bool> {
    match value["version"].as_f64()? {
        1.0 => return record_has_workspace(value, 1),
        2.0 => return record_has_workspace(value, 2),
        3.0 => {}
        _ => return None,
    }
    only_fields(
        value,
        &[
            "version",
            "activeWindowId",
            "windowOrder",
            "windows",
            "preferences",
            "lastPreferences",
            "preferencesWindow",
        ],
    )?;
    let envelope = value.as_object()?;
    validate_window_if_present(envelope, "preferencesWindow")?;
    for key in ["preferences", "lastPreferences"] {
        if let Some(preferences) = envelope.get(key) {
            valid_preferences(preferences)?;
        }
    }
    let active = window_id(&value["activeWindowId"])?;
    let order = value["windowOrder"].as_array()?;
    let windows = value["windows"].as_object()?;
    if order.len() > 16 || windows.len() != order.len() {
        return None;
    }
    let mut seen = Vec::new();
    let mut restorable = false;
    for id in order {
        let id = window_id(id)?;
        if seen.contains(&id) {
            return None;
        }
        seen.push(id);
        restorable |= record_has_workspace(windows.get(id)?, 3)?;
    }
    (seen.is_empty() || seen.contains(&active)).then_some(restorable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_shared_restorable_state_vectors() {
        let vectors: Value =
            serde_json::from_str(include_str!("data-profile-vectors.json")).unwrap();
        for fixture in vectors["stateFixtures"].as_array().unwrap() {
            let state = match fixture["raw"].as_str() {
                Some(raw) => serde_json::from_str(raw).ok(),
                None => Some(fixture["content"].clone()),
            };
            assert_eq!(
                state.as_ref().and_then(has_workspace).unwrap_or_default(),
                fixture["restorable"].as_bool().unwrap(),
                "{}",
                fixture["name"],
            );
        }
    }
}
