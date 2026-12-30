//! Session-scoped event relay from the native workspace stream.
use super::super::{
    Backend, Input, Result, Sender, SeqCst, State, children, mission_events, notifications,
    session_attention,
};
use super::session_moved_away;
use crate::transport::WorkspaceEvent;
use serde_json::Value;

pub(in crate::stream) async fn relay(
    b: &Backend,
    epoch: u64,
    out: &Sender<Input>,
    state: &State,
    mut value: Value,
    inbox_mark: u64,
) -> Result<()> {
    let own = value["instanceId"] == b.workspace;
    let is_instance_event = own && value["type"] == "instance.event";
    let native = &value["event"];
    let own_session_event = is_instance_event
        && (native["data"]["sessionID"] == b.session
            || native["data"]["form"]["sessionID"] == b.session);
    let moved_away = is_instance_event && session_moved_away(b, native);
    let moved_into_bound = is_instance_event
        && native["type"] == "session.moved"
        && native["data"]["sessionID"] == b.session
        && !moved_away;
    if own_session_event && (native["type"] == "session.deleted" || moved_away) {
        // Closing the signal before any send fences reads and prompts even if the relay inbox is full.
        state.close_placement();
    }
    if own_session_event
        && match native["type"].as_str() {
            Some("session.moved") => moved_away,
            Some(
                "session.deleted"
                | "session.revert.committed"
                | "session.revert.staged"
                | "session.revert.cleared"
                | "session.inbox.cancelled"
                | "session.inbox.delivered"
                | "session.compaction.started"
                | "session.compaction.ended"
                | "session.compaction.failed",
            ) => true,
            _ => false,
        }
    {
        // Bump history_revision before awaiting any channel send so boundary events fence concurrent offers immediately.
        state.bump_history_revision();
    }
    if own && value["type"] == "instance.event" {
        if native["type"] == "session.deleted" && native["data"]["sessionID"] == b.session {
            state.notify_session_deleted();
        }
        children::observe(b, native);
        if let Some(urgent) = native["type"]
            .as_str()
            .and_then(crate::settings::stats::event)
        {
            out.send(Input::Workspace(
                epoch,
                WorkspaceEvent::StatsChanged {
                    workspace_id: b.workspace.clone(),
                    urgent,
                },
            ))
            .await?;
        }
        if (native["data"]["sessionID"] == b.session || native["type"] == "tui.toast.show")
            && let Some(event) = notifications::other_notice(native)
        {
            out.send(Input::Workspace(epoch, event)).await?;
        }
        let root = match native["type"].as_str() {
            Some("server.connected") => Some(None),
            Some("session.permissions") => native["data"]["sessionID"]
                .as_str()
                .filter(|id| crate::history::valid_id(id))
                .map(|id| Some(id.to_owned())),
            _ => None,
        };
        if let Some(root) = root {
            out.send(Input::Workspace(
                epoch,
                WorkspaceEvent::PermissionModeChanged { root },
            ))
            .await?;
        }
    } else if own && value["type"] == "instance.eventStatus" && value["status"] == "connected" {
        b.client.children().invalidate_all(b);
    }
    // A conversation move revokes its reader before any send and relays SessionMoved itself.
    if !moved_away
        && let Some(event) = mission_events::decode(&b.workspace, b.session.is_empty(), value)
    {
        out.send(Input::Workspace(epoch, event)).await?;
    }
    if is_instance_event
        && native["data"]["sessionID"] != b.session
        && crate::content::FamilyChange::tracks(native)
    {
        let native = value["event"].take();
        return Ok(out.send(Input::Native(epoch, 0, 0, native)).await?);
    }
    let catalogues = (own && value["type"] == "instance.event")
        .then(|| match native["type"].as_str() {
            Some("command.updated") => Some(WorkspaceEvent::CommandsChanged),
            Some("agent.updated") => Some(WorkspaceEvent::AgentsChanged),
            Some("skill.updated") => Some(WorkspaceEvent::MentionsChanged),
            Some("config.updated" | "plugin.updated" | "models-dev.refreshed") => {
                Some(WorkspaceEvent::ComposerCataloguesChanged)
            }
            _ => None,
        })
        .flatten();
    if let Some(event) = catalogues {
        out.send(Input::Workspace(epoch, event)).await?;
    }
    if own && value["type"] == "instance.event" {
        match native["type"].as_str() {
            Some(crate::session_goal::CHANGED_EVENT)
                if b.client.supports(crate::session_goal::CAPABILITY) =>
            {
                if let Some(sid) = native["data"]["sessionID"]
                    .as_str()
                    .filter(|sid| crate::session_goal::valid_session(sid))
                {
                    let is_active_session = sid == b.session;
                    if !(is_active_session && moved_away) {
                        let snapshot = if is_active_session {
                            if b.session_directory
                                .as_ref()
                                .is_some_and(|dir| native["location"]["directory"] == dir.as_str())
                                && native["location"].get("workspaceID").is_none()
                            {
                                crate::session_goal::goal_snapshot(native["data"].get("goal"))
                            } else {
                                crate::session_goal::Snapshot::Unavailable
                            }
                        } else if native["location"].get("workspaceID").is_none() {
                            crate::session_goal::goal_snapshot(native["data"].get("goal"))
                        } else {
                            crate::session_goal::Snapshot::Unavailable
                        };
                        out.send(Input::Workspace(
                            epoch,
                            WorkspaceEvent::SessionGoalChanged {
                                workspace_id: b.workspace.clone(),
                                session_id: sid.to_owned(),
                                snapshot,
                            },
                        ))
                        .await?;
                    }
                }
            }
            Some("plugin.updated") => {
                let directory = native["location"]["directory"]
                    .as_str()
                    .filter(|p| crate::absolute_server_path(p))
                    .map(str::to_owned);
                out.send(Input::Workspace(
                    epoch,
                    WorkspaceEvent::PluginsChanged {
                        workspace_id: Some(b.workspace.clone()),
                        directory,
                    },
                ))
                .await?;
            }
            Some("config.updated") => {
                out.send(Input::Workspace(
                    epoch,
                    WorkspaceEvent::PluginsChanged {
                        workspace_id: Some(b.workspace.clone()),
                        directory: None,
                    },
                ))
                .await?;
                out.send(Input::Workspace(
                    epoch,
                    WorkspaceEvent::McpStatusChanged {
                        workspace_id: Some(b.workspace.clone()),
                    },
                ))
                .await?;
            }
            Some(
                "mcp.status.changed"
                | "mcp.resources.changed"
                | "integration.updated"
                | "credential.updated"
                | "credential.switched",
            ) => {
                out.send(Input::Workspace(
                    epoch,
                    WorkspaceEvent::McpStatusChanged {
                        workspace_id: Some(b.workspace.clone()),
                    },
                ))
                .await?;
            }
            Some("shell.exited") => {
                out.send(Input::Workspace(
                    epoch,
                    WorkspaceEvent::ShellExited {
                        workspace_id: b.workspace.clone(),
                    },
                ))
                .await?;
            }
            Some(crate::session_jobs::UPDATED_EVENT) => {
                if let Some(sid) = crate::session_jobs::invalidated_session_id(native)
                    && !(sid == b.session && moved_away)
                {
                    out.send(Input::Workspace(
                        epoch,
                        WorkspaceEvent::SessionJobsChanged {
                            workspace_id: b.workspace.clone(),
                            session_id: sid.to_owned(),
                        },
                    ))
                    .await?;
                }
            }
            _ => {}
        }
    }
    if own
        && value["type"] == "instance.event"
        && matches!(
            native["type"].as_str(),
            Some("vcs.branch.updated" | "worktree.updated")
        )
    {
        out.send(Input::Workspace(
            epoch,
            WorkspaceEvent::WorktreesChanged {
                workspace_id: b.workspace.clone(),
            },
        ))
        .await?;
    } else if own && value["type"] == "instance.event" && native["type"] == "filesystem.changed" {
        out.send(Input::Workspace(
            epoch,
            WorkspaceEvent::NativeFilesystemChanged {
                workspace_id: b.workspace.clone(),
            },
        ))
        .await?;
    } else if own && value["type"] == "instance.eventStatus" {
        let ready = value["status"] == "connected";
        let apply_ready = ready && inbox_mark >= state.disconnect_mark.load(SeqCst);
        let was_ready = if ready {
            if apply_ready {
                state.upstream.swap(true, SeqCst)
            } else {
                state.upstream.load(SeqCst)
            }
        } else {
            state.upstream.swap(false, SeqCst)
        };
        if (ready && apply_ready != was_ready) || (!ready && was_ready) {
            state.bump_history_revision();
        }
        if !ready || apply_ready {
            state.opencode_status(ready);
        }
        if apply_ready && !was_ready {
            out.send(Input::Workspace(
                epoch,
                WorkspaceEvent::ComposerCataloguesChanged,
            ))
            .await?;
            out.send(Input::Workspace(
                epoch,
                WorkspaceEvent::ProvidersChanged {
                    workspace_id: b.workspace.clone(),
                },
            ))
            .await?;
        }
        let version = state.bump_version();
        out.send(if ready {
            Input::Available(epoch, version, inbox_mark)
        } else {
            Input::Unavailable(epoch, inbox_mark)
        })
        .await?;
    } else if is_instance_event
        && native["type"] == "session.synthetic"
        && native["data"]["sessionID"] == b.session
    {
        let version = state.bump_version();
        if native["data"]["text"]
            .as_str()
            .is_some_and(|t| t.len() <= 256 * 1024)
        {
            let native = value["event"].take();
            out.send(Input::Native(epoch, version, 0, native)).await?;
        } else {
            out.send(Input::Hint(epoch, version, 0)).await?;
        }
    } else if is_instance_event
        && !matches!(
            native["type"].as_str(),
            Some(
                "session.created"
                    | "session.forked"
                    | "session.renamed"
                    | "session.archived"
                    | "session.unarchived"
                    | "session.permissions"
                    | "worktree.updated"
            )
        )
        && (native["data"]["sessionID"] == b.session
            || native["data"]["form"]["sessionID"] == b.session
            || (native["type"] == "form.created"
                && native["data"]["form"]["sessionID"] == "global")
            || (matches!(
                native["type"].as_str(),
                Some("form.replied" | "form.cancelled")
            ) && native["data"]["sessionID"] == "global")
            || native["type"] == "server.connected")
    {
        let attention = crate::history::valid_id(&b.session)
            .then(|| session_attention(&value["event"], &b.session))
            .flatten();
        if let Some(event) = attention {
            if matches!(event, WorkspaceEvent::SessionRequest { .. }) {
                state.bump_interruption_revision();
            }
            out.send(Input::Workspace(epoch, event)).await?;
        }
        if moved_into_bound {
            state.inbox.advance_applied(inbox_mark);
            return Ok(());
        }
        let version = state.bump_version();
        let native_kind = value["event"]["type"].as_str();
        if native_kind.is_some_and(|kind| kind.starts_with("session.execution.")) {
            state.execution_revision.fetch_add(1, SeqCst);
        }
        if matches!(
            native_kind,
            Some("session.moved" | "session.deleted" | "session.revert.committed")
        ) {
            state.bump_history_revision();
        }
        // Before queuing it, or the reader could take it and still sit out the wait. A read which
        // starts in between is stamped with this version: it is not sent again if it caught up.
        if native_kind == Some("server.connected") {
            state.greeted();
        }
        let native = value["event"].take();
        out.send(Input::Native(epoch, version, inbox_mark, native))
            .await?;
    } else if is_instance_event
        && native["data"]["sessionID"]
            .as_str()
            .or_else(|| native["data"]["form"]["sessionID"].as_str())
            .is_none_or(|sid| sid != b.session)
        && (crate::content::FamilyChange::tracks(native)
            || matches!(
                native["type"].as_str(),
                Some(
                    "permission.asked"
                        | "permission.replied"
                        | "form.created"
                        | "form.replied"
                        | "form.cancelled"
                )
            ))
    {
        let native = value["event"].take();
        out.send(Input::Native(epoch, 0, 0, native)).await?;
    }
    Ok(())
}
