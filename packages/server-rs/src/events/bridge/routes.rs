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

#[cfg(test)]
mod close_tests;

/// A session's directory from its last located event or native read (TS `sessionLocations`).
/// Explicit `session.moved` and `session.deleted` events evict the entry immediately; the TTL
/// bounds out-of-band moves.
pub(super) const LOCATION_TTL: Duration = Duration::from_secs(20);
/// Bound for PTY/shell/form location caches (no TTL, matching TS `ptyLocations`/`shellLocations`/`formLocations`:
/// entries live until their terminal event, reconnect reset, or LRU eviction at the cap).
pub(super) const ENTITY_LOCATION_LIMIT: usize = 1024;
/// Per-workspace resync pulse backoff when routing fails (TS `ROUTING_RESYNC_{MIN,MAX}_MS`).
const ROUTING_RESYNC_MIN: Duration = Duration::from_secs(1);
const ROUTING_RESYNC_MAX: Duration = Duration::from_secs(30);

/// Workspaces that read a session's placement or received its events. A move
/// reaches them even when OpenCode names only the destination.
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
        if let Some(set) = self.sessions.get_mut(session) {
            set.insert(w);
            return;
        }
        self.order.push_back(session.to_owned());
        if self.order.len() > SESSION_RECIPIENT_LIMIT
            && let Some(oldest) = self.order.pop_front()
        {
            self.sessions.remove(&oldest);
        }
        self.sessions.insert(session.to_owned(), HashSet::from([w]));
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CachedLocation {
    Directory(Arc<str>),
    ForeignWorkspace,
}

struct ResyncState {
    next: Instant,
    interval: Duration,
    timer: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Default)]
pub(super) struct EntityLocations {
    order: VecDeque<String>,
    pub(super) entries: HashMap<String, CachedLocation>,
}

impl EntityLocations {
    pub(super) fn get(&self, id: &str) -> Option<CachedLocation> {
        self.entries.get(id).cloned()
    }

    pub(super) fn insert(&mut self, id: &str, loc: CachedLocation) -> Option<String> {
        if let Some(entry) = self.entries.get_mut(id) {
            *entry = loc;
            self.order.retain(|k| k != id);
            self.order.push_back(id.to_owned());
            return None;
        }
        let mut evicted = None;
        while self.entries.len() >= ENTITY_LOCATION_LIMIT {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
                evicted = Some(oldest);
            } else {
                break;
            }
        }
        self.order.push_back(id.to_owned());
        self.entries.insert(id.to_owned(), loc);
        evicted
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

#[derive(Default)]
pub(super) struct LocationCaches {
    pub(super) sessions: HashMap<String, (Instant, CachedLocation)>,
    pty: EntityLocations,
    shell: EntityLocations,
    form: EntityLocations,
    form_sessions: HashMap<String, String>,
}

impl LocationCaches {
    fn clear(&mut self) {
        self.sessions.clear();
        self.pty.clear();
        self.shell.clear();
        self.form.clear();
        self.form_sessions.clear();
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
    data["info"]["cwd"].as_str().filter(|s| !s.is_empty()).map(|dir| CachedLocation::Directory(Arc::from(dir)))
}

fn shell_info_location(kind: &str, data: &Value) -> Option<CachedLocation> {
    if kind != "shell.created" {
        return None;
    }
    data["info"]["cwd"].as_str().filter(|s| !s.is_empty()).map(|dir| CachedLocation::Directory(Arc::from(dir)))
}

#[derive(Default)]
pub(in crate::events) struct Routes {
    pub(super) held: Lock<Held>,
    pub(super) locations: Lock<(u64, LocationCaches)>,
    resyncs: Lock<(u64, HashMap<Uuid, ResyncState>)>,
    #[cfg(test)]
    resync_admission_probe: Option<fn(&App)>,
}

impl Routes {
    pub(super) fn clear_held(&self) {
        let mut held = self.held.lock().unwrap();
        held.sessions.clear();
        held.order.clear();
    }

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
        let Held { order, sessions } = &mut *self.held.lock().unwrap();
        sessions.retain(|_, recipients| {
            recipients.retain(|id| live.contains(id));
            !recipients.is_empty()
        });
        order.retain(|session| sessions.contains_key(session));
    }

    /// Clears cached locations for a new SSE subscription while preserving `held`
    /// recipients (so `session.moved` after reconnect still notifies the old workspace, TS
    /// `instance-events.ts:143-147, 282-309`) and bumps the generation so late workers from an
    /// earlier subscription cannot repopulate stale locations.
    pub(super) fn reset_locations(&self) -> u64 {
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

    pub(super) fn pulse_routing_resync(app: &App, workspace_id: Uuid, app_generation: u64) {
        let store = app.inner.lock().unwrap();
        if store.status != "connected"
            || store.generation != app_generation
            || !store.workspaces.iter().any(|w| w.id == workspace_id)
        {
            return;
        }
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
                        Self::pulse_routing_resync(&app, workspace_id, app_generation);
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
            Self::pulse_routing_resync(app, workspace_id, app_generation);
        }
    }

    /// Pulse prior recipients still open, or all open workspaces if none remain.
    pub(super) fn request_session_resync(self: &Arc<Self>, app: &Shared, session_id: &str, app_generation: u64) {
        let recipients = {
            let store = app.inner.lock().unwrap();
            let held = self.held.lock().unwrap();
            let open = store.workspaces.iter().map(|w| w.id);
            let mut ids: Vec<_> = open.clone().filter(|&id| held.has(session_id, id)).collect();
            if ids.is_empty() {
                ids.extend(open);
            }
            ids
        };
        for id in recipients {
            self.request_routing_resync(app, id, app_generation);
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
        let foreign_located = event["location"].get("workspaceID").is_some();
        let located_dir =
            (!foreign_located).then(|| event["location"]["directory"].as_str().filter(|s| !s.is_empty())).flatten();
        let make_located = || {
            if foreign_located {
                Some(CachedLocation::ForeignWorkspace)
            } else {
                located_dir.map(|dir| CachedLocation::Directory(Arc::from(dir)))
            }
        };
        let pty = pty_id(kind, data);
        let shell = shell_id(kind, data);
        let form = form_id(kind, data);
        if session.is_none() && pty.is_none() && shell.is_none() && form.is_none() {
            return make_located();
        }
        let terminal_session_change = matches!(kind, "session.moved" | "session.deleted");
        let mut guard = self.locations.lock().unwrap();
        if guard.0 != generation {
            return make_located()
                .or_else(|| pty_info_location(kind, data))
                .or_else(|| shell_info_location(kind, data));
        }
        let caches = &mut guard.1;
        let now = Instant::now();
        if let Some(sid) = session
            && terminal_session_change
        {
            caches.sessions.remove(sid);
            let mut evicted = Vec::new();
            caches.form_sessions.retain(|fid, owner| {
                if owner == sid {
                    evicted.push(fid.clone());
                    false
                } else {
                    true
                }
            });
            for fid in evicted {
                caches.form.remove(&fid);
            }
        }
        let located = if foreign_located {
            Some(CachedLocation::ForeignWorkspace)
        } else if let Some(dir) = located_dir {
            let reused = session.and_then(|sid| match caches.sessions.get(sid) {
                Some((_, CachedLocation::Directory(existing))) if existing.as_ref() == dir => {
                    Some(CachedLocation::Directory(Arc::clone(existing)))
                }
                _ => None,
            });
            Some(reused.unwrap_or_else(|| CachedLocation::Directory(Arc::from(dir))))
        } else {
            None
        };
        let mut from_session_cache = false;
        let resolved = located
            .or_else(|| pty.and_then(|id| caches.pty.get(id)))
            .or_else(|| pty_info_location(kind, data))
            .or_else(|| shell.and_then(|id| caches.shell.get(id)))
            .or_else(|| shell_info_location(kind, data))
            .or_else(|| form.and_then(|id| caches.form.get(id)))
            .or_else(|| {
                session.filter(|_| !terminal_session_change).and_then(|sid| {
                    caches.sessions.get(sid).filter(|(until, _)| *until > now).map(|(_, loc)| {
                        from_session_cache = true;
                        loc.clone()
                    })
                })
            });
        if let Some(loc) = &resolved {
            if let Some(sid) = session
                && !terminal_session_change
                && !from_session_cache
            {
                Self::cache(&mut caches.sessions, sid, loc.clone(), now);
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
            if let Some(id) = form {
                if matches!(kind, "form.cancelled" | "form.replied") {
                    caches.form.remove(id);
                    caches.form_sessions.remove(id);
                } else {
                    if let Some(evicted) = caches.form.insert(id, loc.clone()) {
                        caches.form_sessions.remove(&evicted);
                    }
                    if let Some(sid) = session {
                        remember_form_session(&mut caches.form_sessions, id, sid);
                    } else {
                        caches.form_sessions.remove(id);
                    }
                }
            }
        }
        resolved
    }
    pub(super) fn learn(&self, generation: u64, session: &str, loc: CachedLocation) {
        let mut guard = self.locations.lock().unwrap();
        if guard.0 == generation {
            Self::cache(&mut guard.1.sessions, session, loc, Instant::now());
        }
    }
    pub(super) fn learn_form(
        &self,
        generation: u64,
        kind: &str,
        form: &str,
        session: Option<&str>,
        loc: CachedLocation,
    ) {
        let mut guard = self.locations.lock().unwrap();
        if guard.0 == generation {
            if matches!(kind, "form.cancelled" | "form.replied") {
                guard.1.form.remove(form);
                guard.1.form_sessions.remove(form);
            } else {
                if let Some(evicted) = guard.1.form.insert(form, loc) {
                    guard.1.form_sessions.remove(&evicted);
                }
                if let Some(sid) = session {
                    remember_form_session(&mut guard.1.form_sessions, form, sid);
                } else {
                    guard.1.form_sessions.remove(form);
                }
            }
        }
    }

    fn cache(cache: &mut HashMap<String, (Instant, CachedLocation)>, session: &str, loc: CachedLocation, now: Instant) {
        if let Some(entry) = cache.get_mut(session) {
            *entry = (now + LOCATION_TTL, loc);
            return;
        }
        if cache.len() >= SESSION_RECIPIENT_LIMIT {
            cache.retain(|_, (until, _)| *until > now);
            if cache.len() >= SESSION_RECIPIENT_LIMIT {
                return;
            }
        }
        cache.insert(session.to_owned(), (now + LOCATION_TTL, loc));
    }
}

fn remember_form_session(map: &mut HashMap<String, String>, form: &str, session: &str) {
    if let Some(existing) = map.get_mut(form) {
        if existing != session {
            existing.clear();
            existing.push_str(session);
        }
    } else {
        map.insert(form.to_owned(), session.to_owned());
    }
}

fn prefixed(prefix: &str, value: &str) -> String {
    let mut out = String::with_capacity(prefix.len() + value.len());
    out.push_str(prefix);
    out.push_str(value);
    out
}

pub(super) fn event_session_id<'a>(kind: &str, data: &'a Value) -> Option<&'a str> {
    data["sessionID"].as_str().or_else(|| match kind {
        "form.created" => data["form"]["sessionID"].as_str(),
        "experimental.job.updated" => data["info"]["sessionID"].as_str(),
        _ => None,
    })
}

/// FIFO key of a native event (TS `eventKey`): its session, PTY, shell or form, else its location.
pub(super) fn lane(event: &Value) -> String {
    let (kind, data) = (event["type"].as_str().unwrap_or_default(), &event["data"]);
    event_session_id(kind, data)
        .filter(|s| !s.is_empty() && *s != "global")
        .map(|s| prefixed("session:", s))
        .or_else(|| pty_id(kind, data).map(|id| prefixed("pty:", id)))
        .or_else(|| shell_id(kind, data).map(|id| prefixed("shell:", id)))
        .or_else(|| form_id(kind, data).map(|id| prefixed("form:", id)))
        .unwrap_or_else(|| format!("location:{}\0{}", event["location"]["directory"], event["location"]["workspaceID"]))
}

#[cfg(test)]
#[tokio::test]
async fn closing_a_workspace_drops_its_pending_resync_and_session_recipients() {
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
    let remaining = crate::Workspace { id: Uuid::new_v4(), ..workspace.clone() };
    {
        let mut held = routes.held.lock().unwrap();
        held.remember("ses_shared", remaining.id);
        held.remember("ses_shared", workspace.id);
        held.remember("ses_closed", workspace.id);
    }
    app.inner.lock().unwrap().workspaces = vec![remaining.clone()];
    routes.prune_closed_workspaces(&app);
    routes.request_routing_resync(&app, workspace.id, 1);
    assert!(routes.resyncs.lock().unwrap().1.is_empty());
    {
        let held = routes.held.lock().unwrap();
        assert_eq!(held.sessions["ses_shared"], HashSet::from([remaining.id]));
        assert!(!held.sessions.contains_key("ses_closed"));
        assert_eq!(held.order, ["ses_shared"]);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
