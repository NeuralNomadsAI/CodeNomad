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
/// Short TTL for cached `(workspace_id, raw_directory, inventory_revision)` event ownership checks.
/// Invalidated immediately on `inventory_revision` changes, `worktree.*`, `session.moved`,
/// `session.deleted`, workspace close, or reconnect.
pub(super) const OWNERSHIP_TTL: Duration = Duration::from_secs(4);
/// Hard cap on cached ownership entries across open workspaces.
pub(super) const OWNERSHIP_CACHE_LIMIT: usize = 1024;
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CachedLocation {
    Directory(String),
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

    pub(super) fn insert(&mut self, id: &str, loc: CachedLocation) {
        if self.entries.contains_key(id) {
            self.order.retain(|k| k != id);
        } else {
            while self.entries.len() >= ENTITY_LOCATION_LIMIT {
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

#[derive(Default)]
pub(super) struct LocationCaches {
    pub(super) sessions: HashMap<String, (Instant, CachedLocation)>,
    pty: EntityLocations,
    shell: EntityLocations,
    form: EntityLocations,
}

impl LocationCaches {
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

struct OwnershipEntry {
    revision: (u64, u64),
    endpoint: std::sync::Weak<crate::opencode::Endpoint>,
    ownership: crate::worktrees::EventOwnership,
    until: Instant,
    seq: u64,
}

#[derive(Default)]
struct OwnershipCache {
    seq: u64,
    total: usize,
    by_workspace: HashMap<Uuid, HashMap<Arc<str>, OwnershipEntry>>,
}

impl OwnershipCache {
    fn get(
        &self,
        workspace_id: Uuid,
        directory: &str,
        revision: (u64, u64),
        endpoint: &Arc<crate::opencode::Endpoint>,
        now: Instant,
    ) -> Option<crate::worktrees::EventOwnership> {
        let entry = self.by_workspace.get(&workspace_id)?.get(directory)?;
        if entry.revision != revision || entry.until <= now {
            return None;
        }
        entry.endpoint.upgrade().filter(|ep| Arc::ptr_eq(ep, endpoint)).map(|_| entry.ownership)
    }

    fn insert(
        &mut self,
        workspace_id: Uuid,
        directory: &str,
        revision: (u64, u64),
        endpoint: &Arc<crate::opencode::Endpoint>,
        ownership: crate::worktrees::EventOwnership,
        now: Instant,
    ) {
        if ownership == crate::worktrees::EventOwnership::Unavailable {
            return;
        }
        let exists = self.by_workspace.get(&workspace_id).is_some_and(|dirs| dirs.contains_key(directory));
        if !exists && self.total >= OWNERSHIP_CACHE_LIMIT {
            self.prune(now);
            if self.total >= OWNERSHIP_CACHE_LIMIT {
                self.evict_oldest();
            }
        }
        self.seq = self.seq.wrapping_add(1);
        let entry = OwnershipEntry {
            revision,
            endpoint: Arc::downgrade(endpoint),
            ownership,
            until: now + OWNERSHIP_TTL,
            seq: self.seq,
        };
        let dirs = self.by_workspace.entry(workspace_id).or_default();
        if let Some(slot) = dirs.get_mut(directory) {
            *slot = entry;
        } else {
            dirs.insert(Arc::from(directory), entry);
            self.total += 1;
        }
    }

    fn prune(&mut self, now: Instant) {
        let mut total = 0usize;
        self.by_workspace.retain(|_, dirs| {
            dirs.retain(|_, entry| entry.until > now && entry.endpoint.strong_count() > 0);
            total += dirs.len();
            !dirs.is_empty()
        });
        self.total = total;
    }

    fn evict_oldest(&mut self) {
        let oldest = self
            .by_workspace
            .iter()
            .flat_map(|(&ws_id, dirs)| dirs.iter().map(move |(dir, entry)| (entry.seq, ws_id, Arc::clone(dir))))
            .min_by_key(|(seq, _, _)| *seq);
        if let Some((_, ws_id, dir)) = oldest
            && let Some(dirs) = self.by_workspace.get_mut(&ws_id)
            && dirs.remove(&dir).is_some()
        {
            self.total = self.total.saturating_sub(1);
            if dirs.is_empty() {
                self.by_workspace.remove(&ws_id);
            }
        }
    }

    fn retain_workspaces(&mut self, live: &HashSet<Uuid>) {
        let mut total = 0usize;
        self.by_workspace.retain(|id, dirs| {
            let keep = live.contains(id);
            if keep {
                total += dirs.len();
            }
            keep
        });
        self.total = total;
    }

    fn clear(&mut self) {
        self.by_workspace.clear();
        self.total = 0;
    }
}

#[derive(Default)]
pub(super) struct Routes {
    pub(super) held: Lock<Held>,
    pub(super) locations: Lock<(u64, LocationCaches)>,
    ownership: Lock<OwnershipCache>,
    resyncs: Lock<(u64, HashMap<Uuid, ResyncState>)>,
    #[cfg(test)]
    resync_admission_probe: Option<fn(&App)>,
    #[cfg(test)]
    pub(super) ownership_live_checks: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    pub(super) preresolve_checks: std::sync::atomic::AtomicUsize,
}

impl Routes {
    pub(super) fn cached_ownership(
        &self,
        workspace_id: Uuid,
        directory: &str,
        revision: (u64, u64),
        endpoint: &Arc<crate::opencode::Endpoint>,
    ) -> Option<crate::worktrees::EventOwnership> {
        self.ownership.lock().unwrap().get(workspace_id, directory, revision, endpoint, Instant::now())
    }

    pub(super) fn remember_ownership(
        &self,
        workspace_id: Uuid,
        directory: &str,
        revision: (u64, u64),
        endpoint: &Arc<crate::opencode::Endpoint>,
        ownership: crate::worktrees::EventOwnership,
    ) {
        self.ownership.lock().unwrap().insert(workspace_id, directory, revision, endpoint, ownership, Instant::now());
    }

    pub(super) fn all_ownership_cached(
        &self,
        revisions: &[(Uuid, (u64, u64))],
        endpoint: &Arc<crate::opencode::Endpoint>,
        directory: &str,
    ) -> bool {
        let now = Instant::now();
        let cache = self.ownership.lock().unwrap();
        revisions.iter().all(|&(ws_id, rev)| cache.get(ws_id, directory, rev, endpoint, now).is_some())
    }

    pub(super) fn invalidate_ownership(&self) {
        self.ownership.lock().unwrap().clear();
    }

    #[cfg(test)]
    pub(super) fn ownership_cache_len(&self) -> usize {
        self.ownership.lock().unwrap().total
    }

    #[cfg(test)]
    pub(super) fn expire_ownership_for_test(&self, workspace_id: Uuid, directory: &str) {
        if let Some(entry) =
            self.ownership.lock().unwrap().by_workspace.get_mut(&workspace_id).and_then(|dirs| dirs.get_mut(directory))
        {
            entry.until = Instant::now() - Duration::from_millis(1);
        }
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
        self.ownership.lock().unwrap().retain_workspaces(&live);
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
        self.invalidate_ownership();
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

    /// An unresolvable session event pulses the recipients it reached before, or every open
    /// workspace when it reached none (TS `instance-events.ts:418-426`).
    pub(super) fn request_session_resync(self: &Arc<Self>, app: &Shared, session_id: &str, app_generation: u64) {
        let known = self.held.lock().unwrap().sessions.get(session_id).cloned();
        let open: Vec<Uuid> = app.inner.lock().unwrap().workspaces.iter().map(|w| w.id).collect();
        for id in open {
            if known.as_ref().is_none_or(|set| set.contains(&id)) {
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
        let located = if event["location"].get("workspaceID").is_some() {
            Some(CachedLocation::ForeignWorkspace)
        } else {
            event["location"]["directory"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|dir| CachedLocation::Directory(dir.to_owned()))
        };
        let pty = pty_id(kind, data);
        let shell = shell_id(kind, data);
        let form = form_id(kind, data);
        if session.is_none() && pty.is_none() && shell.is_none() && form.is_none() {
            return located;
        }
        let terminal_session_change = matches!(kind, "session.moved" | "session.deleted");
        if terminal_session_change {
            self.invalidate_ownership();
        }
        let mut guard = self.locations.lock().unwrap();
        if guard.0 != generation {
            return located.or_else(|| pty_info_location(kind, data)).or_else(|| shell_info_location(kind, data));
        }
        let caches = &mut guard.1;
        let now = Instant::now();
        if let Some(sid) = session
            && terminal_session_change
        {
            caches.sessions.remove(sid);
        }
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
                } else {
                    caches.form.insert(id, loc.clone());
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
    pub(super) fn learn_form(&self, generation: u64, kind: &str, form: &str, loc: CachedLocation) {
        let mut guard = self.locations.lock().unwrap();
        if guard.0 == generation {
            if matches!(kind, "form.cancelled" | "form.replied") {
                guard.1.form.remove(form);
            } else {
                guard.1.form.insert(form, loc);
            }
        }
    }

    fn cache(cache: &mut HashMap<String, (Instant, CachedLocation)>, session: &str, loc: CachedLocation, now: Instant) {
        if cache.len() >= SESSION_RECIPIENT_LIMIT && !cache.contains_key(session) {
            cache.retain(|_, (until, _)| *until > now);
            if cache.len() >= SESSION_RECIPIENT_LIMIT {
                return;
            }
        }
        cache.insert(session.to_owned(), (now + LOCATION_TTL, loc));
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
