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
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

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
    paths: [(PathBuf, String); 2],
    checkout: String,
}

impl Place {
    /// Without a workspace, no open project owns the conversation: its folder under the authorized root is proven
    /// as for a Direct reply, and its project must be the one OpenCode gives that folder.
    async fn load(app: &App, endpoint: &Arc<Endpoint>, workspace: Option<&Workspace>, row: &Value) -> Option<Self> {
        if row["metadata"].get("codenomad.schedule-carrier").is_some() {
            return None;
        }
        let dir = directory(row)?;
        let project = row["projectID"].as_str()?;
        let dir = match workspace {
            Some(workspace) => {
                let owned = worktrees::ownership::resolve(app, workspace, dir).await?;
                if !worktrees::native_project(app, workspace, project).await.ok()? {
                    return None;
                }
                owned
            }
            None => {
                let owned = worktrees::ownership::resolve_standalone_checked(app, dir, true).await.ok()??;
                let native = location_project(app, endpoint, dir, Duration::from_secs(5)).await.ok()?;
                if project == "global" || native != project {
                    return None;
                }
                owned
            }
        };
        let own = |path: PathBuf| fs_util::host_identity(&path).ok().map(|identity| (path, identity));
        let checkout = fence::identity(&dir.checkout);
        Some(Self { paths: [own(dir.directory.into())?, own(dir.checkout)?], checkout })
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
    let (one, two) = if id < from { (id, from) } else { (from, id) };
    let _locks = (session_lock(one).await, session_lock(two).await);
    let (child_place, source_place) =
        tokio::join!(Place::load(app, endpoint, workspace, child), Place::load(app, endpoint, workspace, source));
    let (Some(child_place), Some(source_place)) = (child_place, source_place) else { return Ok(false) };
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
    if !matches!(kind, "session.created" | "session.forked") && records(&app, None, Some(id)).is_empty() {
        return;
    }
    let Ok(row) = opencode::session_record_at(&app, &endpoint, id).await else { return };
    if matches!(kind, "session.created" | "session.forked") {
        let from = data["parentID"].as_str().unwrap_or_default();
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
        if !live() || !observe(&app, &endpoint, w.as_ref(), &row, &source, rules, true).await.unwrap_or(false) {
            return;
        }
    }
    refresh(&app, &endpoint, &row, live).await;
    if kind == "session.forked" && crate::bench::fixture_route_tracing() {
        crate::bench::route_trace(format_args!("permission fork refresh complete {id}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        auth,
        opencode::{Native, proof_read::ProofReadBudget},
        sessions::permission_mode::{Target, mode, record, routes},
        settings::Settings,
    };
    use axum::{
        Json, Router,
        extract::{Path, Query, State},
        http::StatusCode as Status,
        response::IntoResponse,
        routing::{get, patch, post},
    };
    use std::sync::Mutex;
    use tokio_util::sync::CancellationToken;

    struct FakeNative {
        workspace_root: String,
        sessions: HashMap<String, Value>,
        config_entries: Vec<Value>,
        get_counts: HashMap<String, usize>,
    }

    async fn spawn_native(state: Arc<Mutex<FakeNative>>) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let router = Router::new()
            .route(
                "/api/location",
                get(|State(st): State<Arc<Mutex<FakeNative>>>, Query(q): Query<HashMap<String, String>>| async move {
                    let g = st.lock().unwrap();
                    let dir = q
                        .get("location[directory]")
                        .filter(|s| !s.is_empty())
                        .cloned()
                        .unwrap_or_else(|| g.workspace_root.clone());
                    Json(json!({
                        "directory": dir,
                        "project": { "id": "prj_perm", "directory": g.workspace_root, "canonical": g.workspace_root }
                    }))
                }),
            )
            .route(
                "/api/worktree",
                get(|State(st): State<Arc<Mutex<FakeNative>>>| async move {
                    Json(json!([{ "directory": st.lock().unwrap().workspace_root }]))
                }),
            )
            .route("/api/worktree/refresh", post(|| async { Status::NO_CONTENT }))
            .route(
                "/api/config",
                get(|State(st): State<Arc<Mutex<FakeNative>>>| async move {
                    Json(json!(st.lock().unwrap().config_entries.clone()))
                }),
            )
            .route(
                "/api/session/{id}",
                get(|State(st): State<Arc<Mutex<FakeNative>>>, Path(id): Path<String>| async move {
                    let mut g = st.lock().unwrap();
                    *g.get_counts.entry(id.clone()).or_default() += 1;
                    match g.sessions.get(&id) {
                        Some(row) => (Status::OK, Json(json!({ "data": row }))).into_response(),
                        None => (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": id })))
                            .into_response(),
                    }
                }),
            )
            .route(
                "/api/session/{id}",
                patch(
                    |State(st): State<Arc<Mutex<FakeNative>>>, Path(id): Path<String>, Json(body): Json<Value>| async move {
                        if let Some(row) = st.lock().unwrap().sessions.get_mut(&id) {
                            row["permissions"] = body["permissions"].clone();
                        }
                        Status::NO_CONTENT.into_response()
                    },
                ),
            )
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        (addr, task)
    }

    fn build_app(root: &PathBuf, addr: std::net::SocketAddr, workspaces: Vec<Workspace>) -> Shared {
        let auth = auth::Auth::new(auth::Settings {
            username: "opencode".into(),
            password: None,
            file: None,
            cookie: "cn".into(),
            token: false,
            skip: true,
            managed_local: false,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings =
            Settings::new(crate::settings::document::Location::resolve(root.join("config.yaml").to_str().unwrap()));
        let app = App::new(
            auth,
            0,
            root.clone(),
            root.clone(),
            false,
            settings,
            Value::Null,
            Native::test_connection(addr),
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        );
        app.inner.lock().unwrap().workspaces = workspaces;
        Arc::new(app)
    }

    fn make_workspace(dir: &PathBuf) -> Workspace {
        let wid = uuid::Uuid::new_v4();
        Workspace {
            id: wid,
            request_id: None,
            path: dir.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{wid}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({ "directory": dir.to_string_lossy() }),
            temporary: None,
        }
    }

    fn session_row(id: &str, dir: &str, created: u64, permissions: Value) -> Value {
        json!({
            "id": id,
            "projectID": "prj_perm",
            "parentID": Value::Null,
            "fork": Value::Null,
            "time": { "created": created },
            "location": { "directory": dir },
            "permissions": permissions,
            "metadata": {}
        })
    }

    /// A Git project under `root`, as `native_project` requires.
    fn git_repo(root: &PathBuf) -> PathBuf {
        let repo = root.join("RepoDir");
        std::fs::create_dir_all(&repo).unwrap();
        for args in [
            &["init", "-q"][..],
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=t@e",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "init",
            ][..],
        ] {
            assert!(std::process::Command::new("git").args(args).current_dir(&repo).status().unwrap().success());
        }
        repo
    }

    /// A supervised root owned by CodeNomad, with a deny rule configured since its block was written.
    fn supervised_parent(dir: &str, updated: u64) -> (Value, Arc<Mutex<FakeNative>>) {
        let mut parent = session_row("ses_parent", dir, 1_720_000_000_000, json!(rules::start()));
        parent["time"]["updated"] = json!(updated);
        let native = Arc::new(Mutex::new(FakeNative {
            workspace_root: dir.to_owned(),
            sessions: HashMap::from([("ses_parent".into(), parent.clone())]),
            config_entries: vec![json!({
                "type": "document",
                "info": { "permissions": [{ "action": "shell", "resource": "rm *", "effect": "deny" }] }
            })],
            get_counts: HashMap::new(),
        }));
        (parent, native)
    }

    #[tokio::test]
    async fn a_subagent_is_recorded_although_its_parent_ran_on_and_then_receives_new_deny_rules() {
        let _git = crate::git::test_git_serial().await;
        let dir = dunce::canonicalize(crate::shared::test_dir("perm-observed-subagent")).unwrap();
        let repo = git_repo(&dir);
        let repo_str = repo.to_string_lossy().into_owned();
        let created = 1_720_000_000_010;
        // The parent's step ended after it spawned the subagent.
        let (parent, native) = supervised_parent(&repo_str, created + 5);
        let mut child = session_row("ses_child", &repo_str, created, json!(rules::start()));
        child["parentID"] = json!("ses_parent");
        native.lock().unwrap().sessions.insert("ses_child".into(), child.clone());
        let (addr, server) = spawn_native(native.clone()).await;
        let app = build_app(&dir, addr, vec![make_workspace(&repo)]);
        let endpoint = app.native.endpoint().unwrap();
        remember(&app.settings, &key(&parent).unwrap(), None, Some(record(&parent, &rules::start(), None))).unwrap();

        let event = json!({"type":"session.created","created":created,"data":{"sessionID":"ses_child",
            "parentID":"ses_parent","projectID":"prj_perm","location":{"directory":repo_str},
            "permissions":rules::start()}});
        process(&app, &endpoint, &CancellationToken::new(), &event).await;

        assert_eq!(saved(&app.settings, &key(&child).unwrap()).unwrap().unwrap()["child"], true);
        assert_eq!(native.lock().unwrap().sessions["ses_child"]["permissions"].as_array().unwrap().len(), 3);
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_fork_made_with_its_project_closed_can_be_switched_to_autonomous() {
        let _git = crate::git::test_git_serial().await;
        let dir = dunce::canonicalize(crate::shared::test_dir("perm-observed-closed-fork")).unwrap();
        let repo_str = git_repo(&dir).to_string_lossy().into_owned();
        let created = 1_720_000_000_010;
        let (parent, native) = supervised_parent(&repo_str, created - 5);
        let mut fork = session_row("ses_fork", &repo_str, created, json!(rules::start()));
        fork["fork"] = json!({"sessionID":"ses_parent"});
        native.lock().unwrap().sessions.insert("ses_fork".into(), fork.clone());
        let (addr, server) = spawn_native(native.clone()).await;
        let app = build_app(&dir, addr, vec![]);
        let endpoint = app.native.endpoint().unwrap();
        remember(&app.settings, &key(&parent).unwrap(), None, Some(record(&parent, &rules::start(), None))).unwrap();

        let event = json!({"type":"session.forked","created":created,
            "data":{"sessionID":"ses_fork","parentID":"ses_parent"}});
        process(&app, &endpoint, &CancellationToken::new(), &event).await;

        let budget = ProofReadBudget::new();
        let authority = || true;
        let target = Target {
            app: &app,
            endpoint: &endpoint,
            session: &fork,
            authority: &authority,
            budget: &budget,
            dispatched: None,
        };
        assert!(matches!(mode(&target, Some(routes::Mode::Autonomous)).await, Ok(routes::Mode::Autonomous)));
        assert_eq!(native.lock().unwrap().sessions["ses_fork"]["permissions"], json!([]));
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn config_updated_matches_normalized_directory_and_empty_workspaces_skip_reads() {
        let _git = crate::git::test_git_serial().await;
        let dir = dunce::canonicalize(crate::shared::test_dir("perm-observed-narrow")).unwrap();
        let repo = git_repo(&dir);
        let repo_str = repo.to_string_lossy().into_owned();
        let other_str = dir.join("OtherDir").to_string_lossy().into_owned();

        let initial = rules::start();
        let row_open = session_row("ses_open_cfg", &repo_str, 1_720_000_000_001, json!(initial));
        let row_other = session_row("ses_other_cfg", &other_str, 1_720_000_000_002, json!(initial));
        let native = Arc::new(Mutex::new(FakeNative {
            workspace_root: repo_str.clone(),
            sessions: HashMap::from([
                ("ses_open_cfg".into(), row_open.clone()),
                ("ses_other_cfg".into(), row_other.clone()),
            ]),
            config_entries: vec![json!({
                "type": "document",
                "info": { "permissions": [{ "action": "shell", "resource": "rm *", "effect": "deny" }] }
            })],
            get_counts: HashMap::new(),
        }));
        let (addr, server) = spawn_native(native.clone()).await;
        let app = build_app(&dir, addr, vec![make_workspace(&repo)]);
        let endpoint = app.native.endpoint().unwrap();

        remember(&app.settings, &key(&row_open).unwrap(), None, Some(record(&row_open, &initial, None))).unwrap();
        remember(&app.settings, &key(&row_other).unwrap(), None, Some(record(&row_other, &initial, None))).unwrap();

        let stream = CancellationToken::new();
        let variant_dir =
            if cfg!(windows) { format!("{}/", repo_str.to_lowercase().replace('\\', "/")) } else { repo_str.clone() };
        process(
            &app,
            &endpoint,
            &stream,
            &json!({ "type": "config.updated", "location": { "directory": variant_dir } }),
        )
        .await;
        {
            let g = native.lock().unwrap();
            assert_eq!(
                g.sessions["ses_open_cfg"]["permissions"].as_array().unwrap().len(),
                3,
                "config.updated must refresh matching session across Windows casing/separator variants"
            );
            assert_eq!(
                g.get_counts.get("ses_other_cfg").copied().unwrap_or(0),
                0,
                "config.updated must not query unrelated directories"
            );
        }

        // When no workspaces are open, server.connected and config.updated issue zero session GETs.
        app.inner.lock().unwrap().workspaces.clear();
        native.lock().unwrap().get_counts.clear();
        for event in [
            json!({ "type": "server.connected" }),
            json!({ "type": "config.updated", "location": { "directory": repo_str } }),
        ] {
            process(&app, &endpoint, &stream, &event).await;
        }
        assert!(native.lock().unwrap().get_counts.is_empty());

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
