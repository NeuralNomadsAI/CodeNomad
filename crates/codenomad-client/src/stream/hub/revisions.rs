//! Workspace/session location revisions, upstream health, fences, and window watches.

use super::super::Backend;
#[cfg(all(test, not(target_arch = "wasm32")))]
use super::classify::route_instance_event;
use super::{Hub, classify::InstanceEventRoute, shared::Phase};
use std::collections::{HashMap, HashSet};

pub(super) const MAX_TRACKED_LOCATIONS: usize = 1024;

#[derive(Default)]
pub(super) struct LocationRevisions {
    workspace: HashMap<String, u64>,
    session: HashMap<(String, String), u64>,
    history: HashMap<(String, String), u64>,
    history_overflow: u64,
    placement_workspace: HashMap<String, u64>,
    placement_gap: u64,
    /// Workspace moves and stops only: a lost connection bumps the placement without them.
    moved_workspace: HashMap<String, u64>,
    moved_overflow: u64,
    overflow: u64,
    upstream_unhealthy: HashSet<String>,
    upstream_verified_healthy: HashSet<String>,
    overflow_unhealthy: bool,
    /// The staged undo of each conversation known to have, or to have had, one.
    undo: HashMap<(String, String), (u64, Option<String>)>,
    /// Orders reads, events and commands: what a read says yields to whatever came after it.
    undo_mark: u64,
    /// The history identity each session read gave, and the revisions it was asked under.
    proofs: HashMap<(String, String), ([u64; 4], String)>,
}

impl LocationRevisions {
    fn put_undo(&mut self, key: (String, String), mark: u64, boundary: Option<&str>) {
        if self.undo.len() >= MAX_TRACKED_LOCATIONS && !self.undo.contains_key(&key) {
            // Conversations without an undo make room first.
            self.undo.retain(|_, (_, staged)| staged.is_some());
        }
        if self.undo.len() < MAX_TRACKED_LOCATIONS || self.undo.contains_key(&key) {
            self.undo.insert(key, (mark, boundary.map(str::to_owned)));
        }
    }
}

impl Hub {
    /// Numbers a read of the session before it is sent.
    pub(crate) fn begin_undo_read(&self) -> u64 {
        let mut rev = self.location_revisions.lock().unwrap();
        rev.undo_mark += 1;
        rev.undo_mark
    }

    /// An event or a command of this client says where the undo is staged now.
    pub(crate) fn note_undo(&self, workspace: &str, session: &str, boundary: Option<&str>) {
        let mut rev = self.location_revisions.lock().unwrap();
        rev.undo_mark += 1;
        let mark = rev.undo_mark;
        rev.put_undo((workspace.to_owned(), session.to_owned()), mark, boundary);
    }

    /// What the read numbered `mark` says of the session's undo.
    pub(crate) fn note_read_undo(
        &self,
        workspace: &str,
        session: &str,
        boundary: Option<&str>,
        mark: u64,
    ) {
        let mut rev = self.location_revisions.lock().unwrap();
        let key = (workspace.to_owned(), session.to_owned());
        let known = rev.undo.get(&key).map(|(at, _)| *at);
        if known.is_some_and(|at| at > mark) {
            return;
        }
        // "No undo" is kept too, so that an older read cannot bring one back.
        if boundary.is_some() || known.is_some() {
            rev.put_undo(key, mark, boundary);
        }
    }

    pub(crate) fn undo_boundary(&self, workspace: &str, session: &str) -> Option<String> {
        let rev = self.location_revisions.lock().unwrap();
        rev.undo
            .get(&(workspace.into(), session.into()))
            .and_then(|(_, boundary)| boundary.clone())
    }

    pub(crate) fn note_read_proof(
        &self,
        workspace: &str,
        session: &str,
        asked: [u64; 4],
        stamp: &str,
    ) {
        let mut rev = self.location_revisions.lock().unwrap();
        // Asked for as soon as the read binds: an older one is not missed.
        if rev.proofs.len() >= MAX_TRACKED_LOCATIONS {
            rev.proofs.clear();
        }
        let key = (workspace.to_owned(), session.to_owned());
        rev.proofs.insert(key, (asked, stamp.to_owned()));
    }

    pub(crate) fn read_proof(&self, workspace: &str, session: &str) -> Option<([u64; 4], String)> {
        let rev = self.location_revisions.lock().unwrap();
        rev.proofs.get(&(workspace.into(), session.into())).cloned()
    }

    pub(super) fn note_undo_event(&self, data: &str) {
        if !data.contains("session.revert.") {
            return;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(data) else {
            return;
        };
        let native = &value["event"];
        let boundary = match native["type"].as_str() {
            Some("session.revert.staged") => native["data"]["revert"]["messageID"].as_str(),
            Some("session.revert.cleared" | "session.revert.committed") => None,
            _ => return,
        };
        if value["type"] == "instance.event"
            && let Some(workspace) = value["instanceId"].as_str()
            && let Some(session) = native["data"]["sessionID"].as_str()
        {
            self.note_undo(workspace, session, boundary);
        }
    }

    pub(crate) fn subscribe_fence(&self) -> crate::Receiver<()> {
        self.fence_watch.subscribe()
    }

    pub(crate) fn notify_fence(&self) {
        self.fence_watch.notify();
    }

    pub(crate) fn watch_window(&self, workspace: &str, session: &str) -> crate::Receiver<()> {
        let (send, receive) = crate::bounded(1);
        let mut watches = self.window_watches.lock().unwrap();
        watches.retain(|(_, _, watch)| !watch.is_closed());
        watches.push((workspace.to_owned(), session.to_owned(), send));
        receive
    }

    pub(crate) fn watch_live_window(&self, backend: &Backend) -> Option<crate::Receiver<()>> {
        let streams = self.streams.lock().unwrap();
        let entry = streams.get(&backend.base).filter(|entry| entry.active)?;
        let inner = entry.stream.inner.lock().unwrap();
        if inner.phase != Phase::Open
            || !inner.replays.contains_key(&backend.workspace)
            || !self.workspace_upstream_healthy(&backend.workspace)
        {
            return None;
        }
        Some(self.watch_window(&backend.workspace, &backend.session))
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn note_window_change(&self, data: &str) {
        self.note_window_change_routed(data, route_instance_event("message", data).as_ref());
    }

    pub(super) fn note_window_change_routed(
        &self,
        data: &str,
        route: Option<&InstanceEventRoute<'_>>,
    ) {
        let mut watches = self.window_watches.lock().unwrap();
        watches.retain(|(_, _, watch)| !watch.is_closed());
        if watches.is_empty() {
            return;
        }
        if let Some(route) = route {
            if matches!(
                route.native_kind.as_deref(),
                Some(
                    "session.renamed"
                        | "session.archived"
                        | "session.unarchived"
                        | "session.usage.updated"
                        | "session.permissions"
                        | "session.model.selected"
                        | "session.agent.selected"
                )
            ) {
                return;
            }
            let is_connected = route.native_kind.as_deref() == Some("server.connected");
            watches.retain(|(workspace, session, watch)| {
                !watch.is_closed()
                    && !(route.workspace.as_deref() == Some(workspace.as_str())
                        && (is_connected || route.session.as_deref() == Some(session.as_str())))
            });
            return;
        }
        if !data.contains("\"session.")
            && !data.contains("\"server.connected\"")
            && !data.contains("\"message.")
            && !data.contains("\\u")
        {
            return;
        }
        if !watches.iter().any(|(_, session, _)| data.contains(session))
            && !data.contains("\"server.connected\"")
            && !data.contains("\\u")
        {
            return;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(data) else {
            return;
        };
        let native = &value["event"];
        if value["type"] != "instance.event"
            || matches!(
                native["type"].as_str(),
                Some(
                    "session.renamed"
                        | "session.archived"
                        | "session.unarchived"
                        | "session.usage.updated"
                        | "session.permissions"
                        | "session.model.selected"
                        | "session.agent.selected"
                )
            )
        {
            return;
        }
        watches.retain(|(workspace, session, watch)| {
            !watch.is_closed()
                && !(value["instanceId"] == workspace.as_str()
                    && (native["type"] == "server.connected"
                        || native["data"]["sessionID"] == session.as_str()))
        });
    }

    pub(super) fn note_history_gap(&self) {
        let mut rev = self.location_revisions.lock().unwrap();
        // A skipped frame can carry a session move as well as a history change.
        rev.overflow = rev.overflow.wrapping_add(1);
        rev.placement_gap = rev.placement_gap.wrapping_add(1);
        drop(rev);
        self.window_watches.lock().unwrap().clear();
        self.fence_watch.notify();
    }

    pub(super) fn note_history_change(&self, workspace: &str, session: &str) {
        let mut rev = self.location_revisions.lock().unwrap();
        let key = (workspace.to_owned(), session.to_owned());
        if let Some(mark) = rev.history.get_mut(&key) {
            *mark = mark.wrapping_add(1);
        } else if rev.history.len() < MAX_TRACKED_LOCATIONS {
            rev.history.insert(key, 1);
        } else {
            rev.history_overflow = rev.history_overflow.wrapping_add(1);
        }
        drop(rev);
        self.revoke_windows(workspace, Some(session));
    }

    fn revoke_windows(&self, workspace: &str, session: Option<&str>) {
        self.window_watches
            .lock()
            .unwrap()
            .retain(|(ws, id, _)| ws != workspace || session.is_some_and(|session| id != session));
        self.fence_watch.notify();
    }

    pub(crate) fn history_revision(&self, workspace: &str, session: &str) -> u64 {
        let rev = self.location_revisions.lock().unwrap();
        rev.history_overflow.wrapping_add(
            rev.history
                .get(&(workspace.into(), session.into()))
                .copied()
                .unwrap_or(0),
        )
    }

    pub(crate) fn placement_revision(&self, workspace: &str, session: &str) -> u64 {
        let rev = self.location_revisions.lock().unwrap();
        rev.placement_gap
            .wrapping_add(rev.placement_workspace.get(workspace).copied().unwrap_or(0))
            .wrapping_add(
                rev.session
                    .get(&(workspace.into(), session.into()))
                    .copied()
                    .unwrap_or(0),
            )
    }

    fn bump_workspace_placement(rev: &mut LocationRevisions, workspace: &str) {
        if let Some(entry) = rev.placement_workspace.get_mut(workspace) {
            *entry = entry.wrapping_add(1);
        } else if rev.placement_workspace.len() < MAX_TRACKED_LOCATIONS {
            rev.placement_workspace.insert(workspace.into(), 1);
        } else {
            rev.placement_gap = rev.placement_gap.wrapping_add(1);
        }
    }

    fn bump_workspace_move(rev: &mut LocationRevisions, workspace: &str) {
        if let Some(entry) = rev.moved_workspace.get_mut(workspace) {
            *entry = entry.wrapping_add(1);
        } else if rev.moved_workspace.len() < MAX_TRACKED_LOCATIONS {
            rev.moved_workspace.insert(workspace.into(), 1);
        } else {
            rev.moved_overflow = rev.moved_overflow.wrapping_add(1);
        }
    }

    /// Changes when the conversation moved or its workspace stopped, never on a lost connection.
    pub(crate) fn move_revision(&self, workspace: &str, session: &str) -> u64 {
        let rev = self.location_revisions.lock().unwrap();
        rev.moved_overflow
            .wrapping_add(rev.moved_workspace.get(workspace).copied().unwrap_or(0))
            .wrapping_add(
                rev.session
                    .get(&(workspace.into(), session.into()))
                    .copied()
                    .unwrap_or(0),
            )
    }

    fn bump_workspace_revision(rev: &mut LocationRevisions, workspace: &str) {
        if let Some(entry) = rev.workspace.get_mut(workspace) {
            *entry = entry.wrapping_add(1);
        } else if rev.workspace.len() < MAX_TRACKED_LOCATIONS {
            rev.workspace.insert(workspace.to_owned(), 1);
        } else {
            rev.overflow = rev.overflow.wrapping_add(1);
        }
    }

    pub(crate) fn note_workspace_location_change(&self, workspace: &str) {
        let mut rev = self.location_revisions.lock().unwrap();
        Self::bump_workspace_revision(&mut rev, workspace);
        Self::bump_workspace_placement(&mut rev, workspace);
        Self::bump_workspace_move(&mut rev, workspace);
        drop(rev);
        self.revoke_windows(workspace, None);
    }

    pub(crate) fn note_workspace_stopped(&self, workspace: &str) {
        let mut rev = self.location_revisions.lock().unwrap();
        Self::bump_workspace_revision(&mut rev, workspace);
        Self::bump_workspace_placement(&mut rev, workspace);
        Self::bump_workspace_move(&mut rev, workspace);
        rev.upstream_unhealthy.remove(workspace);
        rev.upstream_verified_healthy.remove(workspace);
        drop(rev);
        self.revoke_windows(workspace, None);
    }

    pub(crate) fn note_workspace_upstream_status(&self, workspace: &str, connected: bool) {
        let mut rev = self.location_revisions.lock().unwrap();
        Self::bump_workspace_revision(&mut rev, workspace);
        if connected {
            rev.upstream_unhealthy.remove(workspace);
            if rev.overflow_unhealthy {
                if rev.upstream_verified_healthy.len() >= MAX_TRACKED_LOCATIONS
                    && !rev.upstream_verified_healthy.contains(workspace)
                {
                    rev.upstream_verified_healthy.clear();
                }
                rev.upstream_verified_healthy.insert(workspace.to_owned());
            }
        } else {
            Self::bump_workspace_placement(&mut rev, workspace);
            rev.upstream_verified_healthy.remove(workspace);
            if rev.upstream_unhealthy.len() < MAX_TRACKED_LOCATIONS {
                rev.upstream_unhealthy.insert(workspace.to_owned());
            } else if !rev.upstream_unhealthy.contains(workspace) {
                rev.overflow_unhealthy = true;
            }
            drop(rev);
            self.revoke_windows(workspace, None);
        }
    }

    fn workspace_healthy_locked(rev: &LocationRevisions, workspace: &str) -> bool {
        if rev.upstream_unhealthy.contains(workspace) {
            return false;
        }
        if rev.overflow_unhealthy {
            return rev.upstream_verified_healthy.contains(workspace);
        }
        true
    }

    fn location_revision_locked(
        rev: &LocationRevisions,
        workspace: &str,
        session: Option<&str>,
    ) -> u64 {
        let ws = rev.workspace.get(workspace).copied().unwrap_or(0);
        let ses = session
            .and_then(|s| {
                rev.session
                    .get(&(workspace.to_owned(), s.to_owned()))
                    .copied()
            })
            .unwrap_or(0);
        rev.overflow.wrapping_add(ws).wrapping_add(ses)
    }

    pub(crate) fn workspace_upstream_healthy(&self, workspace: &str) -> bool {
        let rev = self.location_revisions.lock().unwrap();
        Self::workspace_healthy_locked(&rev, workspace)
    }

    pub(crate) fn note_session_location_change(&self, workspace: &str, session: &str) {
        if session.is_empty() {
            self.note_workspace_location_change(workspace);
            return;
        }
        let mut rev = self.location_revisions.lock().unwrap();
        let key = (workspace.to_owned(), session.to_owned());
        if let Some(entry) = rev.session.get_mut(&key) {
            *entry = entry.wrapping_add(1);
        } else if rev.session.len() < MAX_TRACKED_LOCATIONS {
            rev.session.insert(key, 1);
        } else {
            rev.overflow = rev.overflow.wrapping_add(1);
            rev.placement_gap = rev.placement_gap.wrapping_add(1);
            rev.moved_overflow = rev.moved_overflow.wrapping_add(1);
        }
        drop(rev);
        self.revoke_windows(workspace, Some(session));
    }

    pub(crate) fn location_revision(&self, workspace: &str, session: Option<&str>) -> u64 {
        let rev = self.location_revisions.lock().unwrap();
        Self::location_revision_locked(&rev, workspace, session)
    }

    pub(crate) fn location_state(&self, workspace: &str, session: Option<&str>) -> (u64, bool) {
        let rev = self.location_revisions.lock().unwrap();
        (
            Self::location_revision_locked(&rev, workspace, session),
            Self::workspace_healthy_locked(&rev, workspace),
        )
    }
}
