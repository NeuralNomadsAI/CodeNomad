//! Per-session, PTY, shell and form location caches, recipient tracking, resync backoff
//! and lane key selection for the native event bridge.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::Value;
use uuid::Uuid;

use crate::{App, Shared, shared::panic_guard::Lock};

/// Bound for PTY/shell/form location caches (no TTL, matching TS `ptyLocations`/`shellLocations`/`formLocations`:
/// entries live until their terminal event, reconnect reset, or LRU eviction at the cap).
pub(super) const ENTITY_LOCATION_LIMIT: usize = 1024;
/// Per-workspace resync pulse backoff when routing fails (TS `ROUTING_RESYNC_{MIN,MAX}_MS`).
const ROUTING_RESYNC_MIN: Duration = Duration::from_secs(1);
const ROUTING_RESYNC_MAX: Duration = Duration::from_secs(30);

/// Workspaces that received a session's events (TS `sessionRecipients`, same
/// bound): a move reaches them even when its envelope names only the destination.
#[derive(Default)]
pub(super) struct Held {
    pub(super) order: VecDeque<String>,
    pub(super) sessions: HashMap<String, HashSet<Uuid>>,
}
pub(super) const SESSION_RECIPIENT_LIMIT: usize = 4096;
impl Held {
    pub(super) fn has(&self, session: &str, w: Uuid) -> bool {
        self.sessions.get(session).is_some_and(|s| s.contains(&w))
    }
    pub(super) fn remember(&mut self, session: &str, w: Uuid) {
        if !self.sessions.contains_key(session) {
            self.order.push_back(session.to_owned());
            if self.order.len() > SESSION_RECIPIENT_LIMIT
                && let Some(oldest) = self.order.pop_front()
            {
                self.sessions.remove(&oldest);
            }
        }
        self.sessions.entry(session.to_owned()).or_default().insert(w);
    }
    pub(super) fn forget(&mut self, session: &str, w: Uuid) {
        if let Some(set) = self.sessions.get_mut(session) {
            set.remove(&w);
            if set.is_empty() {
                self.sessions.remove(session);
                self.order.retain(|s| s != session);
            }
        }
    }

    fn forget_workspace(&mut self, workspace: Uuid) {
        self.sessions.retain(|_, recipients| {
            recipients.remove(&workspace);
            !recipients.is_empty()
        });
        self.order.retain(|session| self.sessions.contains_key(session));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CachedLocation {
    Directory(String),
    ForeignWorkspace,
}

pub(super) fn native_location(location: &Value) -> Option<CachedLocation> {
    if location.get("workspaceID").is_some() {
        Some(CachedLocation::ForeignWorkspace)
    } else {
        location["directory"].as_str().filter(|s| !s.is_empty()).map(|dir| CachedLocation::Directory(dir.to_owned()))
    }
}

struct ResyncState {
    next: Instant,
    interval: Duration,
    timer: Option<tokio::task::JoinHandle<()>>,
}

pub(super) struct EntityLocations<const LIMIT: usize = ENTITY_LOCATION_LIMIT, T = CachedLocation> {
    order: VecDeque<String>,
    pub(super) entries: HashMap<String, T>,
}

impl<const LIMIT: usize, T> Default for EntityLocations<LIMIT, T> {
    fn default() -> Self {
        Self { order: VecDeque::new(), entries: HashMap::new() }
    }
}

impl<const LIMIT: usize, T: Clone> EntityLocations<LIMIT, T> {
    pub(super) fn get(&self, id: &str) -> Option<T> {
        self.entries.get(id).cloned()
    }

    pub(super) fn insert(&mut self, id: &str, loc: T) {
        if self.entries.contains_key(id) {
            self.order.retain(|k| k != id);
        } else {
            while self.entries.len() >= LIMIT {
                if let Some(oldest) = self.order.pop_front() {
                    self.entries.remove(&oldest);
                } else {
                    break;
                }
            }
        }
        self.order.push_back(id.to_owned());
        self.entries.insert(id.to_owned(), loc);
    }

    fn remove(&mut self, id: &str) {
        if self.entries.remove(id).is_some() {
            self.order.retain(|k| k != id);
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

#[derive(Clone)]
struct FormLocation {
    location: CachedLocation,
    session: Option<String>,
}

#[derive(Default)]
pub(super) struct LocationCaches {
    // The ordered native feed revokes these locations on a move, delete, gap or reconnect.
    sessions: EntityLocations<SESSION_RECIPIENT_LIMIT>,
    pty: EntityLocations,
    shell: EntityLocations,
    form: EntityLocations<ENTITY_LOCATION_LIMIT, FormLocation>,
}

impl LocationCaches {
    fn forget_session(&mut self, session: &str) {
        self.sessions.remove(session);
        self.form.entries.retain(|_, form| form.session.as_deref() != Some(session));
        self.form.order.retain(|id| self.form.entries.contains_key(id));
    }

    fn clear(&mut self) {
        self.sessions.clear();
        self.pty.clear();
        self.shell.clear();
        self.form.clear();
    }
}

pub(super) fn pty_id<'a>(kind: &str, data: &'a Value) -> Option<&'a str> {
    if !kind.starts_with("pty.") {
        return None;
    }
    data["id"].as_str().or(data["info"]["id"].as_str()).filter(|s| !s.is_empty())
}

pub(super) fn shell_id<'a>(kind: &str, data: &'a Value) -> Option<&'a str> {
    if !kind.starts_with("shell.") {
        return None;
    }
    data["id"].as_str().or(data["info"]["id"].as_str()).filter(|s| !s.is_empty())
}

pub(super) fn form_id<'a>(kind: &str, data: &'a Value) -> Option<&'a str> {
    if !kind.starts_with("form.") {
        return None;
    }
    data["id"].as_str().or(data["form"]["id"].as_str()).filter(|s| !s.is_empty())
}

fn pty_info_location(kind: &str, data: &Value) -> Option<CachedLocation> {
    if !matches!(kind, "pty.created" | "pty.updated") {
        return None;
    }
    data["info"]["cwd"].as_str().filter(|s| !s.is_empty()).map(|dir| CachedLocation::Directory(dir.to_owned()))
}

fn shell_info_location(kind: &str, data: &Value) -> Option<CachedLocation> {
    if kind != "shell.created" {
        return None;
    }
    data["info"]["cwd"].as_str().filter(|s| !s.is_empty()).map(|dir| CachedLocation::Directory(dir.to_owned()))
}

#[derive(Default)]
pub(super) struct Routes {
    pub(super) held: Lock<Held>,
    pub(super) locations: Lock<(u64, LocationCaches)>,
    pub(super) placements: super::ownership::Placements,
    resyncs: Lock<(u64, HashMap<Uuid, ResyncState>)>,
    #[cfg(test)]
    resync_admission_probe: Option<fn(&App)>,
}

impl Routes {
    pub(super) fn prune_closed_workspaces(&self, app: &App) {
        let store = app.inner.lock().unwrap();
        let live: HashSet<_> = store.workspaces.iter().map(|w| w.id).collect();
        self.resyncs.lock().unwrap().1.retain(|id, state| {
            let keep = live.contains(id);
            if !keep && let Some(timer) = state.timer.take() {
                timer.abort();
            }
            keep
        });
        self.placements.retain_workspaces(&live);
    }

    /// Clears cached session directories for a new SSE subscription while preserving `held`
    /// recipients (so `session.moved` after reconnect still notifies the old workspace, TS
    /// `instance-events.ts:143-147, 282-309`) and bumps the generation so late workers from an
    /// earlier subscription cannot repopulate stale locations.
    pub(super) fn reset_locations(&self) -> u64 {
        self.placements.clear();
        {
            let mut resyncs = self.resyncs.lock().unwrap();
            resyncs.0 = resyncs.0.wrapping_add(1);
            for (_, state) in resyncs.1.drain() {
                if let Some(handle) = state.timer {
                    handle.abort();
                }
            }
        }
        let mut guard = self.locations.lock().unwrap();
        guard.0 = guard.0.wrapping_add(1);
        guard.1.clear();
        guard.0
    }

    pub(super) fn pulse_routing_resync(&self, app: &App, workspace_id: Uuid, app_generation: u64) {
        let store = app.inner.lock().unwrap();
        if store.status != "connected"
            || store.generation != app_generation
            || !store.workspaces.iter().any(|w| w.id == workspace_id)
        {
            return;
        }
        // The reconnect boundary replaces the subscriber's session projection.
        self.held.lock().unwrap().forget_workspace(workspace_id);
        app.emit_status(workspace_id, "error", app_generation, Some("event routing failed"));
        app.emit_status(workspace_id, "connected", app_generation, None);
    }

    /// Pulses one workspace's status (`error`, then `connected`) so its clients run reconnect
    /// reconciliation for an event that could not be routed (TS `instance-events.ts:448-468`).
    pub(super) fn request_routing_resync(self: &Arc<Self>, app: &Shared, workspace_id: Uuid, app_generation: u64) {
        let now = Instant::now();
        let immediate = {
            let store = app.inner.lock().unwrap();
            if store.status != "connected"
                || store.generation != app_generation
                || !store.workspaces.iter().any(|w| w.id == workspace_id)
            {
                return;
            }
            let mut resyncs = self.resyncs.lock().unwrap();
            #[cfg(test)]
            if let Some(probe) = self.resync_admission_probe {
                probe(app);
            }
            let resync_gen = resyncs.0;
            match resyncs.1.get_mut(&workspace_id) {
                Some(state) if state.timer.is_some() => return,
                Some(state) if now < state.next => {
                    let wait = state.next.saturating_duration_since(now);
                    let next_interval = (state.interval * 2).min(ROUTING_RESYNC_MAX);
                    let routes = Arc::clone(self);
                    let app = Arc::clone(app);
                    state.timer = Some(tokio::spawn(async move {
                        tokio::time::sleep(wait).await;
                        {
                            let mut guard = routes.resyncs.lock().unwrap();
                            if guard.0 != resync_gen {
                                return;
                            }
                            let Some(state) = guard.1.get_mut(&workspace_id) else { return };
                            *state = ResyncState {
                                next: Instant::now() + next_interval,
                                interval: next_interval,
                                timer: None,
                            };
                        }
                        routes.pulse_routing_resync(&app, workspace_id, app_generation);
                    }));
                    false
                }
                _ => {
                    resyncs.1.insert(
                        workspace_id,
                        ResyncState { next: now + ROUTING_RESYNC_MIN, interval: ROUTING_RESYNC_MIN, timer: None },
                    );
                    true
                }
            }
        };
        if immediate {
            self.pulse_routing_resync(app, workspace_id, app_generation);
        }
    }

    /// An unresolvable session event pulses the recipients it reached before, or every open
    /// workspace when it reached none (TS `instance-events.ts:418-426`).
    pub(super) fn request_session_resync(self: &Arc<Self>, app: &Shared, session_id: &str, app_generation: u64) {
        let known = self.held.lock().unwrap().sessions.get(session_id).cloned();
        self.request_resync_for(app, app_generation, |id| known.as_ref().is_none_or(|set| set.contains(&id)));
    }

    fn request_resync_for(self: &Arc<Self>, app: &Shared, app_generation: u64, includes: impl Fn(Uuid) -> bool) {
        let open: Vec<Uuid> = app.inner.lock().unwrap().workspaces.iter().map(|w| w.id).collect();
        for id in open {
            if includes(id) {
                self.request_routing_resync(app, id, app_generation);
            }
        }
    }
    /// The location an event is routed by: its envelope's, else cached PTY/shell/form/session
    /// locations or `info.cwd` fallbacks. Preserves native `workspaceID` selectors so events for
    /// foreign workspaces are never delivered to local workspaces (TS `instance-events.ts:288-324`).
    pub(super) fn location(
        &self,
        generation: u64,
        kind: &str,
        session: Option<&str>,
        event: &Value,
    ) -> Option<CachedLocation> {
        let data = &event["data"];
        let located = native_location(&event["location"])
            .or_else(|| if kind == "session.created" { native_location(&data["location"]) } else { None });
        let has_event_location = located.is_some();
        let pty = pty_id(kind, data);
        let shell = shell_id(kind, data);
        let form = form_id(kind, data);
        if session.is_none() && pty.is_none() && shell.is_none() && form.is_none() {
            return located;
        }
        let mut guard = self.locations.lock().unwrap();
        if guard.0 != generation {
            return located.or_else(|| pty_info_location(kind, data)).or_else(|| shell_info_location(kind, data));
        }
        let caches = &mut guard.1;
        if let Some(sid) = session
            && matches!(kind, "session.moved" | "session.deleted")
        {
            caches.forget_session(sid);
            if kind == "session.moved"
                && let Some(destination) = native_location(&data["location"])
            {
                caches.sessions.insert(sid, destination);
            }
        }
        let resolved = located
            .or_else(|| pty.and_then(|id| caches.pty.get(id)))
            .or_else(|| pty_info_location(kind, data))
            .or_else(|| shell.and_then(|id| caches.shell.get(id)))
            .or_else(|| shell_info_location(kind, data))
            .or_else(|| form.and_then(|id| caches.form.get(id)).map(|form| form.location))
            .or_else(|| {
                session
                    .filter(|_| !matches!(kind, "session.moved" | "session.deleted"))
                    .and_then(|sid| caches.sessions.get(sid))
            });
        if let Some(loc) = &resolved {
            if let Some(sid) = session
                && !matches!(kind, "session.moved" | "session.deleted")
                && (form.is_none() || has_event_location)
                && caches.sessions.entries.get(sid) != Some(loc)
            {
                caches.sessions.insert(sid, loc.clone());
            }
            if let Some(id) = pty {
                if kind == "pty.deleted" {
                    caches.pty.remove(id);
                } else {
                    caches.pty.insert(id, loc.clone());
                }
            }
            if let Some(id) = shell {
                if kind == "shell.deleted" {
                    caches.shell.remove(id);
                } else {
                    caches.shell.insert(id, loc.clone());
                }
            }
        }
        if let Some(id) = form {
            if matches!(kind, "form.cancelled" | "form.replied") {
                caches.form.remove(id);
            } else if let Some(location) = &resolved {
                caches
                    .form
                    .insert(id, FormLocation { location: location.clone(), session: session.map(str::to_owned) });
            }
        }
        resolved
    }
    pub(super) fn learn(&self, generation: u64, session: &str, loc: CachedLocation) {
        let mut guard = self.locations.lock().unwrap();
        if guard.0 == generation {
            guard.1.sessions.insert(session, loc);
        }
    }
    pub(super) fn learn_form(&self, generation: u64, kind: &str, form: &str, session: &str, loc: CachedLocation) {
        let mut guard = self.locations.lock().unwrap();
        if guard.0 == generation {
            if matches!(kind, "form.cancelled" | "form.replied") {
                guard.1.form.remove(form);
            } else {
                guard.1.form.insert(form, FormLocation { location: loc, session: Some(session.to_owned()) });
            }
        }
    }

    /// After an ingress gap a missing placement event may have changed this lane's directory.
    pub(super) fn forget_lane(&self, key: &str, generation: u64) {
        let mut guard = self.locations.lock().unwrap();
        if guard.0 != generation {
            return;
        }
        if let Some((kind, id)) = key.split_once(':') {
            match kind {
                "session" => guard.1.forget_session(id),
                "pty" => guard.1.pty.remove(id),
                "shell" => guard.1.shell.remove(id),
                "form" => guard.1.form.remove(id),
                _ => {}
            }
        }
    }
}

/// FIFO key of a native event (TS `eventKey`): its session, PTY, shell or form, else its location.
pub(super) fn lane(event: &Value) -> String {
    let (kind, data) = (event["type"].as_str().unwrap_or_default(), &event["data"]);
    data["sessionID"]
        .as_str()
        .or(data["form"]["sessionID"].as_str().filter(|_| kind == "form.created"))
        .filter(|s| !s.is_empty() && *s != "global")
        .map(|s| format!("session:{s}"))
        .or_else(|| pty_id(kind, data).map(|id| format!("pty:{id}")))
        .or_else(|| shell_id(kind, data).map(|id| format!("shell:{id}")))
        .or_else(|| form_id(kind, data).map(|id| format!("form:{id}")))
        .unwrap_or_else(|| format!("location:{}\0{}", event["location"]["directory"], event["location"]["workspaceID"]))
}

#[cfg(test)]
#[tokio::test]
async fn closing_a_workspace_drops_its_pending_resync() {
    let dir = crate::shared::test_dir("bridge-closed-resync");
    let (app, workspace) = super::tests::build_bridge_test_app(&dir, &dir, "127.0.0.1:1".parse().unwrap());
    let routes = Arc::new(Routes {
        resync_admission_probe: Some(|app| {
            assert!(app.inner.is_locked(), "workspace membership must stay locked through resync admission");
        }),
        ..Default::default()
    });
    routes.request_routing_resync(&app, workspace.id, 1);
    routes.request_routing_resync(&app, workspace.id, 1);
    assert!(routes.resyncs.lock().unwrap().1[&workspace.id].timer.is_some());
    app.inner.lock().unwrap().workspaces.clear();
    routes.prune_closed_workspaces(&app);
    routes.request_routing_resync(&app, workspace.id, 1);
    assert!(routes.resyncs.lock().unwrap().1.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(test)]
#[tokio::test]
async fn resync_forgets_stale_recipients_only_in_the_reconciled_workspace() {
    let dir = crate::shared::test_dir("bridge-resync-held");
    let (app, workspace) = super::tests::build_bridge_test_app(&dir, &dir, "127.0.0.1:1".parse().unwrap());
    let routes = Arc::new(Routes::default());
    let other = Uuid::new_v4();
    {
        let mut held = routes.held.lock().unwrap();
        held.remember("ses_moved", workspace.id);
        held.remember("ses_moved", other);
        held.remember("ses_stale", workspace.id);
    }
    routes.request_routing_resync(&app, workspace.id, 0);
    assert!(routes.held.lock().unwrap().has("ses_moved", workspace.id), "stale generations cannot reconcile");
    routes.request_routing_resync(&app, workspace.id, 1);
    let held = routes.held.lock().unwrap();
    assert!(!held.has("ses_moved", workspace.id));
    assert!(held.has("ses_moved", other));
    assert!(!held.sessions.contains_key("ses_stale"));
    let _ = std::fs::remove_dir_all(&dir);
}
