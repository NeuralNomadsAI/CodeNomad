//! Local-view leases for the native OpenCode browser attachment.
mod attachment;
mod channel;
mod diagnostics;
mod tab;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode as Status},
    routing::put,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{sync::watch, task::JoinSet, time::Instant};
use tokio_util::sync::{CancellationToken, DropGuard};
use uuid::Uuid;

use crate::{Error, Shared, auth_types::BrowserHoldCaller, error, host::native_parent, opencode::Endpoint};

pub(crate) const CONTROL_EVENT: &str = "rpc.experimental.browser.control";
const HOLD: Duration = Duration::from_secs(45);
/// How long a preview opened from another device waits for this computer's page.
const PAGE_WAIT: Duration = Duration::from_secs(2);
const SWEEP: Duration = Duration::from_secs(5);
/// How long a browser call waits for a view: a conversation that just began to run can call before its lease arrives.
const LEASE_WAIT: Duration = Duration::from_secs(5);
const MAX_SESSIONS: usize = 16;
const UNAVAILABLE: &str = "Browser automation is unavailable in this host";

pub(crate) struct EventSource {
    endpoint: Arc<Endpoint>,
    ended: CancellationToken,
}

#[derive(Default)]
pub(crate) struct Holds {
    registry: Mutex<Registry>,
    source: watch::Sender<Option<Arc<EventSource>>>,
    connections: Mutex<HashMap<Uuid, Arc<attachment::Controls>>>,
    wake: tokio::sync::Notify,
    viewed: tokio::sync::Notify,
    /// The tab each conversation was last written to from.
    pub(crate) last_tabs: crate::last_tab::LastTabs,
    #[cfg(test)]
    fixture_host: std::sync::atomic::AtomicBool,
}

#[derive(Default)]
struct Registry {
    views: HashMap<Uuid, Hold>,
    sessions: HashMap<String, watch::Sender<Vec<String>>>,
    /// Sessions that ran or had a preview: their attachment stays once no view holds it, so that OpenCode does not
    /// take the browser from a conversation between two turns. The number orders those without a view by when the
    /// last one left.
    lasting: HashMap<String, Option<u64>>,
    /// Since when no view holds anything: after a whole lease of it, no window is there to serve.
    unheld: Option<Instant>,
    workers: JoinSet<()>,
    closed: bool,
    sequence: u64,
}

struct Hold {
    workspace: String,
    session: String,
    expires: Instant,
    sequence: u64,
    idle: bool,
    replaced: bool,
    /// The window runs on this computer.
    local: bool,
    channel: Option<Arc<channel::Window>>,
}

impl Drop for Hold {
    fn drop(&mut self) {
        if let Some(channel) = &self.channel {
            channel.retire();
        }
    }
}

/// A window that can serve a session.
struct Candidate {
    id: Uuid,
    local: bool,
    workspace: String,
    window: Arc<channel::Window>,
}

impl Registry {
    fn sync(&mut self, now: Instant) {
        self.views.retain(|_, hold| hold.expires > now);
        let since = self.unheld.unwrap_or(now);
        self.unheld = self.views.is_empty().then_some(since);
        let gone = self.unheld.is_some_and(|since| now >= since + HOLD);
        let (lasting, sequence) = (&mut self.lasting, &mut self.sequence);
        self.sessions.retain(|session, tx| {
            let holders = self.views.values().filter(|hold| &hold.session == session).collect::<Vec<_>>();
            if holders.is_empty() {
                // The attachment keeps the projects it last had; its worker sees nothing change.
                if !gone
                    && !tx.is_closed()
                    && let Some(left) = lasting.get_mut(session)
                {
                    left.get_or_insert_with(|| {
                        *sequence += 1;
                        *sequence
                    });
                    return true;
                }
                tx.send_replace(Vec::new());
                return false;
            }
            if let Some(left) = lasting.get_mut(session) {
                *left = None;
            }
            let mut workspaces = HashMap::new();
            for hold in holders {
                let earliest = workspaces.entry(&hold.workspace).or_insert(hold.sequence);
                *earliest = (*earliest).min(hold.sequence);
            }
            let mut workspaces: Vec<_> = workspaces.into_iter().collect();
            workspaces.sort_unstable_by_key(|(_, sequence)| *sequence);
            let holders: Vec<_> = workspaces.into_iter().rev().map(|(workspace, _)| workspace.clone()).collect();
            tx.send_if_modified(|previous| {
                if *previous == holders {
                    return false;
                }
                *previous = holders;
                true
            });
            true
        });
        let sessions = &self.sessions;
        self.lasting.retain(|session, _| sessions.contains_key(session));
        while self.sessions.len() > MAX_SESSIONS && self.evict() {}
        while self.workers.try_join_next().is_some() {}
    }

    /// Gives up the attachment that has been without a view the longest.
    fn evict(&mut self) -> bool {
        let oldest = self.lasting.iter().filter_map(|(session, left)| Some(((*left)?, session))).min();
        oldest.map(|(_, session)| session.clone()).is_some_and(|session| self.close(&session))
    }

    /// Closes an attachment no view holds.
    fn close(&mut self, session: &str) -> bool {
        if !matches!(self.lasting.get(session), Some(Some(_))) {
            return false;
        }
        self.lasting.remove(session);
        if let Some(tx) = self.sessions.remove(session) {
            tx.send_replace(Vec::new());
        }
        true
    }

    fn close_without_project(&mut self, open: impl Fn(&str) -> bool) {
        let left: Vec<_> = self
            .sessions
            .iter()
            .filter(|(_, tx)| !tx.borrow().iter().any(|workspace| open(workspace)))
            .map(|(session, _)| session.clone())
            .collect();
        for session in left {
            self.close(&session);
        }
    }

    fn put(&mut self, id: Uuid, body: Target, now: Instant, rune: bool) -> Result<bool, &'static str> {
        if self.closed {
            return Err(UNAVAILABLE);
        }
        self.sync(now);
        if let Some(previous) = self.views.get_mut(&id)
            && previous.session == body.session_id
            && previous.workspace == body.workspace_id
            && previous.channel.is_some() == rune
        {
            previous.expires = now + HOLD;
            previous.idle = body.idle;
            previous.local = body.local;
            if let (Some(channel), Some(has_preview)) = (&previous.channel, body.has_preview) {
                channel.renew_preview(has_preview);
            }
            if !body.idle {
                self.lasting.entry(body.session_id).or_default();
            }
            return Ok(!previous.replaced);
        }
        let previous = self.views.get(&id);
        let replaces_session = previous.is_some_and(|previous| {
            previous.session != body.session_id
                && self.sessions.contains_key(&previous.session)
                && !self.views.iter().any(|(key, hold)| *key != id && hold.session == previous.session)
        });
        // An attachment no view holds gives its place first; only then does work displace an idle view.
        if self.sessions.len() >= MAX_SESSIONS
            && !self.sessions.contains_key(&body.session_id)
            && !replaces_session
            && !self.evict()
        {
            let victim =
                self.views
                    .values()
                    .filter(|hold| !body.idle && hold.idle)
                    .filter(|candidate| {
                        self.sessions.contains_key(&candidate.session)
                            && self.views.values().filter(|hold| hold.session == candidate.session).all(|hold| {
                                hold.idle && hold.channel.as_ref().is_some_and(|window| window.can_preempt())
                            })
                    })
                    .min_by_key(|hold| hold.sequence)
                    .map(|hold| hold.session.clone())
                    .ok_or("Too many attached browser sessions")?;
            self.views.retain(|_, hold| hold.session != victim);
            self.lasting.remove(&victim);
            self.sync(now);
        }
        self.sequence += 1;
        if !body.idle {
            self.lasting.entry(body.session_id.clone()).or_default();
        }
        self.views.insert(
            id,
            Hold {
                workspace: body.workspace_id,
                session: body.session_id,
                expires: now + HOLD,
                sequence: self.sequence,
                idle: body.idle,
                replaced: false,
                local: body.local,
                channel: rune.then(|| {
                    let channel = Arc::new(channel::Window::default());
                    channel.renew_preview(body.has_preview.unwrap_or(false));
                    channel
                }),
            },
        );
        Ok(true)
    }
}

impl Holds {
    fn acquire(&self, app: &Shared, id: Uuid, body: Target, rune: bool) -> Result<(), &'static str> {
        let mut registry = self.registry.lock().unwrap();
        let now = Instant::now();
        let session = body.session_id.clone();
        let attach = registry.put(id, body, now, rune)?;
        if attach && !registry.sessions.contains_key(&session) {
            for hold in registry.views.values_mut().filter(|hold| hold.session == session) {
                hold.replaced = false;
            }
            let (tx, rx) = watch::channel(Vec::new());
            registry.sessions.insert(session.clone(), tx);
            registry.workers.spawn(attachment::run(app.clone(), session, rx, self.source.subscribe()));
        }
        registry.sync(now);
        drop(registry);
        self.wake.notify_one();
        self.viewed.notify_waiters();
        Ok(())
    }

    /// Whether a view holds `session`, waiting `LEASE_WAIT` at most for one.
    async fn view(&self, session: &str) -> bool {
        tokio::time::timeout(LEASE_WAIT, async {
            loop {
                let viewed = self.viewed.notified();
                tokio::pin!(viewed);
                viewed.as_mut().enable();
                let now = Instant::now();
                let held = self
                    .registry
                    .lock()
                    .unwrap()
                    .views
                    .values()
                    .any(|hold| hold.session == session && hold.expires > now);
                if held {
                    return;
                }
                viewed.await;
            }
        })
        .await
        .is_ok()
    }

    fn close_unviewed(&self, session: &str) -> bool {
        self.registry.lock().unwrap().close(session)
    }

    pub(super) fn retire_replaced(&self, session: &str, holders: watch::Receiver<Vec<String>>) {
        let mut registry = self.registry.lock().unwrap();
        drop(holders);
        if registry.sessions.get(session).is_some_and(watch::Sender::is_closed) {
            registry.sessions.remove(session);
            for hold in registry.views.values_mut().filter(|hold| hold.session == session) {
                hold.replaced = true;
            }
        }
        while registry.workers.try_join_next().is_some() {}
    }

    fn channel(&self, id: Uuid) -> Option<Arc<channel::Window>> {
        let registry = self.registry.lock().unwrap();
        let hold = registry.views.get(&id)?;
        (hold.expires > Instant::now()).then_some(())?;
        hold.channel.clone()
    }

    /// The page this computer's application shows for `session`, if it has one.
    pub(crate) async fn open_page(&self, session: &str) -> Option<String> {
        let windows: Vec<_> = {
            let now = Instant::now();
            let registry = self.registry.lock().unwrap();
            let mut held: Vec<_> = registry
                .views
                .values()
                .filter(|hold| hold.expires > now && hold.local && hold.session == session)
                .collect();
            held.sort_unstable_by_key(|hold| std::cmp::Reverse(hold.sequence));
            held.into_iter().filter_map(|hold| Some((hold.workspace.clone(), hold.channel.clone()?))).collect()
        };
        let deadline = Instant::now() + PAGE_WAIT;
        for (workspace, window) in windows {
            let params = json!({"sessionID": session, "workspaceIDs": [workspace]});
            // An agent's command may hold the window for a moment.
            let shown = tokio::time::timeout_at(deadline, async {
                loop {
                    if let Ok(shown) = window.call("browser.probe", params.clone(), PAGE_WAIT).await {
                        return shown;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            });
            if let Ok(shown) = shown.await
                && shown["available"] == true
                && shown["proxied"] == false
                && let Some(url) = shown["url"].as_str().filter(|url| url.starts_with("http"))
            {
                return Some(url.to_owned());
            }
        }
        None
    }

    /// The session's windows, the latest first.
    fn windows(&self, session: &str, owners: &[String]) -> (Vec<Candidate>, bool) {
        let now = Instant::now();
        let registry = self.registry.lock().unwrap();
        let mut candidates: Vec<_> = registry
            .views
            .iter()
            .filter(|(_, hold)| hold.expires > now && hold.session == session && owners.contains(&hold.workspace))
            .collect();
        candidates.sort_unstable_by_key(|(_, hold)| std::cmp::Reverse(hold.sequence));
        let legacy = candidates.iter().any(|(_, hold)| hold.channel.is_none());
        let windows = candidates
            .into_iter()
            .filter_map(|(id, hold)| {
                let workspace = hold.workspace.clone();
                Some(Candidate { id: *id, local: hold.local, workspace, window: hold.channel.clone()? })
            })
            .collect();
        (windows, legacy)
    }

    fn release(&self, id: Uuid) {
        let mut registry = self.registry.lock().unwrap();
        registry.views.remove(&id);
        registry.sync(Instant::now());
    }

    pub(crate) fn event_source(&self, endpoint: Arc<Endpoint>) -> DropGuard {
        let ended = CancellationToken::new();
        self.source.send_replace(Some(Arc::new(EventSource { endpoint, ended: ended.clone() })));
        ended.drop_guard()
    }

    pub(crate) fn control(&self, endpoint: &Arc<Endpoint>, data: &Value) {
        let Some(id) = data["connectionID"].as_str().and_then(|id| Uuid::parse_str(id).ok()) else { return };
        let entry = self.connections.lock().unwrap().get(&id).cloned();
        if let Some(entry) = entry.filter(|entry| Arc::ptr_eq(endpoint, &entry.source.endpoint)) {
            entry.submit(data);
        }
    }

    pub(crate) async fn run(app: Shared, shutdown: CancellationToken) {
        loop {
            let notified = app.native_browser.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let active = {
                let registry = app.native_browser.registry.lock().unwrap();
                !registry.views.is_empty() || !registry.sessions.is_empty() || !registry.workers.is_empty()
            };
            if !active {
                tokio::select! {
                    biased;
                    _ = shutdown.cancelled() => break,
                    _ = notified => {}
                }
                continue;
            }
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => break,
                _ = tokio::time::sleep(SWEEP) => {
                    let mut registry = app.native_browser.registry.lock().unwrap();
                    registry.sync(Instant::now());
                    registry.close_without_project(|workspace| app.workspace(workspace).is_ok());
                }
            }
        }
        let mut workers = {
            let mut registry = app.native_browser.registry.lock().unwrap();
            registry.closed = true;
            registry.views.clear();
            registry.lasting.clear();
            registry.sync(Instant::now());
            std::mem::take(&mut registry.workers)
        };
        workers.shutdown().await;
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Target {
    workspace_id: String,
    session_id: String,
    #[serde(default)]
    idle: bool,
    has_preview: Option<bool>,
    #[serde(skip)]
    local: bool,
}

fn hold_id(raw: &str) -> Result<Uuid, Error> {
    Uuid::parse_str(raw)
        .ok()
        .filter(|id| {
            raw.len() == 36
                && (id.is_nil()
                    || id.as_u128() == u128::MAX
                    || id.get_variant() == uuid::Variant::RFC4122 && (1..=8).contains(&id.get_version_num()))
        })
        .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid browser hold"))
}

pub(crate) const PREFIX: &str = "/api/native-browser/holds/";

pub(crate) fn routes() -> Router<Shared> {
    Router::new().route("/api/native-browser/holds/{hold_id}", put(acquire).delete(release)).merge(channel::routes())
}

async fn acquire(
    State(app): State<Shared>,
    caller: Option<Extension<BrowserHoldCaller>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    payload: Result<Json<Target>, JsonRejection>,
) -> Result<Status, Error> {
    let caller = admitted(caller)?;
    let rune = headers.get(channel::HEADER).is_some_and(|header| header == "1");
    // Without a window of its own, a hold is served by this host's: a local view's privilege.
    if !caller.local && !rune {
        return Err(local_only());
    }
    let id = hold_id(&id)?;
    let Json(mut body) = payload
        .ok()
        .filter(|Json(body)| {
            [&body.workspace_id, &body.session_id].into_iter().all(|id| (1..=256).contains(&id.encode_utf16().count()))
        })
        .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid browser hold"))?;
    let available = rune || native_parent::available() && !crate::config::native_browser_automation_unavailable();
    #[cfg(test)]
    let available = available || app.native_browser.fixture_host.load(std::sync::atomic::Ordering::Relaxed);
    if !available {
        return Err(error(Status::CONFLICT, UNAVAILABLE));
    }
    body.local = caller.local;
    app.native_browser.acquire(&app, id, body, rune).map_err(|why| error(Status::CONFLICT, why))?;
    Ok(Status::NO_CONTENT)
}

async fn release(
    State(app): State<Shared>,
    caller: Option<Extension<BrowserHoldCaller>>,
    Path(id): Path<String>,
) -> Result<Status, Error> {
    admitted(caller)?;
    app.native_browser.release(hold_id(&id)?);
    Ok(Status::NO_CONTENT)
}

fn local_only() -> Error {
    error(Status::FORBIDDEN, "Local views only")
}

fn admitted(caller: Option<Extension<BrowserHoldCaller>>) -> Result<BrowserHoldCaller, Error> {
    caller.map(|Extension(caller)| caller).ok_or_else(local_only)
}

#[cfg(test)]
mod tests;
