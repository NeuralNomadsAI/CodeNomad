use super::super::{SeqCst, notifications, routing, session_attention};
use super::signals::{Signals, mark_changes, mark_session_changes};
use super::{AttentionHint, QuotaWaits, SessionActivityKind};
use crate::{history::valid_id, transport::WorkspaceEvent};
use serde::Deserialize;
use serde_json::Value;

impl Signals {
    pub(in crate::stream) fn observe(&self, frame: &Value) {
        let workspace_event = routing::parse_detached_workspace_event(frame).is_some_and(|event| {
            match event {
                WorkspaceEvent::Stopped {
                    workspace_id,
                    deleted,
                    temporary_retained,
                } => {
                    let mut stopped = self.workspace_stopped.lock().unwrap();
                    if stopped.len() < 128 || stopped.contains_key(&workspace_id) {
                        stopped.insert(workspace_id, (deleted, temporary_retained));
                    } else {
                        self.workspace_overflow.store(true, SeqCst);
                    }
                }
                WorkspaceEvent::TemporaryChanged { folders } => {
                    *self.temporary_folders.lock().unwrap() = Some(folders);
                }
                other => {
                    if self.workspace_events.lock().unwrap().push(other) {
                        self.workspace_overflow.store(true, SeqCst);
                    }
                }
            }
            true
        });
        let session_moved = frame["type"] == "instance.event"
            && frame["event"]["type"] == "session.moved"
            && frame["instanceId"]
                .as_str()
                .filter(|id| valid_id(id))
                .is_some_and(|id| {
                    let ses = frame["event"]["data"]["sessionID"]
                        .as_str()
                        .filter(|s| valid_id(s))
                        .or_else(|| {
                            frame["event"]["data"]["id"]
                                .as_str()
                                .filter(|s| valid_id(s))
                        })
                        .unwrap_or("");
                    self.mark_provider_move(id, ses) | self.mark(&self.providers, Some(id))
                });
        let account_config_changed = frame["type"] == "storage.configChanged"
            && matches!(frame["owner"].as_str(), Some("providerAccounts" | "*"))
            && self.mark(&self.providers, None);
        let favorites_changed = frame["type"] == "storage.stateChanged"
            && matches!(frame["owner"].as_str(), Some("sessionFavorites" | "*"))
            && !self.session_favorites.swap(true, SeqCst);
        let ui_changed = frame["type"] == "storage.stateChanged"
            && matches!(frame["owner"].as_str(), Some("ui" | "*"))
            && !self.ui_state.swap(true, SeqCst);
        let quota_changed = frame["type"] == "storage.stateChanged"
            && frame["owner"] == "quotaWaits"
            && QuotaWaits::deserialize(&frame["value"])
                .map(|waits| *self.quota_waits.lock().unwrap() = (waits, true))
                .is_ok();
        let provider_changed = crate::settings::provider_change(frame).is_some_and(|id| {
            let mut marked = self.mark(&self.providers, Some(id));
            if frame["type"] == "instance.eventStatus"
                || (frame["type"] == "instance.event"
                    && frame["event"]["type"] == "server.connected")
            {
                marked |= self.mark(&self.provider_locations, Some(id));
            }
            marked
        }) | (frame["type"] == "instance.eventStatus"
            && frame["instanceId"]
                .as_str()
                .filter(|id| valid_id(id))
                .is_some_and(|id| self.mark(&self.provider_locations, Some(id))))
            | session_moved
            | account_config_changed;
        let mission_catalog_changed = crate::settings::mission_catalog_change(frame)
            .is_some_and(|id| self.mark(&self.mission_catalog, Some(id)));
        let integration_changed = match crate::settings::integrations::change_event(frame) {
            Some((ws, None)) => self.mark(&self.integrations, Some(ws)),
            Some((ws, Some(ses))) => mark_session_changes(
                &mut self.integration_sessions.lock().unwrap(),
                Some((ws, ses)),
            ),
            None => false,
        };
        let kind = frame["type"].as_str();
        let workspace = if routing::uses_workspace_id(kind) {
            &frame["workspaceId"]
        } else {
            &frame["instanceId"]
        };
        let Some(id) = workspace.as_str().filter(|id| valid_id(id)) else {
            if workspace_event
                || provider_changed
                || mission_catalog_changed
                || integration_changed
                || favorites_changed
                || ui_changed
                || quota_changed
            {
                (self.wake)();
            }
            return;
        };
        let stopped = kind == Some("workspace.stopped") && self.mark(&self.stopped, Some(id));
        let stats = match kind {
            Some("instance.event") => frame["event"]["type"]
                .as_str()
                .and_then(crate::settings::stats::event)
                .is_some_and(|urgent| {
                    mark_changes(
                        &mut self.stats.lock().unwrap().hints[usize::from(!urgent)],
                        Some(id),
                    )
                }),
            Some("instance.eventStatus") => {
                let mut stats = self.stats.lock().unwrap();
                let state = (frame["status"] == "connected", frame["generation"].as_u64());
                let prev = stats.status.get(id).copied();
                if !stats.status.contains_key(id) && stats.status.len() >= 128 {
                    stats.status.clear();
                }
                let changed = stats.status.insert(id.to_owned(), state) != Some(state);
                drop(stats);
                if !state.0 || prev.is_some_and(|(was_connected, g)| !was_connected || g != state.1)
                {
                    self.push_session_activity(
                        id,
                        "",
                        SessionActivityKind::Reconnect { connected: state.0 },
                        None,
                        None,
                    );
                }
                changed
            }
            Some("workspace.stopped") => {
                self.push_session_activity(id, "", SessionActivityKind::ResetWorkspace, None, None);
                self.stats.lock().unwrap().status.remove(id).is_some()
            }
            _ => false,
        };
        let attention =
            kind == Some("instance.event") && self.observe_attention(id, &frame["event"]);
        let activity =
            kind == Some("instance.event") && self.observe_session_activity(id, &frame["event"]);
        let invalidates = match kind {
            Some("workspace.worktreesChanged" | "workspace.stopped") => true,
            Some("instance.eventStatus") => frame["status"] == "connected",
            Some("instance.event") => matches!(
                frame["event"]["type"].as_str(),
                Some(
                    "server.connected"
                        | "session.created"
                        | "session.forked"
                        | "session.renamed"
                        | "session.archived"
                        | "session.unarchived"
                        | "session.moved"
                        | "session.deleted"
                        | "worktree.updated"
                )
            ),
            _ => false,
        };
        if (invalidates && self.mark(&self.pending, Some(id)))
            | provider_changed
            | mission_catalog_changed
            | integration_changed
            | favorites_changed
            | ui_changed
            | quota_changed
            | workspace_event
            | stopped
            | attention
            | activity
            | stats
        {
            (self.wake)();
        }
    }

    fn observe_attention(&self, workspace: &str, event: &Value) -> bool {
        let data = &event["data"];
        let session = if event["type"] == "form.created" {
            &data["form"]["sessionID"]
        } else {
            &data["sessionID"]
        };
        let other = notifications::other_notice(event);
        let Some(session) = session
            .as_str()
            .filter(|id| valid_id(id))
            .or_else(|| matches!(other, Some(WorkspaceEvent::OpenCodeNotice { .. })).then_some(""))
        else {
            return false;
        };
        let Some(event) = other.or_else(|| session_attention(event, session)) else {
            return false;
        };
        let mut pending = self.attention.lock().unwrap();
        if pending.len() >= 128 {
            pending.pop_front();
        }
        pending.push_back(AttentionHint {
            workspace: workspace.into(),
            session: session.into(),
            event,
        });
        true
    }
}
