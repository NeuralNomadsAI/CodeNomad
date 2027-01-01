use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    EventSource,
    tab::{self, Tab},
};
use crate::{App, Shared};

const RETRY: Duration = Duration::from_secs(2);
const UNAVAILABLE_RETRY: Duration = Duration::from_secs(15);
static ATTACH_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .build()
        .expect("native browser RPC transport")
});

pub(super) async fn run(
    app: Shared,
    session: String,
    mut holders: watch::Receiver<Vec<String>>,
    mut events: watch::Receiver<Option<Arc<EventSource>>>,
) {
    let mut unavailable = 0;
    let mut first = true;
    // Outlives each attempt: a tab ID survives a change of owner.
    let mut tab = Tab::new(&session, &app.native_browser);
    loop {
        // An attachment no view holds is never opened again: the conversation may have been deleted or moved, or
        // another window or host may have taken it.
        if !std::mem::take(&mut first) && app.native_browser.close_unviewed(&session) {
            return;
        }
        let projects = holders.borrow_and_update().clone();
        if projects.is_empty() {
            return;
        }
        let source = events.borrow_and_update().clone().filter(|source| !source.ended.is_cancelled());
        let Some(source) = source else {
            tokio::select! {
                _ = holders.changed() => {},
                _ = events.changed() => {},
            }
            continue;
        };
        let result = tokio::select! {
            biased;
            _ = source.ended.cancelled() => continue,
            _ = app.native.wait_retired(&source.endpoint) => {
                tokio::select! {
                    _ = events.changed() => {},
                    _ = holders.changed() => {},
                }
                continue;
            },
            result = attempt(&app, &session, &source, &mut tab, holders.clone(), projects) => result,
        };
        let retry = match result {
            Attempt::Replaced => {
                app.native_browser.retire_replaced(&session, holders);
                return;
            }
            Attempt::Retarget => continue,
            Attempt::Incompatible => UNAVAILABLE_RETRY,
            Attempt::Retry { missing } => {
                if missing {
                    unavailable += 1;
                } else {
                    unavailable = 0;
                }
                if unavailable > 5 { UNAVAILABLE_RETRY } else { RETRY }
            }
        };
        tokio::select! {
            _ = holders.changed() => {},
            _ = events.changed() => {},
            _ = tokio::time::sleep(retry) => {},
        }
    }
}

enum Attempt {
    Replaced,
    Retarget,
    Incompatible,
    Retry { missing: bool },
}

async fn attempt(
    app: &App,
    session: &str,
    source: &Arc<EventSource>,
    tab: &mut Tab<'_>,
    mut holders: watch::Receiver<Vec<String>>,
    projects: Vec<String>,
) -> Attempt {
    let retry = Attempt::Retry { missing: false };
    let location = tokio::select! {
        biased;
        _ = holders.changed() => return Attempt::Retarget,
        location = directory(app, source, session) => location,
    };
    let Some(directory) = location else { return retry };
    let owners = tokio::select! {
        biased;
        _ = holders.changed() => return Attempt::Retarget,
        owners = verified(app, &projects, &directory) => owners,
    };
    let Some(mut owner) = owners.into_iter().next() else { return retry };
    // Older daemons attach but their blanket grant overrides a configured browser deny.
    let info = async {
        let response = app
            .native
            .client
            .get(source.endpoint.url.join("/api/info").unwrap())
            .basic_auth("opencode", Some(&source.endpoint.password))
            .timeout(Duration::from_secs(4))
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?;
        crate::opencode::read_json(response, 64 * 1024).await.ok()
    };
    let Some(info) = (tokio::select! {
        biased;
        _ = holders.changed() => return Attempt::Retarget,
        info = info => info,
    }) else {
        return retry;
    };
    let version = info["version"].as_str().unwrap_or("");
    if crate::meta::releases::compare_versions(version, crate::opencode::admission::MINIMUM_VERSION).is_lt() {
        return Attempt::Incompatible;
    }
    let connection = Connection { app, session, source, id: Uuid::new_v4(), directory: &directory };
    let (entry, mut inbox) = Controls::new(session, source.clone());
    app.native_browser.connections.lock().unwrap().insert(connection.id, entry.clone());
    let _registration = Registration(&app.native_browser, connection.id);
    let mut live_holders = holders.clone();
    tokio::select! {
        biased;
        _ = entry.overflow.cancelled() => retry,
        // No tab owns the connection: when the one it leans on leaves, another verified one takes over, and the
        // pages are published again after the command in progress.
        _ = async {
            while holders.changed().await.is_ok() {
                if holders.borrow().contains(&owner) {
                    continue;
                }
                let Some(next) = current(app, &mut holders, &directory).await.into_iter().next() else { break };
                owner = next;
                if entry.queue.try_send(Control::Attached).is_err() {
                    entry.overflow.cancel();
                }
            }
        } => Attempt::Retarget,
        outcome = connection.rpc("attach", json!({ "version": 4 })) => match outcome {
            Ok(value) if value == "replaced" => Attempt::Replaced,
            Err(error) => Attempt::Retry { missing: error == "rpc.unavailable" },
            _ => retry,
        },
        _ = async {
            while let Some(control) = inbox.recv().await {
                match control {
                    Control::Attached => {
                        if let Ok(owners) = connection.owners(&mut live_holders).await {
                            let _ = connection.publish(tab, &owners).await;
                        } else { break; }
                    }
                    Control::Command(id, cancelled) => {
                        let keep = tokio::select! {
                            biased;
                            _ = cancelled.cancelled() => true,
                            keep = connection.command(tab, &id, &mut live_holders) => keep,
                        };
                        entry.pending.lock().unwrap().active.remove(&id);
                        if !keep { break; }
                    }
                    Control::Explicit(request) => {
                        if let Ok(owners) = connection.owners(&mut live_holders).await {
                            connection.explicit(tab, &owners, request).await;
                        } else { break; }
                    }
                }
            }
        } => Attempt::Retarget,
    }
}

/// The session's local directory. A failed read is a miss the caller retries, never a fault to
/// report.
pub(super) async fn directory(app: &App, source: &EventSource, session: &str) -> Option<String> {
    let read = crate::opencode::session_record_at(app, &source.endpoint, session);
    let record = crate::diagnostics::suppress(read).await.ok()?;
    let place = record.get("location")?;
    (place.get("workspaceID").is_none()).then_some(())?;
    Some(place["directory"].as_str()?.to_owned())
}

pub(super) async fn verified(app: &App, holders: &[String], directory: &str) -> Vec<String> {
    let mut owners = Vec::new();
    for holder in holders {
        if let Ok(workspace) = app.workspace(holder)
            && crate::worktrees::ownership::resolve_checked(app, &workspace, directory, true)
                .await
                .is_ok_and(|r| r.is_some())
            && app.workspace(holder).is_ok()
        {
            owners.push(holder.clone());
        }
    }
    owners
}

/// The verified owners of the list as it is now: a change during the check starts it again.
async fn current(app: &App, holders: &mut watch::Receiver<Vec<String>>, directory: &str) -> Vec<String> {
    loop {
        let projects = holders.borrow_and_update().clone();
        tokio::select! {
            biased;
            Ok(()) = holders.changed() => continue,
            owners = verified(app, &projects, directory) => return owners,
        }
    }
}

struct Connection<'a> {
    app: &'a App,
    session: &'a str,
    source: &'a EventSource,
    directory: &'a str,
    id: Uuid,
}

impl Connection<'_> {
    /// The verified owners, or why there are none, for the server log.
    async fn owners(&self, holders: &mut watch::Receiver<Vec<String>>) -> Result<Vec<String>, &'static str> {
        let mut late = "reading the conversation's directory timed out";
        let read = tokio::time::timeout(Duration::from_secs(5), async {
            match directory(self.app, self.source, self.session).await {
                None => return Err("the conversation's directory was unreadable or remote"),
                Some(directory) if directory != self.directory => return Err("the conversation moved"),
                Some(_) => late = "checking the open projects timed out",
            }
            let owners = current(self.app, holders, self.directory).await;
            if owners.is_empty() { Err("no open project owns the directory") } else { Ok(owners) }
        })
        .await;
        read.unwrap_or(Err(late))
    }

    async fn rpc(&self, method: &str, mut input: Value) -> Result<Value, String> {
        let endpoint = &self.source.endpoint;
        let client = if method == "attach" { &*ATTACH_CLIENT } else { self.app.native.client_for(endpoint) };
        let mut request = client
            .post(endpoint.url.join(&format!("/api/rpc/experimental.browser/{method}")).unwrap())
            .basic_auth("opencode", Some(&endpoint.password))
            .query(&[("location[directory]", self.directory)]);
        if method != "attach" {
            request = request.timeout(Duration::from_secs(5));
        }
        input["sessionID"] = json!(self.session);
        input["connectionID"] = json!(self.id);
        if self.source.ended.is_cancelled() || !self.app.native.current(endpoint) {
            return Err("OpenCode connection ended".into());
        }
        let response = request.json(&json!({"input":input})).send().await.map_err(|_| "Browser RPC unavailable")?;
        let status = response.status();
        // A command can carry up to 5 MiB of upload bytes as base64.
        let limit = if method == "command" { 8 * 1024 * 1024 } else { 1024 * 1024 };
        let body = crate::opencode::read_json(response, limit).await.map_err(|_| "Invalid browser RPC response")?;
        if !status.is_success() {
            return Err(body["type"].as_str().unwrap_or("Browser RPC refused").chars().take(200).collect());
        }
        if matches!(method, "state" | "result") && body.is_object() {
            return Ok(Value::Null); // The generated RPC handler omits `output` for Void.
        }
        body.get("output").cloned().ok_or_else(|| "Browser RPC returned no output".into())
    }

    async fn publish(&self, tab: &mut Tab<'_>, owners: &[String]) -> Result<(), String> {
        tab.refresh(owners).await;
        self.rpc("state", json!({ "state": tab.state() })).await?;
        Ok(())
    }

    /// `codenomad.preview`, serialized with the browser commands on the same pages.
    async fn explicit(&self, tab: &mut Tab<'_>, owners: &[String], request: Explicit) {
        // A cancelled call opens nothing.
        if request.reply.is_closed() {
            return;
        }
        let answer = match request.open {
            Some((window, action)) => {
                tab.refresh(owners).await;
                if request.reply.is_closed() {
                    return;
                }
                let outcome = tab.open_on(window, &json!({ "action": action }), owners).await;
                let published = self.publish(tab, owners).await;
                if outcome["type"] != "success" {
                    Err(outcome["message"].as_str().unwrap_or("The preview did not open").to_owned())
                } else if published.is_err() {
                    Err("The preview opened, but the browser tabs could not be published. Call browser.tabs.list({})."
                        .into())
                } else {
                    Ok(outcome["result"]["value"].clone())
                }
            }
            None => self.publish(tab, owners).await.map(|()| {
                let pages = tab.pages_by_window();
                pages.map(|(window, page, capabilities)| json!([window, page, capabilities])).collect()
            }),
        };
        let _ = request.reply.send(answer);
    }

    async fn command(&self, tab: &mut Tab<'_>, id: &str, holders: &mut watch::Receiver<Vec<String>>) -> bool {
        let result = self.rpc("command", json!({ "requestID": id })).await;
        let mut keep = true;
        let outcome = match result {
            Ok(command) => {
                let owners = if self.app.native_browser.view(self.session).await {
                    self.owners(holders).await
                } else {
                    Err("no window shows the conversation")
                };
                match owners {
                    Ok(owners) => {
                        let mut outcome = tab.run(&command, &owners).await;
                        let owners = match self.owners(holders).await {
                            Ok(owners) => owners,
                            Err(reason) => {
                                let failure = unowned("after", reason);
                                let _ = self.rpc("result", json!({ "requestID": id, "outcome": failure })).await;
                                return false;
                            }
                        };
                        let claim = tab.claim(&command, &outcome);
                        if self.publish(tab, &owners).await.is_err() && outcome["type"] == "success" {
                            outcome = tab::failure(
                                "operation_failed",
                                "The action ran, but the browser tabs could not be published. Call browser.tabs.list({}).",
                            );
                        } else if claim.is_some_and(|claim| !tab.retains(claim)) {
                            outcome = tab::failure(
                                "document_changed",
                                "The tab or its page changed while it was read. Call browser.tabs.list({}).",
                            );
                        }
                        outcome
                    }
                    Err(reason) => {
                        keep = false;
                        unowned("before", reason)
                    }
                }
            }
            Err(_) => tab::failure("operation_failed", "The browser command could not be read."),
        };
        if self.rpc("result", json!({ "requestID": id, "outcome": outcome })).await.is_err() {
            let failure = tab::failure("operation_failed", "The browser result could not be delivered.");
            let _ = self.rpc("result", json!({ "requestID": id, "outcome": failure })).await;
        }
        keep
    }
}

/// One answer for every cause; the log tells them apart.
fn unowned(when: &str, reason: &str) -> Value {
    crate::host::log_file::warn("browser", &format!("Browser command refused {when} it ran: {reason}"));
    tab::failure("operation_failed", "No connected project on this computer owns this conversation's browser.")
}

struct Registration<'a>(&'a super::Holds, Uuid);
impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.0.connections.lock().unwrap().remove(&self.1);
    }
}

enum Control {
    Attached,
    Command(String, CancellationToken),
    Explicit(Explicit),
}

/// What `codenomad.preview` asks of a conversation's pages: to open one on a window, else to list them.
pub(super) struct Explicit {
    pub(super) open: Option<(Uuid, Value)>,
    pub(super) reply: oneshot::Sender<Result<Value, String>>,
}

#[derive(Default)]
struct Pending {
    attached: bool,
    seen: HashSet<String>,
    order: VecDeque<String>,
    active: HashMap<String, CancellationToken>,
}

pub(super) struct Controls {
    session: String,
    pub(super) source: Arc<EventSource>,
    queue: mpsc::Sender<Control>,
    pending: Mutex<Pending>,
    overflow: CancellationToken,
}

impl Controls {
    fn new(session: &str, source: Arc<EventSource>) -> (Arc<Self>, mpsc::Receiver<Control>) {
        let (queue, rx) = mpsc::channel(64);
        let (session, overflow) = (session.to_owned(), CancellationToken::new());
        (Arc::new(Self { session, source, queue, pending: Mutex::default(), overflow }), rx)
    }

    /// Whether these are the attached pages of `session`.
    pub(super) fn serves(&self, session: &str) -> bool {
        self.session == session && !self.overflow.is_cancelled() && self.pending.lock().unwrap().attached
    }

    pub(super) fn explicit(&self, request: Explicit) -> bool {
        self.queue.try_send(Control::Explicit(request)).is_ok()
    }

    pub(super) fn submit(&self, data: &Value) {
        let mut pending = self.pending.lock().unwrap();
        let kind = data["type"].as_str();
        if kind == Some("attached") {
            if !pending.attached {
                pending.attached = true;
                if self.queue.try_send(Control::Attached).is_err() {
                    self.overflow.cancel();
                }
            }
            return;
        }
        let Some(id) = data["requestID"].as_str().filter(|id| (1..=256).contains(&id.len())) else { return };
        match kind {
            Some("command") if pending.seen.insert(id.to_owned()) => {
                pending.order.push_back(id.to_owned());
                if pending.order.len() > 256
                    && let Some(old) = pending.order.pop_front()
                {
                    pending.seen.remove(&old);
                }
                let cancel = CancellationToken::new();
                pending.active.insert(id.to_owned(), cancel.clone());
                if self.queue.try_send(Control::Command(id.to_owned(), cancel)).is_err() {
                    self.overflow.cancel();
                }
            }
            Some("cancel") => {
                if let Some(cancelled) = pending.active.get(id) {
                    cancelled.cancel();
                }
            }
            _ => {}
        }
    }
}
