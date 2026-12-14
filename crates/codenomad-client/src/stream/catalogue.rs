use super::{Backend, Duration, Input, SeqCst, State, runtime, start};
use crate::{Wake, bounded, history::valid_id, transport::WorkspaceEvent};
use serde_json::Value;
use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, Mutex, atomic::AtomicU64},
};

/// Orders pending-queue reads against native hints received on a separate lane.
pub fn pending_observation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, SeqCst)
}

pub struct AttentionHint {
    pub workspace: String,
    pub session: String,
    pub event: WorkspaceEvent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionActivityKind {
    Working,
    Compacting,
    Idle,
    Interrupted,
    PermissionAsked(String),
    PermissionReplied(String),
    FormCreated(String),
    FormResolved(String),
    Retrying {
        next_ms: u64,
        attempt: u32,
        message: String,
    },
    ChildCreated {
        parent_id: String,
        title: String,
        updated: u64,
    },
    Renamed(String),
    Deleted,
    Moved,
    Archived,
    Unarchived,
    Reconnect,
    ActivityOverflow,
    ResetWorkspace,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionActivityHint {
    pub workspace: String,
    /// Empty for workspace signals and forms without a session owner.
    pub session: String,
    pub kind: SessionActivityKind,
    pub observed: u64,
    pub directory: Option<String>,
}

#[derive(Default)]
pub enum CatalogueChanges {
    #[default]
    None,
    Workspaces(HashSet<String>),
    All,
}

#[derive(Default)]
pub enum ProviderMoves {
    #[default]
    None,
    Sessions(Vec<(String, String)>),
    All,
}

#[derive(Default)]
pub enum SessionCatalogueChanges {
    #[default]
    None,
    Sessions(HashSet<(String, String)>),
    All,
}

const MAX_WORKSPACE_EVENTS: usize = 256;
const MAX_WORKSPACE_EVENT_BYTES: usize = 512 * 1024;

#[derive(Default)]
struct WorkspaceEventQueue {
    events: VecDeque<(WorkspaceEvent, usize)>,
    bytes: usize,
}

impl WorkspaceEventQueue {
    fn clear(&mut self) {
        self.events.clear();
        self.bytes = 0;
    }

    fn push(&mut self, event: WorkspaceEvent) -> bool {
        let size = workspace_event_bytes(&event);
        if size > MAX_WORKSPACE_EVENT_BYTES {
            return true;
        }
        let mut overflow = false;
        while self.events.len() >= MAX_WORKSPACE_EVENTS
            || self.bytes.saturating_add(size) > MAX_WORKSPACE_EVENT_BYTES
        {
            let Some((_, dropped)) = self.events.pop_front() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(dropped);
            overflow = true;
        }
        self.bytes = self.bytes.saturating_add(size);
        self.events.push_back((event, size));
        overflow
    }

    fn drain(&mut self) -> impl Iterator<Item = WorkspaceEvent> + '_ {
        self.bytes = 0;
        self.events.drain(..).map(|(event, _)| event)
    }
}

fn workspace_event_bytes(event: &WorkspaceEvent) -> usize {
    match event {
        WorkspaceEvent::FilesChanged {
            workspace_id,
            changes,
        } => changes.iter().fold(workspace_id.len() + 64, |acc, change| {
            acc.saturating_add(change.directory.len())
                .saturating_add(change.path.len())
                .saturating_add(64)
        }),
        WorkspaceEvent::NativeFilesystemChanged { workspace_id }
        | WorkspaceEvent::WorktreesChanged { workspace_id }
        | WorkspaceEvent::ShellExited { workspace_id }
        | WorkspaceEvent::Stopped { workspace_id, .. } => workspace_id.len() + 64,
        WorkspaceEvent::IntegrationsChanged {
            workspace_id,
            directory,
            ..
        } => workspace_id.len() + directory.as_ref().map_or(0, String::len) + 64,
        WorkspaceEvent::TemporaryChanged { folders } => folders
            .iter()
            .fold(64usize, |acc, folder| acc.saturating_add(folder.len() + 32)),
        WorkspaceEvent::SessionGoalChanged {
            workspace_id,
            session_id,
            snapshot,
        } => {
            let goal_bytes = match snapshot {
                crate::session_goal::Snapshot::Goal(Some(goal)) => {
                    goal.id.len()
                        + goal.objective.len()
                        + goal.reason.as_ref().map_or(0, String::len)
                }
                _ => 0,
            };
            workspace_id
                .len()
                .saturating_add(session_id.len())
                .saturating_add(goal_bytes)
                .saturating_add(64)
        }
        _ => 64,
    }
}

pub(super) struct Signals {
    pending: Mutex<CatalogueChanges>,
    providers: Mutex<CatalogueChanges>,
    provider_locations: Mutex<CatalogueChanges>,
    provider_moves: Mutex<ProviderMoves>,
    mission_catalog: Mutex<CatalogueChanges>,
    integrations: Mutex<CatalogueChanges>,
    integration_sessions: Mutex<SessionCatalogueChanges>,
    stopped: Mutex<CatalogueChanges>,
    stats: Mutex<StatsChanges>,
    attention: Mutex<VecDeque<AttentionHint>>,
    session_activity: Mutex<(VecDeque<SessionActivityHint>, bool)>,
    workspace_events: Mutex<WorkspaceEventQueue>,
    workspace_stopped: Mutex<std::collections::HashMap<String, (bool, bool)>>,
    temporary_folders: Mutex<Option<Vec<String>>>,
    workspace_overflow: std::sync::atomic::AtomicBool,
    session_favorites: std::sync::atomic::AtomicBool,
    ui_state: std::sync::atomic::AtomicBool,
    disconnect_notice: std::sync::atomic::AtomicBool,
    authentication_required: std::sync::atomic::AtomicBool,
    wake: Wake,
    generation: std::sync::atomic::AtomicU64,
    workspace_generation: std::sync::atomic::AtomicU64,
}

#[derive(Default)]
struct StatsChanges {
    hints: [CatalogueChanges; 2],
    status: std::collections::HashMap<String, (bool, Option<u64>)>,
}

impl Signals {
    pub(super) fn invalidate_all(&self) {
        let workspace = !self.workspace_overflow.swap(true, SeqCst);
        let favorites = !self.session_favorites.swap(true, SeqCst);
        let ui_state = !self.ui_state.swap(true, SeqCst);
        if self.mark(&self.pending, None)
            | self.mark(&self.providers, None)
            | self.mark(&self.provider_locations, None)
            | self.mark(&self.mission_catalog, None)
            | self.mark(&self.integrations, None)
            | mark_session_changes(&mut self.integration_sessions.lock().unwrap(), None)
            | workspace
            | favorites
            | ui_state
        {
            (self.wake)();
        }
    }

    pub(super) fn reconnected(&self) {
        self.mark(&self.pending, None);
        self.mark(&self.providers, None);
        self.mark(&self.provider_locations, None);
        self.mark(&self.mission_catalog, None);
        self.mark(&self.integrations, None);
        mark_session_changes(&mut self.integration_sessions.lock().unwrap(), None);
        self.session_favorites.store(true, SeqCst);
        self.ui_state.store(true, SeqCst);
        self.generation.fetch_add(1, SeqCst);
        let _ = self
            .workspace_generation
            .try_update(SeqCst, SeqCst, |generation| {
                Some(if generation % 2 == 0 {
                    generation + 1
                } else {
                    generation + 2
                })
            });
        (self.wake)();
    }

    fn disconnected(&self) {
        self.attention.lock().unwrap().clear();
        let mut activity = self.session_activity.lock().unwrap();
        activity.0.clear();
        activity.1 = false;
        drop(activity);
        self.workspace_events.lock().unwrap().clear();
        *self.temporary_folders.lock().unwrap() = None;
        *self.stats.lock().unwrap() = StatsChanges::default();
        let gen_changed = self
            .generation
            .try_update(SeqCst, SeqCst, |generation| {
                (generation % 2 == 1).then_some(generation + 1)
            })
            .is_ok();
        let ws_changed = self
            .workspace_generation
            .try_update(SeqCst, SeqCst, |generation| {
                if generation == 0 {
                    Some(2)
                } else if generation % 2 == 1 {
                    Some(generation + 1)
                } else {
                    None
                }
            })
            .is_ok();
        let disconnect_notified = !self.disconnect_notice.swap(true, SeqCst);
        if gen_changed || ws_changed || disconnect_notified {
            (self.wake)();
        }
    }

    fn mark(&self, lane: &Mutex<CatalogueChanges>, workspace: Option<&str>) -> bool {
        mark_changes(&mut lane.lock().unwrap(), workspace)
    }

    fn mark_provider_move(&self, workspace: &str, session: &str) -> bool {
        let mut moves = self.provider_moves.lock().unwrap();
        match &mut *moves {
            ProviderMoves::All => false,
            ProviderMoves::None => {
                *moves = ProviderMoves::Sessions(vec![(workspace.to_owned(), session.to_owned())]);
                true
            }
            ProviderMoves::Sessions(entries) => {
                if entries
                    .iter()
                    .any(|(ws, ses)| ws == workspace && (ses.is_empty() || ses == session))
                {
                    return false;
                }
                if entries.len() >= 128 {
                    *moves = ProviderMoves::All;
                    return true;
                }
                entries.push((workspace.to_owned(), session.to_owned()));
                true
            }
        }
    }
}

fn mark_changes(pending: &mut CatalogueChanges, workspace: Option<&str>) -> bool {
    match (&mut *pending, workspace) {
        (CatalogueChanges::All, _) => false,
        (_, None) => {
            *pending = CatalogueChanges::All;
            true
        }
        (CatalogueChanges::None, Some(id)) => {
            *pending = CatalogueChanges::Workspaces(HashSet::from([id.to_owned()]));
            true
        }
        (CatalogueChanges::Workspaces(ids), Some(id)) if ids.len() < 128 => {
            ids.insert(id.to_owned())
        }
        (CatalogueChanges::Workspaces(_), Some(_)) => {
            *pending = CatalogueChanges::All;
            true
        }
    }
}

fn mark_session_changes(
    pending: &mut SessionCatalogueChanges,
    target: Option<(&str, &str)>,
) -> bool {
    match (&mut *pending, target) {
        (SessionCatalogueChanges::All, _) => false,
        (_, None) => {
            *pending = SessionCatalogueChanges::All;
            true
        }
        (SessionCatalogueChanges::None, Some((ws, ses))) => {
            *pending =
                SessionCatalogueChanges::Sessions(HashSet::from([(ws.to_owned(), ses.to_owned())]));
            true
        }
        (SessionCatalogueChanges::Sessions(pairs), Some((ws, ses))) if pairs.len() < 128 => {
            pairs.insert((ws.to_owned(), ses.to_owned()))
        }
        (SessionCatalogueChanges::Sessions(_), Some(_)) => {
            *pending = SessionCatalogueChanges::All;
            true
        }
    }
}

impl Signals {
    pub(super) fn observe(&self, frame: &Value) {
        let workspace_event =
            super::routing::parse_detached_workspace_event(frame).is_some_and(|event| {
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
        let workspace = match kind {
            Some(
                "workspace.worktreesChanged"
                | "workspace.stopped"
                | "workspace.filesChanged"
                | "workspace.nativeFilesystemChanged",
            ) => &frame["workspaceId"],
            _ => &frame["instanceId"],
        };
        let Some(id) = workspace.as_str().filter(|id| valid_id(id)) else {
            if workspace_event
                || provider_changed
                || mission_catalog_changed
                || integration_changed
                || favorites_changed
                || ui_changed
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
                    self.push_session_activity(id, "", SessionActivityKind::Reconnect, None);
                }
                changed
            }
            Some("workspace.stopped") => {
                self.push_session_activity(id, "", SessionActivityKind::ResetWorkspace, None);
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
            | workspace_event
            | stopped
            | attention
            | activity
            | stats
        {
            (self.wake)();
        }
    }

    fn push_session_activity(
        &self,
        workspace: &str,
        session: &str,
        kind: SessionActivityKind,
        directory: Option<String>,
    ) {
        const MAX_SESSION_ACTIVITY_HINTS: usize = 4096;
        let mut state = self.session_activity.lock().unwrap();
        if state.0.len() >= MAX_SESSION_ACTIVITY_HINTS {
            state.0.pop_front();
            state.1 = true;
        }
        state.0.push_back(SessionActivityHint {
            workspace: workspace.into(),
            session: session.into(),
            kind,
            observed: pending_observation(),
            directory,
        });
    }

    fn observe_session_activity(&self, workspace: &str, event: &Value) -> bool {
        let data = &event["data"];
        let (session, kind) = match event["type"].as_str() {
            Some("session.execution.started" | "session.step.started") => {
                (data["sessionID"].as_str(), SessionActivityKind::Working)
            }
            Some("session.compaction.started") => {
                (data["sessionID"].as_str(), SessionActivityKind::Compacting)
            }
            Some("session.execution.interrupted") => {
                (data["sessionID"].as_str(), SessionActivityKind::Interrupted)
            }
            Some(
                "session.execution.succeeded"
                | "session.execution.failed"
                | "session.compaction.ended"
                | "session.compaction.failed",
            ) => (data["sessionID"].as_str(), SessionActivityKind::Idle),
            Some("session.retry.scheduled") => {
                let next_ms = data["at"]
                    .as_u64()
                    .or_else(|| {
                        data["at"]
                            .as_f64()
                            .filter(|v| v.is_finite() && *v >= 0.0)
                            .map(|v| v as u64)
                    })
                    .unwrap_or(0);
                let attempt = data["attempt"].as_u64().unwrap_or(1).min(u32::MAX as u64) as u32;
                let message = Backend::extract_error_message(&data["error"])
                    .unwrap_or_default()
                    .chars()
                    .take(512)
                    .collect();
                (
                    data["sessionID"].as_str(),
                    SessionActivityKind::Retrying {
                        next_ms,
                        attempt,
                        message,
                    },
                )
            }
            Some("permission.asked") => {
                let Some(id) = data
                    .get("id")
                    .and_then(Value::as_str)
                    .or_else(|| data["permissionID"].as_str())
                    .filter(|id| valid_id(id))
                else {
                    return false;
                };
                (
                    data["sessionID"].as_str(),
                    SessionActivityKind::PermissionAsked(id.to_owned()),
                )
            }
            Some("permission.replied") => {
                let Some(id) = data
                    .get("requestID")
                    .and_then(Value::as_str)
                    .or_else(|| data["id"].as_str())
                    .filter(|id| valid_id(id))
                else {
                    return false;
                };
                (
                    data["sessionID"].as_str(),
                    SessionActivityKind::PermissionReplied(id.to_owned()),
                )
            }
            Some("form.created") => {
                let form = &data["form"];
                let Some(id) = form["id"].as_str().filter(|id| valid_id(id)) else {
                    return false;
                };
                (
                    form["sessionID"].as_str(),
                    SessionActivityKind::FormCreated(id.to_owned()),
                )
            }
            Some("form.replied" | "form.cancelled") => {
                let Some(id) = data["id"].as_str().filter(|id| valid_id(id)) else {
                    return false;
                };
                // The bridge can route an ID-only settlement using the creation's Location.
                let owner = match data.get("sessionID") {
                    None => None,
                    Some(Value::String(sid)) => Some(sid.as_str()),
                    _ => return false,
                };
                (owner, SessionActivityKind::FormResolved(id.to_owned()))
            }
            Some("session.created" | "session.forked") => {
                if event["location"].get("workspaceID").is_some() {
                    return false;
                }
                let Some(parent_id) = data["parentID"]
                    .as_str()
                    .filter(|pid| valid_id(pid) && !pid.starts_with("ses_cn_schedule_"))
                else {
                    return false;
                };
                let Some(sid) = data["sessionID"].as_str().filter(|sid| {
                    valid_id(sid) && !sid.starts_with("ses_cn_schedule_") && *sid != parent_id
                }) else {
                    return false;
                };
                let title = data["title"]
                    .as_str()
                    .map(|s| s.chars().take(512).collect())
                    .unwrap_or_default();
                let updated = data["time"]["updated"]
                    .as_u64()
                    .or_else(|| data["time"]["created"].as_u64())
                    .or_else(|| event["created"].as_u64())
                    .unwrap_or(0);
                (
                    Some(sid),
                    SessionActivityKind::ChildCreated {
                        parent_id: parent_id.to_owned(),
                        title,
                        updated,
                    },
                )
            }
            Some("session.renamed") => {
                if event["location"].get("workspaceID").is_some() {
                    return false;
                }
                let Some(title) = data["title"].as_str() else {
                    return false;
                };
                (
                    data["sessionID"].as_str(),
                    SessionActivityKind::Renamed(title.chars().take(512).collect()),
                )
            }
            Some("session.deleted") => (data["sessionID"].as_str(), SessionActivityKind::Deleted),
            Some("session.moved") => (data["sessionID"].as_str(), SessionActivityKind::Moved),
            Some("session.archived") => (data["sessionID"].as_str(), SessionActivityKind::Archived),
            Some("session.unarchived") => {
                (data["sessionID"].as_str(), SessionActivityKind::Unarchived)
            }
            _ => return false,
        };
        let directory = event["location"]["directory"]
            .as_str()
            .filter(|_| event["location"].get("workspaceID").is_none())
            .filter(|dir| crate::server_path::absolute(dir))
            .map(str::to_owned);
        let session = match (session, &kind) {
            (Some("global"), SessionActivityKind::FormCreated(_)) if directory.is_some() => "",
            (Some("global") | None, SessionActivityKind::FormResolved(_))
                if event["location"].get("workspaceID").is_none() =>
            {
                ""
            }
            (Some(id), _) if id != "global" && valid_id(id) => id,
            _ => return false,
        };
        self.push_session_activity(workspace, session, kind, directory);
        true
    }

    fn observe_attention(&self, workspace: &str, event: &Value) -> bool {
        let data = &event["data"];
        let session = if event["type"] == "form.created" {
            &data["form"]["sessionID"]
        } else {
            &data["sessionID"]
        };
        let other = super::notifications::other_notice(event);
        let Some(session) = session
            .as_str()
            .filter(|id| valid_id(id))
            .or_else(|| matches!(other, Some(WorkspaceEvent::OpenCodeNotice { .. })).then_some(""))
        else {
            return false;
        };
        let Some(event) = other.or_else(|| super::session_attention(event, session)) else {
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

/// One scoped catalogue observer per backend attachment, independent of message recovery.
pub struct CatalogueWatch {
    signals: Arc<Signals>,
    _stop: crate::Sender<()>,
}

impl CatalogueWatch {
    pub fn new(
        backend: Backend,
        wake: Wake,
    ) -> (Self, impl std::future::Future<Output = ()> + 'static) {
        let signals = Arc::new(Signals {
            pending: Mutex::default(),
            providers: Mutex::default(),
            provider_locations: Mutex::default(),
            provider_moves: Mutex::default(),
            mission_catalog: Mutex::default(),
            integrations: Mutex::default(),
            integration_sessions: Mutex::default(),
            stopped: Mutex::default(),
            stats: Mutex::default(),
            attention: Mutex::default(),
            session_activity: Mutex::default(),
            workspace_events: Mutex::default(),
            workspace_stopped: Mutex::default(),
            temporary_folders: Mutex::default(),
            workspace_overflow: std::sync::atomic::AtomicBool::new(false),
            session_favorites: std::sync::atomic::AtomicBool::new(false),
            ui_state: Default::default(),
            disconnect_notice: std::sync::atomic::AtomicBool::new(false),
            authentication_required: std::sync::atomic::AtomicBool::new(false),
            generation: Default::default(),
            workspace_generation: Default::default(),
            wake,
        });
        let (stop, cancelled) = bounded(1);
        let observer = signals.clone();
        let task = async move {
            let (out, events) = bounded(2);
            let mut epoch = 0;
            let mut delay = 250;
            'watch: while !cancelled.is_closed() {
                epoch += 1;
                let state = Arc::new(State {
                    catalogue: Some(observer.clone()),
                    ..State::default()
                });
                start(backend.clone(), epoch, out.clone(), state.clone());
                let expired = futures_lite::future::race(
                    async {
                        while let Ok(event) = events.recv().await {
                            match event {
                                Input::Opened(_) => delay = 250,
                                Input::AuthenticationRequired(_) => return true,
                                Input::Closed(_) => break,
                                _ => {}
                            }
                        }
                        false
                    },
                    async {
                        let _ = cancelled.recv().await;
                        false
                    },
                )
                .await;
                state.cancel();
                observer.disconnected();
                if expired {
                    observer.authentication_required.store(true, SeqCst);
                    (observer.wake)();
                    break 'watch;
                }
                futures_lite::future::race(runtime::sleep(Duration::from_millis(delay)), async {
                    let _ = cancelled.recv().await;
                })
                .await;
                delay = (delay * 2).min(4000);
            }
        };
        (
            Self {
                signals,
                _stop: stop,
            },
            task,
        )
    }

    pub fn take_authentication_required(&self) -> bool {
        self.signals.authentication_required.swap(false, SeqCst)
    }

    pub fn take_disconnect(&self) -> bool {
        self.signals.disconnect_notice.swap(false, SeqCst)
    }

    pub fn take(&self) -> CatalogueChanges {
        std::mem::take(&mut *self.signals.pending.lock().unwrap())
    }

    pub fn take_temporary_folders(&self) -> Option<Vec<String>> {
        self.signals.temporary_folders.lock().unwrap().take()
    }

    pub fn take_session_favorites_changed(&self) -> bool {
        self.signals.session_favorites.swap(false, SeqCst)
    }

    pub fn take_ui_state_changed(&self) -> bool {
        self.signals.ui_state.swap(false, SeqCst)
    }

    pub fn is_offline(&self) -> bool {
        let generation = self.signals.workspace_generation.load(SeqCst);
        generation > 0 && generation % 2 == 0
    }

    pub fn take_workspace_events(&self) -> (u64, bool, VecDeque<WorkspaceEvent>) {
        let generation = self.signals.workspace_generation.load(SeqCst);
        let overflow = self.signals.workspace_overflow.swap(false, SeqCst);
        let mut events = VecDeque::new();
        let mut stopped_ids = HashSet::new();
        for (workspace_id, (deleted, temporary_retained)) in
            self.signals.workspace_stopped.lock().unwrap().drain()
        {
            stopped_ids.insert(workspace_id.clone());
            events.push_back(WorkspaceEvent::Stopped {
                workspace_id,
                deleted,
                temporary_retained,
            });
        }
        for event in self.signals.workspace_events.lock().unwrap().drain() {
            let superseded = match &event {
                WorkspaceEvent::NativeFilesystemChanged { workspace_id }
                | WorkspaceEvent::FilesChanged { workspace_id, .. }
                | WorkspaceEvent::WorktreesChanged { workspace_id }
                | WorkspaceEvent::SessionMoved { workspace_id, .. }
                | WorkspaceEvent::ServicesConfigChanged { workspace_id }
                | WorkspaceEvent::ShellExited { workspace_id }
                | WorkspaceEvent::IntegrationsChanged { workspace_id, .. }
                | WorkspaceEvent::NativeStreamStatus { workspace_id, .. }
                | WorkspaceEvent::Stopped { workspace_id, .. } => {
                    stopped_ids.contains(workspace_id)
                }
                WorkspaceEvent::PluginsChanged { workspace_id, .. }
                | WorkspaceEvent::McpStatusChanged { workspace_id } => workspace_id
                    .as_ref()
                    .is_some_and(|id| stopped_ids.contains(id)),
                _ => false,
            };
            if !superseded {
                events.push_back(event);
            }
        }
        (generation, overflow, events)
    }

    pub fn take_attention(&self) -> (u64, VecDeque<AttentionHint>) {
        (
            self.signals.generation.load(SeqCst),
            std::mem::take(&mut *self.signals.attention.lock().unwrap()),
        )
    }

    pub fn generation(&self) -> u64 {
        self.signals.generation.load(SeqCst)
    }

    pub fn take_session_activity(&self) -> (u64, VecDeque<SessionActivityHint>) {
        let generation = self.signals.generation.load(SeqCst);
        let (mut hints, overflowed) =
            std::mem::take(&mut *self.signals.session_activity.lock().unwrap());
        if overflowed {
            hints.push_front(SessionActivityHint {
                workspace: String::new(),
                session: String::new(),
                kind: SessionActivityKind::ActivityOverflow,
                observed: pending_observation(),
                directory: None,
            });
        }
        (generation, hints)
    }

    pub fn take_provider_changes(&self) -> (CatalogueChanges, CatalogueChanges, u64) {
        (
            std::mem::take(&mut *self.signals.providers.lock().unwrap()),
            std::mem::take(&mut *self.signals.stopped.lock().unwrap()),
            self.signals.generation.load(SeqCst),
        )
    }

    pub fn take_mission_catalog_changes(&self) -> CatalogueChanges {
        std::mem::take(&mut *self.signals.mission_catalog.lock().unwrap())
    }

    pub fn take_provider_location_changes(&self) -> CatalogueChanges {
        std::mem::take(&mut *self.signals.provider_locations.lock().unwrap())
    }

    pub fn take_provider_moves(&self) -> ProviderMoves {
        std::mem::take(&mut *self.signals.provider_moves.lock().unwrap())
    }

    pub fn native_connected(&self, workspace: &str) -> Option<bool> {
        self.signals
            .stats
            .lock()
            .unwrap()
            .status
            .get(workspace)
            .map(|(connected, _)| *connected)
    }

    pub fn take_integration_changes(&self) -> (CatalogueChanges, SessionCatalogueChanges) {
        (
            std::mem::take(&mut *self.signals.integrations.lock().unwrap()),
            std::mem::take(&mut *self.signals.integration_sessions.lock().unwrap()),
        )
    }
    pub fn take_stats_changes(
        &self,
        workspace: Option<&str>,
    ) -> ([CatalogueChanges; 2], Option<(bool, Option<u64>)>) {
        let mut stats = self.signals.stats.lock().unwrap();
        (
            std::mem::take(&mut stats.hints),
            workspace.and_then(|id| stats.status.get(id).copied()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn workspace_observer_keeps_attention_from_unselected_sessions() {
        let (watch, _task) = CatalogueWatch::new(
            Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
            Arc::new(|| {}),
        );
        for event in [
            json!({"type":"form.created","data":{"form":{"sessionID":"ses_other","id":"form-1"}}}),
            json!({"type":"permission.replied","data":{"sessionID":"ses_other","requestID":"perm-1"}}),
            json!({"type":"session.execution.succeeded","id":"evt-1","data":{"sessionID":"ses_another"}}),
        ] {
            watch
                .signals
                .observe(&json!({"type":"instance.event","instanceId":"workspace","event":event}));
        }
        let (_, pending) = watch.take_attention();
        assert_eq!(pending.len(), 3);
        assert!(pending.iter().all(|hint| hint.workspace == "workspace"));
        assert!(
            matches!(&pending[0].event, WorkspaceEvent::SessionRequest { form: true, id } if id == "form-1")
        );
        assert_eq!(pending[0].session, "ses_other");
        assert!(
            matches!(&pending[1].event, WorkspaceEvent::SessionRequestResolved { form: false, id } if id == "perm-1")
        );
        assert!(
            matches!(&pending[2].event, WorkspaceEvent::SessionExecution { notice: Some(id) } if id == "evt-1")
        );
        assert_eq!(pending[2].session, "ses_another");
    }

    #[test]
    fn workspace_observer_forwards_files_changed_events() {
        let (watch, _task) = CatalogueWatch::new(
            Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
            Arc::new(|| {}),
        );
        watch.signals.observe(&json!({
            "type": "workspace.filesChanged",
            "workspaceId": "proj-1",
            "changes": [{"directory": "/repo", "path": "new.txt"}]
        }));
        watch.signals.observe(&json!({
            "type": "instance.event",
            "instanceId": "proj-1",
            "event": {"type": "vcs.branch.updated"}
        }));
        watch.signals.observe(&json!({
            "type": "instance.event",
            "instanceId": "proj-1",
            "event": {"type": "filesystem.changed"}
        }));
        watch.signals.observe(&json!({
            "type": "storage.configChanged",
            "owner": "ui"
        }));
        let (generation, overflow, events) = watch.take_workspace_events();
        assert_eq!(generation, 0);
        assert!(!overflow);
        assert_eq!(events.len(), 4);
        assert!(matches!(
            &events[0],
            WorkspaceEvent::FilesChanged { workspace_id, changes }
                if workspace_id == "proj-1"
                    && changes.len() == 1
                    && changes[0].directory == "/repo"
                    && changes[0].path == "new.txt"
        ));
        assert!(matches!(
            &events[1],
            WorkspaceEvent::WorktreesChanged { workspace_id } if workspace_id == "proj-1"
        ));
        assert!(matches!(
            &events[2],
            WorkspaceEvent::NativeFilesystemChanged { workspace_id } if workspace_id == "proj-1"
        ));
        assert!(matches!(&events[3], WorkspaceEvent::UiPreferencesChanged));
        watch.signals.reconnected();
        assert_eq!(watch.take_workspace_events().0, 1);
        watch.signals.observe(&json!({
            "type": "workspace.stopped",
            "workspaceId": "proj-1"
        }));
        watch.signals.disconnected();
        let (generation, _, events) = watch.take_workspace_events();
        assert_eq!(generation, 2);
        assert!(matches!(
            events.front(),
            Some(WorkspaceEvent::Stopped { workspace_id, .. }) if workspace_id == "proj-1"
        ));
        for _ in 0..260 {
            watch.signals.observe(&json!({
                "type": "instance.event",
                "instanceId": "proj-1",
                "event": {"type": "filesystem.changed"}
            }));
        }
        let (_, overflow, events) = watch.take_workspace_events();
        assert!(overflow);
        assert_eq!(events.len(), 256);
        watch.signals.reconnected();
        assert_eq!(watch.take_workspace_events().0, 3);
        watch.signals.observe(&json!({
            "type": "instance.eventStatus",
            "instanceId": "proj-1",
            "status": "disconnected"
        }));
        let (_, _, events) = watch.take_workspace_events();
        assert!(matches!(
            events.front(),
            Some(WorkspaceEvent::NativeStreamStatus {
                workspace_id,
                connected: false
            }) if workspace_id == "proj-1"
        ));
        watch.signals.observe(&json!({
            "type": "instance.eventStatus",
            "instanceId": "proj-1",
            "status": "connected"
        }));
        let (_, _, events) = watch.take_workspace_events();
        assert!(matches!(
            events.front(),
            Some(WorkspaceEvent::NativeStreamStatus {
                workspace_id,
                connected: true
            }) if workspace_id == "proj-1"
        ));

        watch.signals.observe(&json!({
            "type": "instance.event",
            "instanceId": "proj-1",
            "event": {"type": "worktree.updated"}
        }));
        let (_, _, events) = watch.take_workspace_events();
        assert!(matches!(
            events.front(),
            Some(WorkspaceEvent::WorktreesChanged { workspace_id }) if workspace_id == "proj-1"
        ));

        assert!(
            watch.take_session_favorites_changed(),
            "reconnecting the event stream must trigger a favorites refresh"
        );
        assert!(!watch.take_session_favorites_changed());
        watch.signals.observe(&json!({
            "type": "storage.stateChanged",
            "owner": "sessionFavorites",
            "value": {}
        }));
        assert!(
            watch.take_session_favorites_changed(),
            "storage.stateChanged for sessionFavorites must trigger a cross-window favorites refresh"
        );
        assert!(!watch.take_session_favorites_changed());

        let (failed_watch, _) = CatalogueWatch::new(
            Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
            Arc::new(|| {}),
        );
        failed_watch.signals.disconnected();
        assert!(failed_watch.take_disconnect());
        assert_eq!(failed_watch.take_workspace_events().0, 2);
        assert_eq!(failed_watch.take_attention().0, 0);
        assert_eq!(failed_watch.take_provider_changes().2, 0);
        // Subsequent disconnects while still offline still raise disconnect_notice for Web pairing checks.
        failed_watch.signals.disconnected();
        assert!(failed_watch.take_disconnect());
        assert_eq!(failed_watch.take_workspace_events().0, 2);
        failed_watch.signals.reconnected();
        assert_eq!(failed_watch.take_workspace_events().0, 3);
        assert_eq!(failed_watch.take_attention().0, 1);
        assert_eq!(failed_watch.take_provider_changes().2, 1);
    }

    #[test]
    fn dropped_frame_invalidates_both_catalogues_without_changing_connection() {
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wakes = count.clone();
        let signals = Signals {
            pending: Mutex::default(),
            providers: Mutex::default(),
            provider_locations: Mutex::default(),
            provider_moves: Mutex::default(),
            mission_catalog: Mutex::default(),
            integrations: Mutex::default(),
            integration_sessions: Mutex::default(),
            stopped: Mutex::default(),
            stats: Mutex::default(),
            attention: Mutex::default(),
            session_activity: Mutex::default(),
            workspace_events: Mutex::default(),
            workspace_stopped: Mutex::default(),
            temporary_folders: Mutex::default(),
            workspace_overflow: std::sync::atomic::AtomicBool::new(false),
            session_favorites: std::sync::atomic::AtomicBool::new(false),
            ui_state: Default::default(),
            disconnect_notice: std::sync::atomic::AtomicBool::new(false),
            authentication_required: std::sync::atomic::AtomicBool::new(false),
            generation: 3.into(),
            workspace_generation: 3.into(),
            wake: Arc::new(move || {
                wakes.fetch_add(1, SeqCst);
            }),
        };
        signals.invalidate_all();
        signals.invalidate_all();
        assert!(matches!(
            *signals.pending.lock().unwrap(),
            CatalogueChanges::All
        ));
        assert!(matches!(
            *signals.providers.lock().unwrap(),
            CatalogueChanges::All
        ));
        assert!(matches!(
            *signals.stopped.lock().unwrap(),
            CatalogueChanges::None
        ));
        assert!(signals.workspace_overflow.load(SeqCst));
        assert!(signals.session_favorites.load(SeqCst));
        assert_eq!(signals.generation.load(SeqCst), 3);
        assert_eq!(count.load(SeqCst), 1);

        // Clearing only session_favorites and invalidating again must flip it back and wake once.
        assert!(signals.session_favorites.swap(false, SeqCst));
        signals.invalidate_all();
        assert!(signals.session_favorites.load(SeqCst));
        assert_eq!(count.load(SeqCst), 2);
        signals.invalidate_all();
        assert_eq!(count.load(SeqCst), 2);
    }

    #[test]
    fn workspace_event_queue_bounds_bytes_and_flags_overflow() {
        let (watch, _task) = CatalogueWatch::new(
            Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
            Arc::new(|| {}),
        );
        let batch: Vec<_> = (0..2500)
            .map(|i| json!({"directory": "/repo", "path": format!("src/module/file_{i:04}.rs")}))
            .collect();
        for index in 0..4 {
            watch.signals.observe(&json!({
                "type": "workspace.filesChanged",
                "workspaceId": format!("ws-{index}"),
                "changes": batch,
            }));
        }
        let (_, overflow, events) = watch.take_workspace_events();
        assert!(overflow);
        assert!(!events.is_empty() && events.len() < 4);
        assert!(
            watch.signals.workspace_events.lock().unwrap().bytes == 0,
            "draining must reset tracked queue bytes"
        );
        // A single valid event larger than the queue byte budget is dropped and flags overflow.
        let huge_batch: Vec<_> = (0..7000)
            .map(|i| json!({"directory": "/repo", "path": format!("src/module/file_{i:04}.rs")}))
            .collect();
        watch.signals.observe(&json!({
            "type": "workspace.filesChanged",
            "workspaceId": "ws-huge",
            "changes": huge_batch,
        }));
        let (_, overflow, events) = watch.take_workspace_events();
        assert!(overflow);
        assert!(events.is_empty());
    }

    #[test]
    fn provider_updates_and_project_stops_keep_separate_scopes() {
        let signals = Signals {
            pending: Mutex::default(),
            providers: Mutex::default(),
            provider_locations: Mutex::default(),
            provider_moves: Mutex::default(),
            mission_catalog: Mutex::default(),
            integrations: Mutex::default(),
            integration_sessions: Mutex::default(),
            stopped: Mutex::default(),
            stats: Mutex::default(),
            attention: Mutex::default(),
            session_activity: Mutex::default(),
            workspace_events: Mutex::default(),
            workspace_stopped: Mutex::default(),
            temporary_folders: Mutex::default(),
            workspace_overflow: std::sync::atomic::AtomicBool::new(false),
            session_favorites: std::sync::atomic::AtomicBool::new(false),
            ui_state: Default::default(),
            disconnect_notice: std::sync::atomic::AtomicBool::new(false),
            authentication_required: std::sync::atomic::AtomicBool::new(false),
            generation: Default::default(),
            workspace_generation: Default::default(),
            wake: Arc::new(|| {}),
        };
        for frame in [
            json!({"type":"instance.event","instanceId":"first","event":{"type":"credential.switched"}}),
            json!({"type":"instance.event","instanceId":"ignored","event":{"type":"session.text.delta"}}),
            json!({"type":"workspace.stopped","workspaceId":"second"}),
        ] {
            signals.observe(&frame);
        }
        assert!(
            matches!(&*signals.providers.lock().unwrap(), CatalogueChanges::Workspaces(ids) if ids == &HashSet::from(["first".into()]))
        );
        assert!(matches!(
            *signals.provider_locations.lock().unwrap(),
            CatalogueChanges::None
        ));
        signals.observe(
            &json!({"type":"instance.event","instanceId":"first","event":{"type":"session.moved"}}),
        );
        assert!(matches!(
            *signals.provider_locations.lock().unwrap(),
            CatalogueChanges::None
        ));
        assert!(matches!(
            &*signals.provider_moves.lock().unwrap(),
            ProviderMoves::Sessions(entries) if entries.contains(&("first".into(), String::new()))
        ));
        *signals.provider_moves.lock().unwrap() = ProviderMoves::None;
        signals.observe(
            &json!({"type":"instance.eventStatus","instanceId":"first","status":"disconnected"}),
        );
        assert!(
            matches!(&*signals.provider_locations.lock().unwrap(), CatalogueChanges::Workspaces(ids) if ids == &HashSet::from(["first".into()]))
        );
        *signals.provider_locations.lock().unwrap() = CatalogueChanges::None;
        signals.observe(
            &json!({"type":"instance.eventStatus","instanceId":"first","status":"connected"}),
        );
        assert!(
            matches!(&*signals.provider_locations.lock().unwrap(), CatalogueChanges::Workspaces(ids) if ids == &HashSet::from(["first".into()]))
        );
        *signals.provider_locations.lock().unwrap() = CatalogueChanges::None;
        signals.observe(
            &json!({"type":"instance.event","instanceId":"first","event":{"type":"server.connected"}}),
        );
        assert!(
            matches!(&*signals.provider_locations.lock().unwrap(), CatalogueChanges::Workspaces(ids) if ids == &HashSet::from(["first".into()]))
        );
        assert!(
            matches!(&*signals.stopped.lock().unwrap(), CatalogueChanges::Workspaces(ids) if ids == &HashSet::from(["second".into()]))
        );
    }

    #[test]
    fn independent_catalogue_signals_coalesce_and_ignore_transcript_frames() {
        let signals = Signals {
            pending: Mutex::default(),
            providers: Mutex::default(),
            provider_locations: Mutex::default(),
            provider_moves: Mutex::default(),
            mission_catalog: Mutex::default(),
            integrations: Mutex::default(),
            integration_sessions: Mutex::default(),
            stopped: Mutex::default(),
            stats: Mutex::default(),
            attention: Mutex::default(),
            session_activity: Mutex::default(),
            workspace_events: Mutex::default(),
            workspace_stopped: Mutex::default(),
            temporary_folders: Mutex::default(),
            workspace_overflow: std::sync::atomic::AtomicBool::new(false),
            session_favorites: std::sync::atomic::AtomicBool::new(false),
            ui_state: Default::default(),
            disconnect_notice: std::sync::atomic::AtomicBool::new(false),
            authentication_required: std::sync::atomic::AtomicBool::new(false),
            generation: Default::default(),
            workspace_generation: Default::default(),
            wake: Arc::new(|| {}),
        };
        for (id, kind) in [
            ("a", "session.created"),
            ("a", "session.renamed"),
            ("b", "worktree.updated"),
            ("c", "session.text.delta"),
        ] {
            signals
                .observe(&json!({"type":"instance.event","instanceId":id,"event":{"type":kind}}));
        }
        let mut pending = signals.pending.lock().unwrap();
        assert!(
            matches!(&*pending, CatalogueChanges::Workspaces(ids) if ids == &HashSet::from(["a".into(), "b".into()]))
        );
        *pending = CatalogueChanges::None;
        drop(pending);
        signals.reconnected();
        assert!(matches!(
            *signals.pending.lock().unwrap(),
            CatalogueChanges::All
        ));
    }

    #[test]
    fn workspace_stopped_overflow_flags_reconciliation() {
        let signals = Signals {
            pending: Mutex::default(),
            providers: Mutex::default(),
            provider_locations: Mutex::default(),
            provider_moves: Mutex::default(),
            mission_catalog: Mutex::default(),
            integrations: Mutex::default(),
            integration_sessions: Mutex::default(),
            stopped: Mutex::default(),
            stats: Mutex::default(),
            attention: Mutex::default(),
            session_activity: Mutex::default(),
            workspace_events: Mutex::default(),
            workspace_stopped: Mutex::default(),
            temporary_folders: Mutex::default(),
            workspace_overflow: std::sync::atomic::AtomicBool::new(false),
            session_favorites: std::sync::atomic::AtomicBool::new(false),
            ui_state: Default::default(),
            disconnect_notice: std::sync::atomic::AtomicBool::new(false),
            authentication_required: std::sync::atomic::AtomicBool::new(false),
            generation: Default::default(),
            workspace_generation: Default::default(),
            wake: Arc::new(|| {}),
        };
        for i in 0..128 {
            signals.observe(&json!({"type":"workspace.stopped","workspaceId":format!("w-{i}")}));
        }
        assert!(!signals.workspace_overflow.load(SeqCst));
        signals.observe(&json!({"type":"workspace.stopped","workspaceId":"w-0"}));
        assert!(!signals.workspace_overflow.load(SeqCst));
        signals.observe(&json!({"type":"workspace.stopped","workspaceId":"w-128"}));
        assert!(signals.workspace_overflow.load(SeqCst));
    }

    #[test]
    fn temporary_changed_coalesces_latest_folders_and_clears_on_disconnect() {
        let signals = Signals {
            pending: Mutex::default(),
            providers: Mutex::default(),
            provider_locations: Mutex::default(),
            mission_catalog: Mutex::default(),
            provider_moves: Mutex::default(),
            integrations: Mutex::default(),
            integration_sessions: Mutex::default(),
            stopped: Mutex::default(),
            stats: Mutex::default(),
            attention: Mutex::default(),
            session_activity: Mutex::default(),
            workspace_events: Mutex::default(),
            workspace_stopped: Mutex::default(),
            temporary_folders: Mutex::default(),
            workspace_overflow: std::sync::atomic::AtomicBool::new(false),
            session_favorites: std::sync::atomic::AtomicBool::new(false),
            ui_state: Default::default(),
            disconnect_notice: std::sync::atomic::AtomicBool::new(false),
            authentication_required: std::sync::atomic::AtomicBool::new(false),
            generation: Default::default(),
            workspace_generation: Default::default(),
            wake: Arc::new(|| {}),
        };
        signals.observe(&json!({
            "type": "workspace.temporaryChanged",
            "folders": ["/tmp/cn-a", "/tmp/cn-b"]
        }));
        signals.observe(&json!({
            "type": "workspace.temporaryChanged",
            "folders": ["/tmp/cn-b"]
        }));
        assert_eq!(
            signals.temporary_folders.lock().unwrap().take(),
            Some(vec!["/tmp/cn-b".to_owned()])
        );
        signals.observe(&json!({
            "type": "workspace.temporaryChanged",
            "folders": ["relative/invalid"]
        }));
        assert_eq!(*signals.temporary_folders.lock().unwrap(), None);
        signals.observe(&json!({
            "type": "workspace.temporaryChanged",
            "folders": ["/tmp/cn-c"]
        }));
        signals.disconnected();
        assert_eq!(*signals.temporary_folders.lock().unwrap(), None);
    }

    #[test]
    fn session_moved_records_provider_move_and_provider_accounts_config_invalidates_all() {
        let (watch, _task) = CatalogueWatch::new(
            Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
            Arc::new(|| {}),
        );
        watch.signals.observe(&json!({
            "type": "instance.event",
            "instanceId": "ws1",
            "event": { "type": "session.moved", "data": { "sessionID": "ses1" } }
        }));
        assert!(matches!(
            watch.take_provider_moves(),
            ProviderMoves::Sessions(entries) if entries == vec![("ws1".to_owned(), "ses1".to_owned())]
        ));
        let (changes, _, _) = watch.take_provider_changes();
        assert!(
            matches!(changes, CatalogueChanges::Workspaces(ids) if ids == HashSet::from(["ws1".into()]))
        );

        watch.signals.observe(&json!({
            "type": "storage.configChanged",
            "owner": "providerAccounts"
        }));
        let (changes, _, _) = watch.take_provider_changes();
        assert!(matches!(changes, CatalogueChanges::All));

        watch.signals.observe(&json!({
            "type": "storage.configChanged",
            "owner": "*"
        }));
        let (changes, _, _) = watch.take_provider_changes();
        assert!(matches!(changes, CatalogueChanges::All));
    }

    #[test]
    fn stopped_workspace_drops_earlier_events_in_same_batch() {
        let (watch, _task) = CatalogueWatch::new(
            Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
            Arc::new(|| {}),
        );
        watch.signals.observe(&json!({
            "type": "instance.eventStatus",
            "instanceId": "proj-1",
            "status": "connected"
        }));
        watch.signals.observe(&json!({
            "type": "workspace.stopped",
            "workspaceId": "proj-1"
        }));
        watch.signals.observe(&json!({
            "type": "instance.eventStatus",
            "instanceId": "proj-2",
            "status": "connected"
        }));
        let (_, overflow, events) = watch.take_workspace_events();
        assert!(!overflow);
        assert!(events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Stopped { workspace_id, .. } if workspace_id == "proj-1"
        )));
        assert!(!events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::NativeStreamStatus { workspace_id, .. } if workspace_id == "proj-1"
        )));
        assert!(events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::NativeStreamStatus { workspace_id, connected: true } if workspace_id == "proj-2"
        )));
    }

    #[test]
    fn compaction_events_transition_session_activity_working_then_idle() {
        let (watch, _task) = CatalogueWatch::new(
            Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
            Arc::new(|| {}),
        );
        watch.signals.observe(&json!({
            "type": "instance.event",
            "instanceId": "ws1",
            "event": { "type": "session.compaction.started", "data": { "sessionID": "ses_cmp1" } }
        }));
        watch.signals.observe(&json!({
            "type": "instance.event",
            "instanceId": "ws1",
            "event": { "type": "session.compaction.ended", "data": { "sessionID": "ses_cmp1" } }
        }));
        watch.signals.observe(&json!({
            "type": "instance.event",
            "instanceId": "ws1",
            "event": { "type": "session.compaction.started", "data": { "sessionID": "ses_cmp2" } }
        }));
        watch.signals.observe(&json!({
            "type": "instance.event",
            "instanceId": "ws1",
            "event": { "type": "session.compaction.failed", "data": { "sessionID": "ses_cmp2" } }
        }));
        watch.signals.observe(&json!({
            "type": "instance.event",
            "instanceId": "ws1",
            "event": { "type": "session.execution.interrupted", "data": { "sessionID": "ses_int1" } }
        }));
        let (_, hints) = watch.take_session_activity();
        assert_eq!(
            activity_rows(hints),
            vec![
                ("ses_cmp1".into(), SessionActivityKind::Compacting),
                ("ses_cmp1".into(), SessionActivityKind::Idle),
                ("ses_cmp2".into(), SessionActivityKind::Compacting),
                ("ses_cmp2".into(), SessionActivityKind::Idle),
                ("ses_int1".into(), SessionActivityKind::Interrupted),
            ]
        );

        watch.signals.observe(&json!({
            "type": "instance.event",
            "instanceId": "ws1",
            "event": { "type": "session.archived", "data": { "sessionID": "ses_arch1" } }
        }));
        watch.signals.observe(&json!({
            "type": "instance.event",
            "instanceId": "ws1",
            "event": { "type": "session.unarchived", "data": { "sessionID": "ses_arch1" } }
        }));
        let (_, arch_hints) = watch.take_session_activity();
        assert_eq!(
            activity_rows(arch_hints),
            vec![
                ("ses_arch1".into(), SessionActivityKind::Archived),
                ("ses_arch1".into(), SessionActivityKind::Unarchived),
            ]
        );
    }

    #[test]
    fn located_global_form_and_id_only_settlements_reach_activity_without_a_session() {
        let (watch, _task) = CatalogueWatch::new(
            Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
            Arc::new(|| {}),
        );
        for event in [
            json!({"type":"form.created","location":{"directory":"/repo/sub"},"data":{"form":{"id":"q","sessionID":"global"}}}),
            json!({"type":"form.replied","data":{"id":"q"}}),
            json!({"type":"form.cancelled","data":{"id":"r","sessionID":"global"}}),
            json!({"type":"form.created","location":{"directory":"relative"},"data":{"form":{"id":"x","sessionID":"global"}}}),
            json!({"type":"form.replied","data":{"id":"x","sessionID":false}}),
            json!({"type":"form.replied","data":{"id":"bad/id"}}),
            json!({"type":"form.cancelled","location":{"workspaceID":"other"},"data":{"id":"x","sessionID":"global"}}),
        ] {
            watch
                .signals
                .observe(&json!({"type":"instance.event","instanceId":"child","event":event}));
        }
        let (_, hints) = watch.take_session_activity();
        assert_eq!(hints.len(), 3);
        assert!(
            hints
                .iter()
                .all(|h| h.workspace == "child" && h.session.is_empty())
        );
        assert_eq!(hints[0].directory.as_deref(), Some("/repo/sub"));
        assert_eq!(hints[0].kind, SessionActivityKind::FormCreated("q".into()));
        assert_eq!(hints[1].kind, SessionActivityKind::FormResolved("q".into()));
        assert_eq!(hints[2].kind, SessionActivityKind::FormResolved("r".into()));
    }

    #[test]
    fn session_activity_tracks_pending_permissions_forms_and_retry_schedule() {
        let (watch, _task) = CatalogueWatch::new(
            Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
            Arc::new(|| {}),
        );
        for event in [
            json!({"type": "permission.asked", "data": {"sessionID": "ses_p", "id": "perm-1"}}),
            json!({"type": "permission.replied", "data": {"sessionID": "ses_p", "requestID": "perm-1"}}),
            json!({"type": "form.created", "data": {"form": {"sessionID": "ses_f", "id": "form-1"}}}),
            json!({"type": "form.replied", "data": {"sessionID": "ses_f", "id": "form-1"}}),
            json!({"type": "form.cancelled", "data": {"sessionID": "ses_f", "id": "form-2"}}),
            json!({"type": "session.retry.scheduled", "data": {"sessionID": "ses_r", "at": 1_800_000_000_000u64, "attempt": 3, "error": {"message": "Rate limited"}}}),
        ] {
            watch.signals.observe(&json!({
                "type": "instance.event",
                "instanceId": "ws1",
                "event": event
            }));
        }
        let (_, hints) = watch.take_session_activity();
        assert_eq!(
            activity_rows(hints),
            vec![
                (
                    "ses_p".into(),
                    SessionActivityKind::PermissionAsked("perm-1".into())
                ),
                (
                    "ses_p".into(),
                    SessionActivityKind::PermissionReplied("perm-1".into())
                ),
                (
                    "ses_f".into(),
                    SessionActivityKind::FormCreated("form-1".into())
                ),
                (
                    "ses_f".into(),
                    SessionActivityKind::FormResolved("form-1".into())
                ),
                (
                    "ses_f".into(),
                    SessionActivityKind::FormResolved("form-2".into())
                ),
                (
                    "ses_r".into(),
                    SessionActivityKind::Retrying {
                        next_ms: 1_800_000_000_000,
                        attempt: 3,
                        message: "Rate limited".into(),
                    },
                ),
            ]
        );
    }

    #[test]
    fn session_activity_overflow_emits_activity_overflow_hint() {
        let (watch, _task) = CatalogueWatch::new(
            Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
            Arc::new(|| {}),
        );
        for i in 0..4100 {
            watch.signals.push_session_activity(
                "ws1",
                &format!("ses_{i}"),
                SessionActivityKind::Idle,
                None,
            );
        }
        let (_, hints) = watch.take_session_activity();
        assert_eq!(
            hints.front().map(|h| &h.kind),
            Some(&SessionActivityKind::ActivityOverflow),
            "evicting an activity hint must prepend ActivityOverflow so in-flight hydration is invalidated"
        );
    }

    #[test]
    fn child_created_and_renamed_sse_hints_respect_location_and_id_guards() {
        let (watch, _task) = CatalogueWatch::new(
            Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
            Arc::new(|| {}),
        );
        for frame in [
            json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.created","created":100,"location":{"directory":"/repo"},"data":{"sessionID":"ses_child","parentID":"ses_root","title":"Explore"}}}),
            json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.forked","created":200,"location":{"directory":"/repo"},"data":{"sessionID":"ses_fork","parentID":"ses_root"}}}),
            json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.renamed","location":{"directory":"/repo"},"data":{"sessionID":"ses_child","title":"Renamed child"}}}),
            // Rejected: root session (no parentID), self-parent, scheduled session, foreign workspaceID.
            json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.created","location":{"directory":"/repo"},"data":{"sessionID":"ses_root_only","parentID":null}}}),
            json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.created","location":{"directory":"/repo"},"data":{"sessionID":"ses_self","parentID":"ses_self"}}}),
            json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.created","location":{"directory":"/repo"},"data":{"sessionID":"ses_cn_schedule_1","parentID":"ses_root"}}}),
            json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.created","location":{"directory":"/repo","workspaceID":"remote-1"},"data":{"sessionID":"ses_foreign","parentID":"ses_root"}}}),
            json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.renamed","location":{"directory":"/repo","workspaceID":"remote-1"},"data":{"sessionID":"ses_child","title":"Foreign rename"}}}),
        ] {
            watch.signals.observe(&frame);
        }
        let (_, hints) = watch.take_session_activity();
        let observed: Vec<_> = hints
            .into_iter()
            .map(|h| (h.workspace, h.session, h.kind, h.directory))
            .collect();
        assert_eq!(
            observed,
            vec![
                (
                    "ws1".into(),
                    "ses_child".into(),
                    SessionActivityKind::ChildCreated {
                        parent_id: "ses_root".into(),
                        title: "Explore".into(),
                        updated: 100,
                    },
                    Some("/repo".into()),
                ),
                (
                    "ws1".into(),
                    "ses_fork".into(),
                    SessionActivityKind::ChildCreated {
                        parent_id: "ses_root".into(),
                        title: String::new(),
                        updated: 200,
                    },
                    Some("/repo".into()),
                ),
                (
                    "ws1".into(),
                    "ses_child".into(),
                    SessionActivityKind::Renamed("Renamed child".into()),
                    Some("/repo".into()),
                ),
            ]
        );
    }

    #[test]
    fn session_favorites_state_changed_and_offline_track_wakes_and_owners() {
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wakes = count.clone();
        let (watch, _task) = CatalogueWatch::new(
            Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
            Arc::new(move || {
                wakes.fetch_add(1, SeqCst);
            }),
        );

        // Changes to the server's UI state only invalidate that document.
        watch.signals.observe(&json!({
            "type": "storage.stateChanged",
            "owner": "ui"
        }));
        assert!(!watch.take_session_favorites_changed());
        assert!(watch.take_ui_state_changed());
        assert!(!watch.take_ui_state_changed());
        assert_eq!(count.swap(0, SeqCst), 1);

        // owner: "sessionFavorites" marks and wakes once; duplicate before take does not re-wake.
        watch.signals.observe(&json!({
            "type": "storage.stateChanged",
            "owner": "sessionFavorites"
        }));
        watch.signals.observe(&json!({
            "type": "storage.stateChanged",
            "owner": "sessionFavorites"
        }));
        assert_eq!(count.load(SeqCst), 1);
        assert!(watch.take_session_favorites_changed());
        assert!(!watch.take_session_favorites_changed());

        // owner: "*" marks and wakes once.
        watch.signals.observe(&json!({
            "type": "storage.stateChanged",
            "owner": "*"
        }));
        assert_eq!(count.load(SeqCst), 2);
        assert!(watch.take_session_favorites_changed());
        assert!(!watch.take_session_favorites_changed());
        assert!(watch.take_ui_state_changed());

        // Offline/online transitions track workspace_generation.
        assert!(!watch.is_offline());
        watch.signals.disconnected();
        assert!(watch.is_offline());
        watch.signals.reconnected();
        assert!(!watch.is_offline());
        assert!(watch.take_session_favorites_changed());
        assert!(watch.take_ui_state_changed());
    }

    fn activity_rows(hints: VecDeque<SessionActivityHint>) -> Vec<(String, SessionActivityKind)> {
        let mut previous = 0;
        hints
            .into_iter()
            .map(|hint| {
                assert_eq!(hint.workspace, "ws1");
                assert!(hint.observed > previous);
                previous = hint.observed;
                (hint.session, hint.kind)
            })
            .collect()
    }
}
