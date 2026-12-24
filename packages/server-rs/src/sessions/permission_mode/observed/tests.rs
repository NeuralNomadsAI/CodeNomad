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
    /// The project OpenCode gives the asked folder.
    project: &'static str,
    sessions: HashMap<String, Value>,
    config_entries: Vec<Value>,
    get_counts: HashMap<String, usize>,
    /// A link and its new target, applied when OpenCode is next asked about a location.
    retarget: Option<(PathBuf, PathBuf)>,
}

/// Points `link`, a directory symlink or a Windows junction, at `target`.
fn point(link: &std::path::Path, target: &std::path::Path) {
    #[cfg(unix)]
    {
        let _ = std::fs::remove_file(link);
        std::os::unix::fs::symlink(target, link).unwrap();
    }
    #[cfg(windows)]
    {
        let _ = std::fs::remove_dir(link);
        let mut mklink = std::process::Command::new("cmd");
        assert!(mklink.args(["/c", "mklink", "/J"]).arg(link).arg(target).output().unwrap().status.success());
    }
}

async fn spawn_native(state: Arc<Mutex<FakeNative>>) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let router = Router::new()
        .route(
            "/api/location",
            get(|State(st): State<Arc<Mutex<FakeNative>>>, Query(q): Query<HashMap<String, String>>| async move {
                let mut g = st.lock().unwrap();
                if let Some((link, target)) = g.retarget.take() {
                    point(&link, &target);
                }
                // Like OpenCode, the echo carries no trailing separator.
                let dir = q
                    .get("location[directory]")
                    .filter(|s| !s.is_empty())
                    .map_or_else(|| g.workspace_root.clone(), |s| s.trim_end_matches(std::path::MAIN_SEPARATOR).into());
                Json(json!({
                    "directory": dir,
                    "project": { "id": g.project, "directory": g.workspace_root, "canonical": g.workspace_root }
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
        project: "prj_perm",
        sessions: HashMap::from([("ses_parent".into(), parent.clone())]),
        config_entries: vec![json!({
            "type": "document",
            "info": { "permissions": [{ "action": "shell", "resource": "rm *", "effect": "deny" }] }
        })],
        get_counts: HashMap::new(),
        retarget: None,
    }));
    (parent, native)
}

const FORKED: u64 = 1_720_000_000_010;

/// A fork of `supervised_parent` in `dir`, and the event announcing it.
fn add_fork(native: &Arc<Mutex<FakeNative>>, dir: &str) -> (Value, Value) {
    let mut fork = session_row("ses_fork", dir, FORKED, json!(rules::start()));
    fork["fork"] = json!({"sessionID":"ses_parent"});
    native.lock().unwrap().sessions.insert("ses_fork".into(), fork.clone());
    let event = json!({"type":"session.forked","created":FORKED,
        "data":{"sessionID":"ses_fork","parentID":"ses_parent"}});
    (fork, event)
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
    let (parent, native) = supervised_parent(&repo_str, FORKED - 5);
    let (fork, event) = add_fork(&native, &repo_str);
    let (addr, server) = spawn_native(native.clone()).await;
    let app = build_app(&dir, addr, vec![]);
    let endpoint = app.native.endpoint().unwrap();
    remember(&app.settings, &key(&parent).unwrap(), None, Some(record(&parent, &rules::start(), None))).unwrap();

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

/// A folder without Git is an ordinary project. A conversation still filed as "global" is placed by its folder,
/// even once the folder has its own project. OpenCode's echo of the folder can spell it differently.
#[tokio::test]
async fn a_fork_in_a_folder_without_git_is_recorded() {
    let _git = crate::git::test_git_serial().await;
    for (open, project, folder_project, trailing) in [
        (true, "prj_perm", "prj_perm", ""),
        (true, "global", "global", ""),
        (false, "global", "global", ""),
        (false, "global", "prj_perm", ""),
        (false, "prj_perm", "prj_perm", std::path::MAIN_SEPARATOR_STR),
    ] {
        let dir = dunce::canonicalize(crate::shared::test_dir("perm-observed-plain")).unwrap();
        let plain = dir.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let plain_str = format!("{}{trailing}", plain.to_string_lossy());
        let (mut parent, native) = supervised_parent(&plain_str, FORKED - 5);
        parent["projectID"] = json!(project);
        let (mut fork, event) = add_fork(&native, &plain_str);
        fork["projectID"] = json!(project);
        {
            let mut native = native.lock().unwrap();
            native.project = folder_project;
            native.sessions.extend([("ses_parent".into(), parent.clone()), ("ses_fork".into(), fork.clone())]);
        }
        let (addr, server) = spawn_native(native).await;
        let app = build_app(&dir, addr, if open { vec![make_workspace(&plain)] } else { vec![] });
        let endpoint = app.native.endpoint().unwrap();
        remember(&app.settings, &key(&parent).unwrap(), None, Some(record(&parent, &rules::start(), None))).unwrap();

        process(&app, &endpoint, &CancellationToken::new(), &event).await;

        assert!(
            saved(&app.settings, &key(&fork).unwrap()).unwrap().is_some(),
            "open={open} project={project} folder={folder_project} trailing={trailing}"
        );
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Unrelated folders share "global", so a copy in another folder than its source must stay unrecorded.
#[tokio::test]
async fn a_global_fork_in_another_folder_is_not_recorded() {
    let _git = crate::git::test_git_serial().await;
    let dir = dunce::canonicalize(crate::shared::test_dir("perm-observed-global")).unwrap();
    let [from, to] = ["from", "to"].map(|name| {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        dir.join(name).to_string_lossy().into_owned()
    });
    let (mut parent, native) = supervised_parent(&from, FORKED - 5);
    parent["projectID"] = json!("global");
    let (mut fork, event) = add_fork(&native, &to);
    fork["projectID"] = json!("global");
    {
        let mut native = native.lock().unwrap();
        native.project = "global";
        native.sessions.extend([("ses_parent".into(), parent.clone()), ("ses_fork".into(), fork.clone())]);
    }
    let (addr, server) = spawn_native(native).await;
    let app = build_app(&dir, addr, vec![]);
    let endpoint = app.native.endpoint().unwrap();
    remember(&app.settings, &key(&parent).unwrap(), None, Some(record(&parent, &rules::start(), None))).unwrap();

    process(&app, &endpoint, &CancellationToken::new(), &event).await;

    assert!(saved(&app.settings, &key(&fork).unwrap()).unwrap().is_none());
    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
/// The fork must stay unrecorded when the folder changes under the proof, or the source after the fork.
#[tokio::test]
async fn a_closed_fork_is_not_recorded_once_its_folder_or_its_source_changed() {
    let _git = crate::git::test_git_serial().await;
    for retargeted in [true, false] {
        let dir = dunce::canonicalize(crate::shared::test_dir("perm-observed-changed")).unwrap();
        let link = dir.join("link");
        point(&link, &git_repo(&dir.join("proven")));
        let link_str = link.to_string_lossy().into_owned();
        let (parent, native) = supervised_parent(&link_str, if retargeted { FORKED - 5 } else { FORKED + 5 });
        let (fork, event) = add_fork(&native, &link_str);
        if retargeted {
            native.lock().unwrap().retarget = Some((link.clone(), git_repo(&dir.join("other"))));
        }
        let (addr, server) = spawn_native(native.clone()).await;
        let app = build_app(&dir, addr, vec![]);
        let endpoint = app.native.endpoint().unwrap();
        remember(&app.settings, &key(&parent).unwrap(), None, Some(record(&parent, &rules::start(), None))).unwrap();

        process(&app, &endpoint, &CancellationToken::new(), &event).await;

        assert!(native.lock().unwrap().retarget.is_none(), "OpenCode was asked about the folder");
        assert!(saved(&app.settings, &key(&fork).unwrap()).unwrap().is_none());
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[tokio::test]
async fn a_fork_whose_source_has_no_record_triggers_no_request() {
    let dir = dunce::canonicalize(crate::shared::test_dir("perm-observed-unrecorded")).unwrap();
    let dir_str = dir.to_string_lossy().into_owned();
    let (_, native) = supervised_parent(&dir_str, FORKED - 5);
    let (_, event) = add_fork(&native, &dir_str);
    let (addr, server) = spawn_native(native.clone()).await;
    let app = build_app(&dir, addr, vec![]);
    let endpoint = app.native.endpoint().unwrap();

    process(&app, &endpoint, &CancellationToken::new(), &event).await;

    assert!(native.lock().unwrap().get_counts.is_empty());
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
        project: "prj_perm",
        sessions: HashMap::from([
            ("ses_open_cfg".into(), row_open.clone()),
            ("ses_other_cfg".into(), row_other.clone()),
        ]),
        config_entries: vec![json!({
            "type": "document",
            "info": { "permissions": [{ "action": "shell", "resource": "rm *", "effect": "deny" }] }
        })],
        get_counts: HashMap::new(),
        retarget: None,
    }));
    let (addr, server) = spawn_native(native.clone()).await;
    let app = build_app(&dir, addr, vec![make_workspace(&repo)]);
    let endpoint = app.native.endpoint().unwrap();

    remember(&app.settings, &key(&row_open).unwrap(), None, Some(record(&row_open, &initial, None))).unwrap();
    remember(&app.settings, &key(&row_other).unwrap(), None, Some(record(&row_other, &initial, None))).unwrap();

    let stream = CancellationToken::new();
    let variant_dir =
        if cfg!(windows) { format!("{}/", repo_str.to_lowercase().replace('\\', "/")) } else { repo_str.clone() };
    process(&app, &endpoint, &stream, &json!({ "type": "config.updated", "location": { "directory": variant_dir } }))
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

    // A record outside every open project is not even read on reconnection.
    process(&app, &endpoint, &stream, &json!({ "type": "server.connected" })).await;
    assert_eq!(native.lock().unwrap().get_counts.get("ses_other_cfg"), None);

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
