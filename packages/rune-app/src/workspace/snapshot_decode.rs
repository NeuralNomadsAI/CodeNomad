use std::collections::{BTreeMap, BTreeSet};

use crate::composer::draft_storage::SavedParts;
use serde_json::{Map, Value};

use super::snapshot_validation::decode_project_name;
use super::{
    Error, FILE_WRAP_KEY, MAX_BYTES, MAX_DRAFTS, MAX_EXPANDED_SESSIONS, MAX_PANEL_WIDTH, MAX_SAFE,
    MAX_SAVED_ARCHIVES, MAX_TABS, PANEL_WIDTH_KEYS, RightPanelTab, SavedCommand, SavedOpenFile,
    SavedPrompt, Snapshot, Tab, ViewState, Workspace, drop_excess_project_names,
    trim_seen_interruptions, validate,
};

// Text-only v1 subset of stores/client-state-codec.ts and local-draft-ids.ts.
// The Rune-owned store accepts only the fields Rune persists.
pub fn decode(bytes: &[u8]) -> Result<Snapshot, Error> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::Limit);
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|_| Error::Malformed)?;
    let root = object(&value)?;
    fields(
        root,
        &["version", "revision", "savedAt", "layout", "session"],
    )?;
    if integer(root.get("version"))? != 1 {
        return Err(Error::Unsupported);
    }
    let layout = object(required(root, "layout")?)?;
    fields(
        layout,
        &[PANEL_WIDTH_KEYS[0], PANEL_WIDTH_KEYS[1], FILE_WRAP_KEY],
    )?;
    let file_wrap = match layout.get(FILE_WRAP_KEY).and_then(Value::as_str) {
        Some("on") => Some(true),
        Some("off") => Some(false),
        _ => None,
    };
    let mut panel_widths = [None; 2];
    for (side, key) in PANEL_WIDTH_KEYS.iter().enumerate() {
        if let Some(raw) = layout.get(*key) {
            let width = raw
                .as_str()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|width| {
                    width.is_finite() && (0.0..=f64::from(MAX_PANEL_WIDTH)).contains(width)
                })
                .ok_or(Error::Malformed)?;
            panel_widths[side] = Some(width.floor() as u16);
        }
    }
    let revision = integer(root.get("revision"))?;
    let saved_at = integer(root.get("savedAt"))?;
    let (tabs, active) = if root.get("session") == Some(&Value::Null) {
        (Vec::new(), None)
    } else {
        let session = object(required(root, "session")?)?;
        fields(session, &["tabs", "activeTabIndex"])?;
        let raw_tabs = required(session, "tabs")?
            .as_array()
            .ok_or(Error::Malformed)?;
        if raw_tabs.len() > MAX_TABS + MAX_SAVED_ARCHIVES {
            return Err(Error::Limit);
        }
        let tabs = raw_tabs.iter().map(tab).collect::<Result<Vec<_>, _>>()?;
        let index = required(session, "activeTabIndex")?;
        let active = if index.as_f64() == Some(-1.0) {
            None
        } else {
            Some(usize::try_from(integer(Some(index))?).map_err(|_| Error::Limit)?)
        };
        (tabs, active)
    };
    let mut snapshot = Snapshot {
        revision,
        saved_at,
        panel_widths,
        file_wrap,
        tabs,
        active,
    };
    drop_excess_project_names(&mut snapshot)?;
    validate(&snapshot)?;
    Ok(snapshot)
}

fn tab(value: &Value) -> Result<Tab, Error> {
    let value = object(value)?;
    match required(value, "kind")?.as_str() {
        Some("blank") => {
            fields(value, &["kind"])?;
            Ok(Tab::Blank)
        }
        Some("sidecar") => {
            fields(value, &["kind", "sidecarId"])?;
            Ok(Tab::SideCar(
                optional_string(value, "sidecarId")?.ok_or(Error::Malformed)?,
            ))
        }
        Some("workspace") => {
            fields(
                value,
                &[
                    "kind",
                    "backendId",
                    "serverId",
                    "folder",
                    "projectName",
                    "temporary",
                    "occurrence",
                    "workspaceId",
                    "activeSessionId",
                    "activeParentSessionId",
                    "drafts",
                    "attachments",
                    "attachmentDrafts",
                    "attachmentParts",
                    "scrollSnapshots",
                    "unseenIdleSince",
                    "generationRecovery",
                    "seenInterruptions",
                    "pendingPrompts",
                    "pendingCommands",
                    "shellDrafts",
                    "archivedForPromptReceipts",
                    "hiddenFromRecents",
                    "expandedSessionIds",
                    "outlineIndexes",
                    "sessionCatalog",
                    "viewState",
                ],
            )?;
            for key in [
                "attachments",
                "scrollSnapshots",
                "unseenIdleSince",
                "generationRecovery",
                "outlineIndexes",
            ] {
                if value.contains_key(key) {
                    empty_map(value.get(key))?;
                }
            }
            let seen_interruptions = match value.get("seenInterruptions") {
                None => BTreeMap::new(),
                Some(raw) => {
                    let entries = object(raw)?;
                    let mut map = entries
                        .iter()
                        .map(|(id, boundary)| Ok((id.clone(), integer(Some(boundary))?)))
                        .collect::<Result<BTreeMap<_, _>, Error>>()?;
                    trim_seen_interruptions(&mut map);
                    map
                }
            };
            if let Some(entry) = value.get("sessionCatalog")
                && !entry.as_array().ok_or(Error::Malformed)?.is_empty()
            {
                return Err(Error::Unsupported);
            }
            let raw_drafts = object(required(value, "drafts")?)?;
            if raw_drafts.len() > MAX_DRAFTS {
                return Err(Error::Limit);
            }
            let drafts = raw_drafts
                .iter()
                .map(|(key, entry)| {
                    Ok((
                        key.clone(),
                        entry.as_str().ok_or(Error::Malformed)?.to_owned(),
                    ))
                })
                .collect::<Result<_, Error>>()?;
            let attachment_drafts = match value.get("attachmentDrafts") {
                None => BTreeSet::new(),
                Some(ids) => {
                    let ids = ids.as_array().ok_or(Error::Malformed)?;
                    if ids.len() > MAX_DRAFTS {
                        return Err(Error::Limit);
                    }
                    ids.iter()
                        .map(|id| id.as_str().map(str::to_owned).ok_or(Error::Malformed))
                        .collect::<Result<_, _>>()?
                }
            };
            Ok(Tab::Workspace(Workspace {
                backend_id: optional_string(value, "backendId")?,
                server_id: optional_string(value, "serverId")?,
                folder: required(value, "folder")?
                    .as_str()
                    .ok_or(Error::Malformed)?
                    .to_owned(),
                project_name: decode_project_name(value.get("projectName")),
                temporary: value
                    .get("temporary")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                occurrence: value
                    .get("occurrence")
                    .map(|v| integer(Some(v)))
                    .transpose()?
                    .unwrap_or(0),
                workspace_id: optional_string(value, "workspaceId")?,
                active_session_id: optional_string(value, "activeSessionId")?,
                drafts,
                attachment_drafts,
                attachment_parts: if let Some(parts) = value.get("attachmentParts") {
                    object(parts)?
                        .iter()
                        .map(|(id, raw)| {
                            Ok((id.clone(), SavedParts::decode(raw).ok_or(Error::Malformed)?))
                        })
                        .collect::<Result<_, Error>>()?
                } else {
                    BTreeMap::new()
                },
                view: {
                    let mut view = view_state(value.get("viewState"))?;
                    view.restore_parent_session = optional_string(value, "activeParentSessionId")?;
                    view.seen_interruptions = seen_interruptions;
                    if let Some(ids) = value.get("expandedSessionIds") {
                        let ids = ids.as_array().ok_or(Error::Malformed)?;
                        if ids.len() > MAX_EXPANDED_SESSIONS {
                            return Err(Error::Limit);
                        }
                        for id in ids {
                            view.expanded_session_ids
                                .insert(id.as_str().ok_or(Error::Malformed)?.to_owned());
                        }
                    }
                    if let Some(archived) = value.get("archivedForPromptReceipts") {
                        view.archived_for_prompt_receipts =
                            archived.as_bool().ok_or(Error::Malformed)?;
                    }
                    if let Some(hidden) = value.get("hiddenFromRecents") {
                        view.hidden_from_recents = hidden.as_bool().ok_or(Error::Malformed)?;
                    }
                    if let Some(prompts) = value.get("pendingPrompts") {
                        view.pending_prompts = object(prompts)?
                            .iter()
                            .map(|(session, raw)| {
                                let prompt = object(raw)?;
                                fields(prompt, &["id", "draftFingerprint"])?;
                                let id = required(prompt, "id")?
                                    .as_str()
                                    .ok_or(Error::Malformed)?
                                    .to_owned();
                                let draft_fingerprint =
                                    optional_string(prompt, "draftFingerprint")?;
                                Ok((
                                    session.clone(),
                                    SavedPrompt {
                                        id,
                                        draft_fingerprint,
                                    },
                                ))
                            })
                            .collect::<Result<_, Error>>()?;
                    }
                    if let Some(commands) = value.get("pendingCommands") {
                        view.pending_commands = object(commands)?
                            .iter()
                            .map(|(id, value)| {
                                let value = object(value)?;
                                fields(
                                    value,
                                    &["session", "fingerprint", "draftFingerprint", "shell"],
                                )?;
                                let session =
                                    optional_string(value, "session")?.ok_or(Error::Malformed)?;
                                let fingerprint = optional_string(value, "fingerprint")?
                                    .ok_or(Error::Malformed)?;
                                let draft_fingerprint = optional_string(value, "draftFingerprint")?;
                                let shell = value
                                    .get("shell")
                                    .map(|v| v.as_bool().ok_or(Error::Malformed))
                                    .transpose()?
                                    .unwrap_or(false);
                                Ok((
                                    id.clone(),
                                    SavedCommand {
                                        session,
                                        fingerprint,
                                        draft_fingerprint,
                                        shell,
                                    },
                                ))
                            })
                            .collect::<Result<_, Error>>()?;
                    }
                    if let Some(shell_drafts) = value.get("shellDrafts") {
                        view.shell_drafts = shell_drafts
                            .as_array()
                            .ok_or(Error::Malformed)?
                            .iter()
                            .map(|value| value.as_str().map(str::to_owned).ok_or(Error::Malformed))
                            .collect::<Result<_, Error>>()?;
                    }
                    view
                },
            }))
        }
        Some(_) => Err(Error::Unsupported),
        None => Err(Error::Malformed),
    }
}

fn view_state(value: Option<&Value>) -> Result<ViewState, Error> {
    let Some(value) = value else {
        return Ok(ViewState::default());
    };
    let value = object(value)?;
    if value.is_empty() {
        return Ok(ViewState::default());
    }
    fields(
        value,
        &[
            "version",
            "rightPanelTab",
            "filesMode",
            "missions",
            "previewOpen",
            "openFile",
        ],
    )?;
    if integer(value.get("version"))? != 1 {
        return Err(Error::Unsupported);
    }
    let right_panel = match value.get("rightPanelTab").map(|key| key.as_str()) {
        None | Some(Some("files")) => RightPanelTab::Files,
        Some(Some("status")) => RightPanelTab::Status,
        Some(Some("missions")) => RightPanelTab::Missions,
        _ => return Err(Error::Unsupported),
    };
    let files_mode = match value.get("filesMode") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            crate::git::Mode::restore(value.as_str().ok_or(Error::Malformed)?)
                .ok_or(Error::Unsupported)?
                .key(),
        ),
    };
    let selected_mission = match value.get("missions") {
        None => None,
        Some(missions) => {
            let missions = object(missions)?;
            fields(missions, &["selected"])?;
            match missions.get("selected") {
                None => None,
                Some(Value::String(id))
                    if !id.is_empty() && codenomad_client::within_utf16_units(id, 240) =>
                {
                    Some(id.clone())
                }
                Some(_) => return Err(Error::Malformed),
            }
        }
    };
    let preview_open = match value.get("previewOpen") {
        None => false,
        Some(raw) => raw.as_bool().ok_or(Error::Malformed)?,
    };
    let open_file = match value.get("openFile") {
        None | Some(Value::Null) => None,
        Some(raw) => {
            let raw = object(raw)?;
            fields(
                raw,
                &["directory", "path", "source", "sessionPreview", "scrollY"],
            )?;
            let directory = required(raw, "directory")?
                .as_str()
                .ok_or(Error::Malformed)?
                .to_owned();
            let path = required(raw, "path")?
                .as_str()
                .ok_or(Error::Malformed)?
                .to_owned();
            let source = match raw.get("source") {
                None => false,
                Some(v) => v.as_bool().ok_or(Error::Malformed)?,
            };
            let session_preview = match raw.get("sessionPreview") {
                None => false,
                Some(v) => v.as_bool().ok_or(Error::Malformed)?,
            };
            let scroll_y = match raw.get("scrollY") {
                None => 0,
                Some(v) => u32::try_from(integer(Some(v))?).map_err(|_| Error::Limit)?,
            };
            Some(SavedOpenFile {
                directory,
                path,
                source,
                session_preview,
                scroll_y,
            })
        }
    };
    Ok(ViewState {
        restore_parent_session: None,
        right_panel,
        files_mode: files_mode.or((right_panel == RightPanelTab::Files).then_some("workspace")),
        selected_mission,
        preview_open,
        open_file,
        seen_interruptions: BTreeMap::new(),
        expanded_session_ids: BTreeSet::new(),
        pending_prompts: BTreeMap::new(),
        pending_commands: BTreeMap::new(),
        shell_drafts: BTreeSet::new(),
        archived_for_prompt_receipts: false,
        hidden_from_recents: false,
    })
}

fn object(value: &Value) -> Result<&Map<String, Value>, Error> {
    value.as_object().ok_or(Error::Malformed)
}
fn required<'a>(value: &'a Map<String, Value>, key: &str) -> Result<&'a Value, Error> {
    value.get(key).ok_or(Error::Malformed)
}
fn optional_string(value: &Map<String, Value>, key: &str) -> Result<Option<String>, Error> {
    value
        .get(key)
        .map(|v| v.as_str().map(str::to_owned).ok_or(Error::Malformed))
        .transpose()
}
fn fields(value: &Map<String, Value>, allowed: &[&str]) -> Result<(), Error> {
    if value.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(Error::Unsupported);
    }
    Ok(())
}
fn empty_map(value: Option<&Value>) -> Result<(), Error> {
    if !object(value.ok_or(Error::Malformed)?)?.is_empty() {
        return Err(Error::Unsupported);
    }
    Ok(())
}
pub(super) fn integer(value: Option<&Value>) -> Result<u64, Error> {
    let value = value.and_then(Value::as_f64).ok_or(Error::Malformed)?;
    if value < 0.0 || value.fract() != 0.0 {
        return Err(Error::Malformed);
    }
    if value > MAX_SAFE as f64 {
        return Err(Error::Limit);
    }
    Ok(value as u64)
}
