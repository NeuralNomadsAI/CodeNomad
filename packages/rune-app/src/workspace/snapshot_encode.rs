use crate::composer::draft_storage::SavedParts;
use serde_json::{Map, Value, json};

use super::{Error, FILE_WRAP_KEY, MAX_BYTES, PANEL_WIDTH_KEYS, Snapshot, Tab, validate};

pub fn encode(snapshot: &Snapshot) -> Result<Vec<u8>, Error> {
    validate(snapshot)?;
    let bytes = snapshot_bytes(snapshot)?;
    if bytes.len() > MAX_BYTES {
        return Err(Error::Limit);
    }
    Ok(bytes)
}

pub(super) fn snapshot_bytes(snapshot: &Snapshot) -> Result<Vec<u8>, Error> {
    if snapshot.tabs.iter().any(|tab| {
        matches!(tab, Tab::Workspace(w) if w.attachment_parts.values().any(SavedParts::pastes_exhaust_snapshot))
    }) {
        return Err(Error::Limit);
    }
    let tabs: Vec<Value> = snapshot
        .tabs
        .iter()
        .map(|tab| match tab {
            Tab::Blank => json!({"kind": "blank"}),
            Tab::SideCar(id) => json!({"kind": "sidecar", "sidecarId": id}),
            Tab::Workspace(workspace) => {
                let mut value = json!({
                    "kind": "workspace", "folder": workspace.folder,
                    "occurrence": workspace.occurrence, "drafts": workspace.drafts,
                    "attachments": {}, "scrollSnapshots": {}, "unseenIdleSince": {},
                    "generationRecovery": {},
                });
                for (key, entry) in [
                    ("backendId", &workspace.backend_id),
                    ("serverId", &workspace.server_id),
                    ("projectName", &workspace.project_name),
                    ("workspaceId", &workspace.workspace_id),
                    ("activeSessionId", &workspace.active_session_id),
                    (
                        "activeParentSessionId",
                        &workspace.view.restore_parent_session,
                    ),
                ] {
                    if let Some(entry) = entry {
                        value[key] = Value::String(entry.clone());
                    }
                }
                if workspace.temporary {
                    value["temporary"] = Value::Bool(true);
                }
                if !workspace.attachment_drafts.is_empty() {
                    value["attachmentDrafts"] = json!(workspace.attachment_drafts);
                }
                if !workspace.attachment_parts.is_empty() {
                    value["attachmentParts"] = Value::Object(
                        workspace
                            .attachment_parts
                            .iter()
                            .map(|(id, parts)| (id.clone(), parts.encode()))
                            .collect(),
                    );
                }
                if !workspace.view.seen_interruptions.is_empty() {
                    value["seenInterruptions"] = json!(workspace.view.seen_interruptions);
                }
                if !workspace.view.expanded_session_ids.is_empty() {
                    value["expandedSessionIds"] = json!(workspace.view.expanded_session_ids);
                }
                if !workspace.view.pending_prompts.is_empty() {
                    value["pendingPrompts"] = Value::Object(
                        workspace
                            .view
                            .pending_prompts
                            .iter()
                            .map(|(session, prompt)| {
                                let mut value = json!({"id": prompt.id});
                                if let Some(fingerprint) = &prompt.draft_fingerprint {
                                    value["draftFingerprint"] = json!(fingerprint);
                                }
                                (session.clone(), value)
                            })
                            .collect(),
                    );
                }
                if workspace.view.archived_for_prompt_receipts {
                    value["archivedForPromptReceipts"] = Value::Bool(true);
                }
                if !workspace.view.pending_commands.is_empty() {
                    value["pendingCommands"] = Value::Object(
                        workspace
                            .view
                            .pending_commands
                            .iter()
                            .map(|(id, command)| {
                                let mut value = json!({
                                    "session": command.session, "fingerprint": command.fingerprint,
                                });
                                if let Some(fingerprint) = &command.draft_fingerprint {
                                    value["draftFingerprint"] = json!(fingerprint);
                                }
                                if command.shell {
                                    value["shell"] = json!(true);
                                }
                                (id.clone(), value)
                            })
                            .collect(),
                    );
                }
                if !workspace.view.shell_drafts.is_empty() {
                    value["shellDrafts"] = json!(workspace.view.shell_drafts);
                }
                if workspace.view.hidden_from_recents {
                    value["hiddenFromRecents"] = Value::Bool(true);
                }
                if workspace.view.has_panel_view_state() {
                    let mut view_state = json!({
                        "version": 1,
                        "filesMode": workspace.view.files_mode.unwrap_or("workspace"),
                    });
                    if let Some(tab) = workspace.view.right_panel {
                        view_state["rightPanelTab"] = json!(tab.key());
                    }
                    value["viewState"] = view_state;
                    if let Some(id) = &workspace.view.selected_mission {
                        value["viewState"]["missions"] = json!({ "selected": id });
                    }
                    if workspace.view.preview_open {
                        value["viewState"]["previewOpen"] = Value::Bool(true);
                    }
                    if let Some(file) = &workspace.view.open_file {
                        let mut open_file = json!({
                            "directory": file.directory,
                            "path": file.path,
                        });
                        if file.source {
                            open_file["source"] = Value::Bool(true);
                        }
                        if file.session_preview {
                            open_file["sessionPreview"] = Value::Bool(true);
                        }
                        if file.scroll_y > 0 {
                            open_file["scrollY"] = json!(file.scroll_y);
                        }
                        value["viewState"]["openFile"] = open_file;
                    }
                }
                value
            }
        })
        .collect();
    let active = snapshot.active.map(|index| index as i64).unwrap_or(-1);
    let mut layout: Map<_, _> = PANEL_WIDTH_KEYS
        .into_iter()
        .zip(snapshot.panel_widths)
        .filter_map(|(key, width)| Some((key.into(), json!(width?.to_string()))))
        .collect();
    if let Some(wrap) = snapshot.file_wrap {
        layout.insert(FILE_WRAP_KEY.into(), json!(if wrap { "on" } else { "off" }));
    }
    let value = json!({"version": 1, "revision": snapshot.revision, "savedAt": snapshot.saved_at,
        "layout": layout, "session": {"tabs": tabs, "activeTabIndex": active}});
    serde_json::to_vec(&value).map_err(|_| Error::Malformed)
}
