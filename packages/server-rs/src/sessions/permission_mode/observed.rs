use super::{
    Blocks, OWNER, current, directory, key, maybe_supervised, owns_root, recorded, refresh_before_send, remember, root,
    rules, saved, session_lock, unavailable,
};
use crate::{
    App, Error, Shared, Workspace, fs_util,
    opencode::{self, Endpoint},
    sessions::pruning::location_project,
    shared::panic_guard::Lock,
    worktrees::{self, fence},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

#[derive(Default)]
pub(crate) struct RefreshQueue {
    pending: Lock<HashMap<String, Option<Value>>>,
}

static JOBS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);

fn ordinary(id: &str) -> bool {
    id.starts_with("ses") && opencode::valid_id(id) && !id.starts_with("ses_cn_schedule_")
}
fn source_id(row: &Value) -> Option<&str> {
    row["fork"]["sessionID"].as_str().or_else(|| row["parentID"].as_str())
}
fn placement(row: &Value, earlier: &Value) -> bool {
    ["id", "projectID", "location", "fork", "parentID"].iter().all(|k| row[*k] == earlier[*k])
        && row["time"]["created"].is_u64()
        && row["time"]["created"] == earlier["time"]["created"]
        && row["metadata"].get("codenomad.schedule-carrier").is_none()
}

struct Place {
    paths: [(PathBuf, String); 3],
    checkout: String,
}

impl Place {
    /// The folder is an open project's, or without a workspace proven under the authorized root as for a Direct
    /// reply. Git is not needed: the conversation's project must be the one OpenCode gives that folder.
    async fn load(app: &App, endpoint: &Arc<Endpoint>, workspace: Option<&Workspace>, row: &Value) -> Option<Self> {
        if row["metadata"].get("codenomad.schedule-carrier").is_some() {
            return None;
        }
        let dir = directory(row)?;
        let project = row["projectID"].as_str()?;
        let owned = match workspace {
            Some(workspace) => worktrees::ownership::resolve(app, workspace, dir).await?,
            None => worktrees::ownership::resolve_standalone_checked(app, dir, true).await.ok()??,
        };
        // The inventory answers for an open Git project. For a folder without Git or a closed project OpenCode
        // says which project the folder has; "global" names none in particular, so only the folder places it.
        let listed = match workspace {
            Some(workspace) => worktrees::native_project(app, workspace, project).await.ok()?,
            None => false,
        };
        if !listed {
            let native = location_project(app, endpoint, dir, Duration::from_secs(5)).await.ok()?;
            if project != "global" && native != project {
                return None;
            }
        }
        let own = |path: PathBuf| fs_util::host_identity(&path).ok().map(|identity| (path, identity));
        let checkout = fence::identity(&owned.checkout);
        let folder = own(owned.directory.into())?;
        // The conversation's own spelling, which OpenCode was asked with, must keep leading to the proven folder.
        let asked = (PathBuf::from(dir), folder.1.clone());
        Some(Self { paths: [asked, folder, own(owned.checkout)?], checkout })
    }

    /// The identity of the conversation's proven folder.
    fn folder(&self) -> &str {
        &self.paths[1].1
    }

    fn current(&self) -> bool {
        self.paths.iter().all(|(path, id)| fs_util::host_identity(path).ok().as_ref() == Some(id))
    }
}

/// Proxy fork responses are already point reads bound to the request's direct source
/// and already hold the deletion fence permit for the verified checkout.
pub(crate) async fn observe_fork(
    app: &App,
    endpoint: &Arc<Endpoint>,
    workspace: &Workspace,
    row: &Value,
    source: &Value,
) -> Result<bool, Error> {
    observe(app, endpoint, Some(workspace), row, source, &row["permissions"], false).await
}

async fn observe(
    app: &App,
    endpoint: &Arc<Endpoint>,
    workspace: Option<&Workspace>,
    child: &Value,
    source: &Value,
    copied: &Value,
    enter_fence: bool,
) -> Result<bool, Error> {
    let id = child["id"].as_str().filter(|id| ordinary(id)).ok_or_else(unavailable)?;
    let from = source["id"].as_str().filter(|id| ordinary(id)).ok_or_else(unavailable)?;
    let rules = rules::parse(copied).map_err(|_| unavailable())?;
    if id == from
        || source_id(child) != Some(from)
        || child["projectID"] != source["projectID"]
        || !maybe_supervised(&rules)
    {
        return Ok(false);
    }
    // Most sources have no record, and then nothing can prove a copy.
    if saved(&app.settings, &key(source)?)?.is_none() {
        return Ok(false);
    }
    let Some(child_place) = Place::load(app, endpoint, workspace, child).await else { return Ok(false) };
    // A copy usually shares its source's folder, which is then proven once.
    let source_place = if directory(child) == directory(source) {
        None
    } else {
        let Some(place) = Place::load(app, endpoint, workspace, source).await else { return Ok(false) };
        Some(place)
    };
    let source_place = source_place.as_ref().unwrap_or(&child_place);
    // Unrelated folders share "global": a copy elsewhere would take on rules that are not its source's.
    if child["projectID"] == "global" && child_place.folder() != source_place.folder() {
        return Ok(false);
    }
    // Locked only now: proving folders must not hold up a mode change or a send.
    let (one, two) = if id < from { (id, from) } else { (from, id) };
    let _locks = (session_lock(one).await, session_lock(two).await);
    let _fence = if enter_fence || child_place.checkout != source_place.checkout {
        Some(fence::enter(&[child_place.checkout.clone(), source_place.checkout.clone()]).ok_or_else(unavailable)?)
    } else {
        None
    };
    let (live, direct) = tokio::try_join!(
        opencode::session_record_at(app, endpoint, id),
        opencode::session_record_at(app, endpoint, from)
    )?;
    if !placement(&live, child)
        || !placement(&direct, source)
        // A fork can later drop its block, so its source must be untouched since the copy. A subagent's record
        // only ever adds deny rules, and its parent ends a step, which updates it, right after spawning it.
        || root(&live)
            && direct["time"]["updated"].as_u64().zip(live["time"]["created"].as_u64()).is_none_or(|(a, b)| a > b)
        || rules::parse(&live["permissions"]).ok().as_ref() != Some(&rules)
        || rules::parse(&direct["permissions"]).ok().as_ref() != Some(&rules)
        || !current(app, endpoint)
        || workspace.is_some_and(|w| !app.workspace_current(w))
        || !child_place.current()
        || !source_place.current()
    {
        return Ok(false);
    }
    let target_key = key(&live)?;
    let prior = saved(&app.settings, &target_key)?;
    if Blocks::read(prior.as_ref())?.exists() {
        return Ok(true);
    }
    let from = saved(&app.settings, &key(&direct)?)?;
    let parent = Blocks::read(from.as_ref())?;
    let Some(block) = parent.active.filter(|block| {
        parent.pending.is_none()
            && (root(&direct) || from.as_ref().is_some_and(|p| p["child"] == true))
            && rules::positions(&rules, block).count() == 1
    }) else {
        return Ok(false);
    };
    let fork = if !live["fork"].is_null() && owns_root(&direct, from.as_ref()) {
        json!({"copy":from.as_ref().map(|p| &p["fork"]["copy"])})
    } else {
        Value::Null
    };
    remember(&app.settings, &target_key, prior.as_ref(), Some(recorded(&live, &block, None, &fork)))?;
    Ok(true)
}

async fn owner(app: &App, endpoint: &Arc<Endpoint>, row: &Value) -> Option<(Workspace, Place)> {
    let mut candidates = app.inner.lock().unwrap().workspaces.clone();
    candidates.sort_by_key(|w| directory(row) != w.location["directory"].as_str());
    for w in candidates {
        if let Some(place) = Place::load(app, endpoint, Some(&w), row).await {
            return Some((w, place));
        }
    }
    None
}

async fn refresh(app: &App, endpoint: &Arc<Endpoint>, row: &Value, live: impl Fn() -> bool + Sync) {
    let Some((w, place)) = owner(app, endpoint, row).await else { return };
    let Some(_fence) = fence::enter(std::slice::from_ref(&place.checkout)) else { return };
    let _ = refresh_before_send(app, endpoint, row, || live() && app.workspace_current(&w) && place.current()).await;
}

/// Whether `dir` lies in an open project or one of its worktrees, as the filesystem alone tells.
async fn in_open_project(app: &App, dir: &str) -> bool {
    let workspaces = app.inner.lock().unwrap().workspaces.clone();
    let dir = Path::new(dir);
    for w in workspaces {
        if worktrees::ownership::within(&w.path, dir)
            || worktrees::ownership::shares_common_directory_strict(&w.path, dir).await == Ok(true)
        {
            return true;
        }
    }
    false
}

fn same_directory(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    #[cfg(windows)]
    {
        let mut left = std::path::Path::new(a).components();
        let mut right = std::path::Path::new(b).components();
        loop {
            match (left.next(), right.next()) {
                (None, None) => return true,
                (Some(l), Some(r))
                    if l.as_os_str().to_string_lossy().to_lowercase()
                        == r.as_os_str().to_string_lossy().to_lowercase() => {}
                _ => return false,
            }
        }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn records(app: &App, dir: Option<&str>, id: Option<&str>) -> Vec<(String, Value)> {
    app.settings
        .private_state_owner(OWNER)
        .ok()
        .into_iter()
        .flatten()
        .filter(|(digest, raw)| {
            let t = &raw["target"];
            let matches = id.is_none_or(|id| t["id"] == id)
                && dir.is_none_or(|dir| t["directory"].as_str().is_some_and(|stored| same_directory(stored, dir)));
            matches
                && t["distro"].is_null()
                && t["id"].as_str().is_some_and(ordinary)
                && key(&json!({"id":t["id"],"time":{"created":t["created"]}})).is_ok_and(|key| key == *digest)
        })
        .collect()
}

/// Keep permission projections out of the transcript/SSE delivery lane.
impl RefreshQueue {
    pub(crate) fn enqueue(
        self: &Arc<Self>,
        app: &Shared,
        endpoint: &Arc<Endpoint>,
        stream: &tokio_util::sync::CancellationToken,
        event: &Value,
    ) {
        let kind = event["type"].as_str().unwrap_or_default();
        if !matches!(
            kind,
            "server.connected"
                | "config.updated"
                | "session.created"
                | "session.forked"
                | "session.moved"
                | "session.permissions"
                | "session.deleted"
        ) {
            return;
        }
        let data = &event["data"];
        let id = data["sessionID"].as_str().filter(|id| ordinary(id)).map(str::to_owned);
        if kind.starts_with("session.") && id.is_none() {
            return;
        }
        if matches!(kind, "session.created" | "session.forked") && !data["parentID"].as_str().is_some_and(ordinary) {
            return;
        }
        if kind == "session.created" && !rules::parse(&data["permissions"]).is_ok_and(|rules| maybe_supervised(&rules))
        {
            return;
        }
        let lane = match id.as_deref() {
            Some(id) if matches!(kind, "session.created" | "session.forked" | "session.deleted") => {
                format!("{kind}:{id}")
            }
            Some(id) => format!("session:{id}"),
            None => format!("config:{}", event["location"]["directory"].as_str().unwrap_or_default()),
        };
        {
            let mut pending = self.pending.lock().unwrap();
            if let Some(trailing) = pending.get_mut(&lane) {
                *trailing = Some(event.clone());
                return;
            }
            if pending.len() >= 256 {
                return;
            }
            pending.insert(lane.clone(), None);
        }
        let (app, endpoint, stream, event) = (app.clone(), endpoint.clone(), stream.clone(), event.clone());
        let queue = self.clone();
        tokio::spawn(async move {
            let mut event = event;
            loop {
                tokio::select! {
                    biased;
                    _ = stream.cancelled() => {
                        queue.pending.lock().unwrap().remove(&lane);
                        return;
                    }
                    Ok(_slot) = JOBS.acquire() => {
                        let _ = tokio::time::timeout(Duration::from_secs(90), process(&app, &endpoint, &stream, &event)).await;
                    }
                }
                let mut pending = queue.pending.lock().unwrap();
                let Some(next) = pending.get_mut(&lane).and_then(Option::take) else {
                    pending.remove(&lane);
                    return;
                };
                event = next;
            }
        });
    }
}

async fn process(app: &Shared, endpoint: &Arc<Endpoint>, stream: &tokio_util::sync::CancellationToken, event: &Value) {
    let kind = event["type"].as_str().unwrap_or_default();
    let created = &event["created"];
    let data = &event["data"];
    let dir = event["location"]["directory"].as_str();
    let id = data["sessionID"].as_str();
    let live = || !stream.is_cancelled() && current(app, endpoint);
    if !live() {
        return;
    }
    if matches!(kind, "server.connected" | "config.updated") {
        if app.inner.lock().unwrap().workspaces.is_empty() {
            return;
        }
        for (_, row) in records(&app, dir, None) {
            if !live() {
                return;
            }
            let t = &row["target"];
            // A record of a closed project waits: a send refreshes it.
            let Some(recorded_in) = t["directory"].as_str() else { continue };
            if !in_open_project(app, recorded_in).await {
                continue;
            }
            let session = opencode::session_record_at(&app, &endpoint, t["id"].as_str().unwrap()).await;
            if let Ok(session) = session
                && session["time"]["created"] == t["created"]
            {
                refresh(&app, &endpoint, &session, live).await;
            }
        }
        return;
    }
    let Some(id) = id else { return };
    if kind == "session.deleted" {
        let _lock = session_lock(id).await;
        for (key, raw) in records(&app, None, Some(id)) {
            if live()
                && opencode::session_record_at(&app, &endpoint, id)
                    .await
                    .is_err_and(|(status, _)| status == axum::http::StatusCode::NOT_FOUND)
                && live()
            {
                let _ = remember(&app.settings, &key, Some(&raw), None);
            }
        }
        return;
    }
    let copy = matches!(kind, "session.created" | "session.forked");
    let from = data["parentID"].as_str().unwrap_or_default();
    // Nothing is read without a record to work from: the source's for a copy, else the conversation's own.
    if records(&app, None, Some(if copy { from } else { id })).is_empty() {
        return;
    }
    let Ok(row) = opencode::session_record_at(&app, &endpoint, id).await else { return };
    if copy {
        if &row["time"]["created"] != created
            || source_id(&row) != Some(from)
            || kind == "session.created"
                && (root(&row) || row["projectID"] != data["projectID"] || row["location"] != data["location"])
        {
            return;
        }
        let Ok(source) = opencode::session_record_at(&app, &endpoint, from).await else { return };
        // A copy made with its project closed is recorded too: nothing can prove it afterwards.
        let w = owner(&app, &endpoint, &row).await.map(|(w, _)| w);
        let rules = if kind == "session.created" { &data["permissions"] } else { &row["permissions"] };
        let proven = live() && observe(&app, &endpoint, w.as_ref(), &row, &source, rules, true).await.unwrap_or(false);
        // `refresh` serves open projects only.
        if !proven || w.is_none() {
            return;
        }
    }
    refresh(&app, &endpoint, &row, live).await;
    if kind == "session.forked" && crate::bench::fixture_route_tracing() {
        crate::bench::route_trace(format_args!("permission fork refresh complete {id}"));
    }
}

#[cfg(test)]
mod tests;
