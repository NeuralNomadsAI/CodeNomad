//! Envelope dispatch before the session-scoped relay.
use super::{Backend, Input, Result, Sender, State, limits::FRAME_LIMIT, sessions};
use crate::transport::{DirectoryChange, WorkspaceEvent};
use serde_json::{Value, json};

fn storage_owner(value: &Value) -> Option<crate::settings::Owner> {
    if value["type"] == "storage.configChanged" && value["owner"] == "server" {
        return Some(crate::settings::Owner::Server);
    }
    if !matches!(value["owner"].as_str(), Some("ui" | "*")) {
        return None;
    }
    match value["type"].as_str()? {
        "storage.configChanged" => Some(crate::settings::Owner::Config),
        "storage.stateChanged" => Some(crate::settings::Owner::State),
        _ => None,
    }
}

#[cfg(test)]
pub(super) async fn dispatch(
    b: &Backend,
    epoch: u64,
    out: &Sender<Input>,
    state: &State,
    connection: &str,
    kind: &str,
    data: &str,
) -> Result<()> {
    dispatch_marked(b, epoch, out, state, connection, kind, data, 0).await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn dispatch_marked(
    b: &Backend,
    epoch: u64,
    out: &Sender<Input>,
    state: &State,
    connection: &str,
    kind: &str,
    data: &str,
    inbox_mark: u64,
) -> Result<()> {
    if data.len() > FRAME_LIMIT {
        return super::limits::reread_marked(epoch, out, state, inbox_mark).await;
    }
    if kind == "codenomad.client.ping" {
        b.client
            .post(format!("{}api/client-connections/pong", b.base))
            .json(&json!({"clientId":b.client_id,"connectionId":connection}))
            .send()
            .await?
            .error_for_status()?;
        return Ok(());
    }
    if data.is_empty() {
        return Ok(());
    }
    let value: Value = serde_json::from_str(data.trim())?;
    if let Some(signals) = &state.catalogue {
        signals.observe(&value);
        return Ok(());
    }
    let mark = if inbox_mark > 0 {
        inbox_mark
    } else {
        sessions::note_inbox_value(
            &b.workspace,
            &b.session,
            b.session_directory.as_deref(),
            &state.inbox,
            Some(state.history_revision.as_ref()),
            Some(state.upstream.as_ref()),
            Some(state.disconnect_mark.as_ref()),
            Some(state.fence_watch.as_ref()),
            &value,
        )
    };
    if value["instanceId"] == b.workspace
        && state.provider_usage.is_some()
        && value["type"] == "instance.event"
        && value["event"]["type"] == "provider.updated"
    {
        let directory = value["event"]["location"]["directory"]
            .as_str()
            .map(str::to_owned);
        out.send(Input::Workspace(
            epoch,
            WorkspaceEvent::ProviderUsageRefresh(directory),
        ))
        .await?;
    }
    if value["type"] == "storage.configChanged"
        && matches!(value["owner"].as_str(), Some("providerAccounts" | "*"))
        && !b.workspace.is_empty()
    {
        out.send(Input::Workspace(
            epoch,
            WorkspaceEvent::ProvidersChanged {
                workspace_id: b.workspace.clone(),
            },
        ))
        .await?;
        if value["owner"] == "providerAccounts" {
            return Ok(());
        }
    }
    if let Some(owner) = storage_owner(&value) {
        return state.storage_changed(epoch, owner, out).await;
    }
    if value["type"] == "permission.receiptsChanged"
        && value["instanceId"] == b.workspace
        && value["sessionId"] == b.session
    {
        let message = match &value["messageId"] {
            Value::Null => None,
            Value::String(id) if crate::history::valid_id(id) => Some(id.clone()),
            _ => return Ok(()),
        };
        out.send(Input::Workspace(
            epoch,
            WorkspaceEvent::PermissionReceiptsChanged { message },
        ))
        .await?;
        return Ok(());
    }
    if value["type"] == "memory.changed" {
        out.send(Input::Workspace(epoch, WorkspaceEvent::MemoryChanged))
            .await?;
        return Ok(());
    }
    if value["type"] == "sidecar.updated"
        && let Some(sidecar) = crate::sidecars::parse_sidecar(&value["sidecar"])
    {
        out.send(Input::Workspace(
            epoch,
            WorkspaceEvent::SidecarUpdated(sidecar),
        ))
        .await?;
        return Ok(());
    }
    if value["type"] == "sidecar.removed"
        && let Some(id) = value["sidecarId"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        out.send(Input::Workspace(
            epoch,
            WorkspaceEvent::SidecarRemoved { id: id.to_owned() },
        ))
        .await?;
        return Ok(());
    }
    if value["type"] == "instance.event"
        && !super::session_moved_away(b, &value["event"])
        && let Some(id) = crate::settings::provider_change(&value)
        && id == b.workspace
    {
        out.send(Input::Workspace(
            epoch,
            WorkspaceEvent::ProvidersChanged {
                workspace_id: id.into(),
            },
        ))
        .await?;
        if value["event"]["type"] == "server.connected" {
            out.send(Input::Workspace(
                epoch,
                WorkspaceEvent::NativeStreamStatus {
                    workspace_id: id.into(),
                    connected: true,
                },
            ))
            .await?;
        }
    }
    if let Some(event) = parse_temporary_changed(&value) {
        out.send(Input::Workspace(epoch, event)).await?;
        return Ok(());
    }
    if value["type"] == "instance.event"
        && let Some(id) = crate::settings::mission_catalog_change(&value)
        && id == b.workspace
    {
        out.send(Input::Workspace(
            epoch,
            WorkspaceEvent::MissionCatalogChanged {
                workspace_id: id.into(),
            },
        ))
        .await?;
    }
    if value["type"] == "instance.event"
        && let Some((id, session_id)) = crate::settings::integrations::session_stream_event(&value)
        && id == b.workspace
    {
        out.send(Input::Workspace(
            epoch,
            WorkspaceEvent::IntegrationsChanged {
                workspace_id: id.into(),
                session_id: session_id.map(str::to_owned),
                directory: native_event_directory(&value),
            },
        ))
        .await?;
    }
    if let Some(event) = workspace_event(b, &value) {
        if matches!(event, WorkspaceEvent::Stopped { .. }) {
            state.close_placement();
        }
        out.send(Input::Workspace(epoch, event)).await?;
        return Ok(());
    }
    sessions::relay(b, epoch, out, state, &value, mark).await
}

fn workspace_event(b: &Backend, value: &Value) -> Option<WorkspaceEvent> {
    if let Some(event) = backend_wide_event(value) {
        return Some(event);
    }
    if value["workspaceId"].as_str() != Some(b.workspace.as_str()) {
        return None;
    }
    parse_workspace_event(value)
}

pub(super) fn parse_detached_workspace_event(value: &Value) -> Option<WorkspaceEvent> {
    if let Some(event) = backend_wide_event(value) {
        return Some(event);
    }
    if storage_owner(value) == Some(crate::settings::Owner::Config) {
        return Some(WorkspaceEvent::UiPreferencesChanged);
    }
    if let Some(event) = parse_temporary_changed(value) {
        return Some(event);
    }
    if let Some(event) = parse_workspace_event(value) {
        return Some(event);
    }
    if value["type"] == "instance.eventStatus" {
        let id = value["instanceId"]
            .as_str()
            .filter(|id| crate::history::valid_id(id))?;
        return Some(WorkspaceEvent::NativeStreamStatus {
            workspace_id: id.into(),
            connected: value["status"] == "connected",
        });
    }
    if value["type"] != "instance.event" {
        return None;
    }
    let id = value["instanceId"]
        .as_str()
        .filter(|id| crate::history::valid_id(id))?;
    match value["event"]["type"].as_str()? {
        "vcs.branch.updated" | "worktree.updated" => Some(WorkspaceEvent::WorktreesChanged {
            workspace_id: id.into(),
        }),
        "filesystem.changed" => Some(WorkspaceEvent::NativeFilesystemChanged {
            workspace_id: id.into(),
        }),
        "plugin.updated" => Some(WorkspaceEvent::PluginsChanged {
            workspace_id: Some(id.into()),
            directory: native_event_directory(value),
        }),
        "config.updated" => Some(WorkspaceEvent::ServicesConfigChanged {
            workspace_id: id.into(),
        }),
        "shell.exited" => Some(WorkspaceEvent::ShellExited {
            workspace_id: id.into(),
        }),
        crate::session_jobs::UPDATED_EVENT => {
            let sid = crate::session_jobs::invalidated_session_id(&value["event"])?;
            Some(WorkspaceEvent::SessionJobsChanged {
                workspace_id: id.into(),
                session_id: sid.to_owned(),
            })
        }
        "mcp.status.changed"
        | "mcp.resources.changed"
        | "integration.updated"
        | "credential.updated"
        | "credential.switched" => Some(WorkspaceEvent::McpStatusChanged {
            workspace_id: Some(id.into()),
        }),
        crate::session_goal::CHANGED_EVENT => {
            let sid = value["event"]["data"]["sessionID"]
                .as_str()
                .filter(|sid| crate::session_goal::valid_session(sid))?;
            let snapshot = if value["event"]["location"].get("workspaceID").is_none() {
                crate::session_goal::goal_snapshot(value["event"]["data"].get("goal"))
            } else {
                crate::session_goal::Snapshot::Unavailable
            };
            Some(WorkspaceEvent::SessionGoalChanged {
                workspace_id: id.into(),
                session_id: sid.to_owned(),
                snapshot,
            })
        }
        kind if crate::settings::integrations::is_integration_refresh_event(kind) => {
            Some(WorkspaceEvent::IntegrationsChanged {
                workspace_id: id.into(),
                session_id: None,
                directory: native_event_directory(value),
            })
        }
        _ => None,
    }
}

fn backend_wide_event(value: &Value) -> Option<WorkspaceEvent> {
    if value["type"] == "remoteControl.deviceRequestsChanged" {
        return Some(WorkspaceEvent::DeviceRequestsChanged);
    }
    if value["type"] == "direct.threadUpdated"
        && let Some(thread_id) = value["threadId"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(WorkspaceEvent::DirectThreadUpdated {
            thread_id: thread_id.to_owned(),
        });
    }
    if value["type"] == "telegram.statusUpdated" {
        return Some(WorkspaceEvent::TelegramStatusUpdated);
    }
    if value["type"] == "discord.statusUpdated" {
        return Some(WorkspaceEvent::DiscordStatusUpdated);
    }
    if value["type"] == "slack.statusUpdated" {
        return Some(WorkspaceEvent::SlackStatusUpdated);
    }
    if value["type"] == "storage.stateChanged"
        && matches!(
            value["owner"].as_str(),
            Some("panelScripts" | "panelExtensions")
        )
    {
        return Some(WorkspaceEvent::PanelScriptsChanged);
    }
    if value["type"] == "storage.stateChanged"
        && value["owner"] == "panelScriptNotes"
        && let Some(id) = value["value"]["id"].as_str()
    {
        return Some(WorkspaceEvent::PanelNotesChanged { id: id.to_owned() });
    }
    if value["type"] == "storage.stateChanged"
        && value["owner"] == "panelPluginData"
        && let Some(plugin_id) = value["value"]["pluginId"].as_str()
    {
        let scope = value["value"]["scope"]
            .as_str()
            .unwrap_or("session")
            .to_owned();
        let id = value["value"]["id"].as_str().map(str::to_owned);
        let session_id = value["value"]["sessionID"].as_str().map(str::to_owned);
        return Some(WorkspaceEvent::PanelPluginDataChanged {
            id,
            plugin_id: plugin_id.to_owned(),
            scope,
            session_id,
        });
    }
    integration_catalog_event(value)
}

fn native_event_directory(value: &Value) -> Option<String> {
    value["event"]["location"]["directory"]
        .as_str()
        .filter(|p| crate::absolute_server_path(p))
        .map(str::to_owned)
}

fn integration_catalog_event(value: &Value) -> Option<WorkspaceEvent> {
    if value["type"] != "integrations.catalogChanged" {
        return None;
    }
    let fetched_at = value["fetchedAt"]
        .as_str()
        .filter(|at| at.is_ascii() && (1..=64).contains(&at.len()))?;
    Some(WorkspaceEvent::IntegrationCatalogChanged {
        fetched_at: fetched_at.to_owned(),
    })
}

fn parse_temporary_changed(value: &Value) -> Option<WorkspaceEvent> {
    if value["type"].as_str()? != "workspace.temporaryChanged" {
        return None;
    }
    let folders = crate::temporary_workspaces::parse_folders(&value["folders"]).ok()?;
    Some(WorkspaceEvent::TemporaryChanged { folders })
}

pub(super) fn uses_workspace_id(kind: Option<&str>) -> bool {
    matches!(
        kind,
        Some(
            "workspace.worktreesChanged"
                | "workspace.stopped"
                | "workspace.filesChanged"
                | "workspace.nativeFilesystemChanged"
        )
    )
}

pub(super) fn parse_workspace_event(value: &Value) -> Option<WorkspaceEvent> {
    let id = value["workspaceId"]
        .as_str()
        .filter(|id| crate::history::valid_id(id))?;
    match value["type"].as_str()? {
        "workspace.stopped" => Some(WorkspaceEvent::Stopped {
            workspace_id: id.into(),
            deleted: value["reason"].as_str() == Some("deleted"),
            temporary_retained: value["temporaryRetained"].as_bool().unwrap_or(false),
        }),
        "workspace.worktreesChanged" => Some(WorkspaceEvent::WorktreesChanged {
            workspace_id: id.into(),
        }),
        "workspace.nativeFilesystemChanged" => Some(WorkspaceEvent::NativeFilesystemChanged {
            workspace_id: id.into(),
        }),
        "workspace.filesChanged" => {
            let changes = value["changes"]
                .as_array()?
                .iter()
                .map(|change| {
                    let directory = change["directory"].as_str()?;
                    let path = change["path"].as_str()?;
                    if !crate::absolute_server_path(directory)
                        || crate::files::relative(path, true, directory).is_err()
                    {
                        return None;
                    }
                    Some(DirectoryChange {
                        directory: directory.into(),
                        path: path.into(),
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Some(WorkspaceEvent::FilesChanged {
                workspace_id: id.into(),
                changes,
            })
        }
        _ => None,
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn panel_script_state_changes_reach_conversations_and_catalogues() {
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        for owner in ["panelScripts", "panelExtensions"] {
            let event = json!({"type": "storage.stateChanged", "owner": owner, "value": {}});
            assert_eq!(
                workspace_event(&backend, &event),
                Some(WorkspaceEvent::PanelScriptsChanged)
            );
            assert_eq!(
                parse_detached_workspace_event(&event),
                Some(WorkspaceEvent::PanelScriptsChanged)
            );
        }
    }

    #[test]
    fn a_note_write_names_its_package() {
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let event = json!({"type": "storage.stateChanged", "owner": "panelScriptNotes", "value": {"id": "neuralnomads.notes"}});
        assert_eq!(
            workspace_event(&backend, &event),
            Some(WorkspaceEvent::PanelNotesChanged {
                id: "neuralnomads.notes".into()
            })
        );
    }

    #[test]
    fn plugin_data_invalidation_routes_with_scope_and_session() {
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let event = json!({
            "type": "storage.stateChanged",
            "owner": "panelPluginData",
            "value": {"id": "acemarke.docs", "pluginId": "acemarke.docs", "scope": "session", "sessionID": "ses_42"}
        });
        assert_eq!(
            workspace_event(&backend, &event),
            Some(WorkspaceEvent::PanelPluginDataChanged {
                id: Some("acemarke.docs".into()),
                plugin_id: "acemarke.docs".into(),
                scope: "session".into(),
                session_id: Some("ses_42".into()),
            })
        );
    }

    #[test]
    fn detached_status_receives_integration_invalidations_but_not_session_updates() {
        let frame = |kind| {
            json!({
                "type":"instance.event", "instanceId":"workspace",
                "event":{"type":kind, "data":{"sessionID":"ses_example"}, "location":{"directory":"/repo"}}
            })
        };
        for kind in [
            "rpc.neuralnomads.blender.status_changed",
            "rpc.neuralnomads.blender.hosts_changed",
        ] {
            assert!(matches!(
                parse_detached_workspace_event(&frame(kind)),
                Some(WorkspaceEvent::IntegrationsChanged { workspace_id, session_id: None, directory: Some(directory) })
                    if workspace_id == "workspace" && directory == "/repo"
            ));
        }
        assert!(parse_detached_workspace_event(&frame("session.updated")).is_none());
    }

    #[test]
    fn server_connected_advances_inbox_version_before_blocked_providers_send() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            backend.workspace = "ws".into();
            backend.session = "ses".into();
            let state = Arc::new(State::default());
            let (out_tx, out_rx) = crate::bounded(1);
            // Pre-fill channel so routing::dispatch blocks on the ProvidersChanged side send.
            out_tx.send(Input::Hint(1, 0, 0)).await.unwrap();
            let before = state.inbox.ingress();
            let frame = json!({
                "type": "instance.event",
                "instanceId": "ws",
                "event": { "type": "server.connected", "data": {} }
            })
            .to_string();
            let task = {
                let backend = backend.clone();
                let out_tx = out_tx.clone();
                let state = state.clone();
                tokio::spawn(async move {
                    dispatch(&backend, 1, &out_tx, &state, "c1", "message", &frame).await
                })
            };
            tokio::time::timeout(Duration::from_secs(2), async {
                while state.inbox.ingress() == before {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("server.connected must advance inbox_version before awaiting side sends");
            assert!(
                !task.is_finished(),
                "dispatch should still be blocked on the full ProvidersChanged channel"
            );
            drop(out_rx);
            let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
        });
    }
}
