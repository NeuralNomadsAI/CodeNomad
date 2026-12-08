//! Tests for OpenCode 2.4.2+ cascading `Session.move` grouping and rollback in `worktrees::linked`.
use super::{Move, catalogue, place, placement::same_location_groups};
use crate::{App, Workspace};
use axum::{
    Extension, Json, Router,
    extract::{Path as Route, Request, State},
    http::{Method, StatusCode as Status},
    response::IntoResponse,
    routing::any,
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use uuid::Uuid;

fn session_row(id: &str, parent: Option<&str>, dir: &str) -> Value {
    let mut row = json!({
        "id": id,
        "projectID": "prj_cascade",
        "location": { "directory": dir },
    });
    if let Some(parent_id) = parent {
        row["parentID"] = json!(parent_id);
    }
    row
}

#[test]
fn same_location_groups_splits_on_location_boundaries_and_preserves_ancestry() {
    let same = vec![
        session_row("ses_root", None, "/repo/a"),
        session_row("ses_child", Some("ses_root"), "/repo/a"),
        session_row("ses_grand", Some("ses_child"), "/repo/a"),
    ];
    let groups = same_location_groups(&same).unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].0["id"], "ses_root");
    let ids: Vec<&str> = groups[0].1.iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["ses_root", "ses_child", "ses_grand"]);

    let split = vec![
        session_row("ses_root", None, "/repo/a"),
        session_row("ses_sibling", Some("ses_root"), "/repo/a"),
        session_row("ses_child", Some("ses_root"), "/repo/b"),
        session_row("ses_grand", Some("ses_child"), "/repo/b"),
    ];
    let groups = same_location_groups(&split).unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].0["id"], "ses_root");
    assert_eq!(
        groups[0].1.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(),
        vec!["ses_root", "ses_sibling"]
    );
    assert_eq!(groups[1].0["id"], "ses_child");
    assert_eq!(
        groups[1].1.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(),
        vec!["ses_child", "ses_grand"]
    );

    // Grandchild back in root's directory across a differently located parent is its own subtree root.
    let reentry = vec![
        session_row("ses_root", None, "/repo/a"),
        session_row("ses_child", Some("ses_root"), "/repo/b"),
        session_row("ses_grand", Some("ses_child"), "/repo/a"),
    ];
    let groups = same_location_groups(&reentry).unwrap();
    let roots: Vec<&str> = groups.iter().map(|(r, _)| r["id"].as_str().unwrap()).collect();
    assert_eq!(roots, vec!["ses_root", "ses_child", "ses_grand"]);
}

struct CascadeHarness {
    root: PathBuf,
    feature: PathBuf,
    other: PathBuf,
    sessions: Arc<Mutex<Vec<Value>>>,
    project_scans: std::sync::atomic::AtomicUsize,
    hold_move: Mutex<Option<NativeHold>>,
    hold_move_at: std::sync::atomic::AtomicUsize,
    hold_children: Mutex<Option<NativeHold>>,
    feature_registered: std::sync::atomic::AtomicBool,
    reject_refresh: std::sync::atomic::AtomicBool,
    register_feature_on_refresh: std::sync::atomic::AtomicBool,
    additional_checkout: Mutex<Option<PathBuf>>,
    move_calls: Arc<Mutex<Vec<String>>>,
    fail_move: Arc<Mutex<Option<(String, usize)>>>,
}

type NativeHold = (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);

async fn hold_once(gate: &Mutex<Option<NativeHold>>) {
    let hold = gate.lock().unwrap().take();
    if let Some((entered, release)) = hold {
        entered.notify_one();
        release.notified().await;
    }
}

impl CascadeHarness {
    fn dir_of(&self, id: &str) -> String {
        self.sessions
            .lock()
            .unwrap()
            .iter()
            .find(|s| s["id"] == id)
            .and_then(|s| s["location"]["directory"].as_str())
            .unwrap()
            .to_owned()
    }
}

async fn run_git(dir: &Path, args: &[&str]) {
    let out = crate::git::command(dir, args).output().await.unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn place_session(
    app: &Arc<App>,
    workspace: Uuid,
    session: &str,
    slug: String,
) -> impl Future<Output = Result<Json<Value>, crate::Error>> + use<> {
    place(
        State(app.clone()),
        Route((workspace.to_string(), session.to_owned())),
        Extension(crate::auth::Principal(tokio_util::sync::CancellationToken::new())),
        Json(Move { worktree_slug: slug }),
    )
}

async fn setup_cascade_fixture(
    name: &str,
    initial_fn: impl FnOnce(&str, &str, &str) -> Vec<Value>,
    fail_move: Option<(&str, usize)>,
) -> (PathBuf, Arc<App>, Uuid, Arc<CascadeHarness>, tokio::task::JoinHandle<()>) {
    let dir = crate::shared::test_dir(name);
    let main_repo = dir.join("repo");
    std::fs::create_dir_all(&main_repo).unwrap();
    run_git(&main_repo, &["init"]).await;
    run_git(&main_repo, &["config", "user.email", "test@example.com"]).await;
    run_git(&main_repo, &["config", "user.name", "Test"]).await;
    std::fs::write(main_repo.join("README.md"), "ok\n").unwrap();
    run_git(&main_repo, &["add", "README.md"]).await;
    run_git(&main_repo, &["commit", "-m", "init"]).await;

    let feature_wt = dir.join("wt-feature");
    let other_wt = dir.join("wt-other");
    run_git(&main_repo, &["worktree", "add", "-b", "feature", feature_wt.to_str().unwrap()]).await;
    run_git(&main_repo, &["worktree", "add", "-b", "other", other_wt.to_str().unwrap()]).await;

    let main_canon = dunce::canonicalize(&main_repo).unwrap();
    let feature_canon = dunce::canonicalize(&feature_wt).unwrap();
    let other_canon = dunce::canonicalize(&other_wt).unwrap();
    let main_str = main_canon.to_string_lossy().into_owned();
    let feature_str = feature_canon.to_string_lossy().into_owned();
    let other_str = other_canon.to_string_lossy().into_owned();

    let initial = initial_fn(&main_str, &feature_str, &other_str);
    let harness = Arc::new(CascadeHarness {
        root: main_canon.clone(),
        feature: feature_canon.clone(),
        other: other_canon.clone(),
        sessions: Arc::new(Mutex::new(initial)),
        project_scans: std::sync::atomic::AtomicUsize::new(0),
        hold_move: Mutex::new(None),
        hold_move_at: std::sync::atomic::AtomicUsize::new(1),
        hold_children: Mutex::new(None),
        feature_registered: std::sync::atomic::AtomicBool::new(true),
        reject_refresh: std::sync::atomic::AtomicBool::new(false),
        register_feature_on_refresh: std::sync::atomic::AtomicBool::new(false),
        additional_checkout: Mutex::new(None),
        move_calls: Arc::new(Mutex::new(Vec::new())),
        fail_move: Arc::new(Mutex::new(fail_move.map(|(id, n)| (id.to_owned(), n)))),
    });

    let fake_router = Router::new().fallback(any({
        let h = harness.clone();
        move |req: Request| {
            let h = h.clone();
            async move {
                let method = req.method().clone();
                let path = req.uri().path().to_owned();
                let query = req.uri().query().unwrap_or_default().to_owned();
                let body = axum::body::to_bytes(req.into_body(), 1024 * 1024).await.unwrap();
                match (method, path.as_str()) {
                    (Method::GET, "/api/location") => {
                        let requested = reqwest::Url::parse(&format!("http://localhost/?{query}"))
                            .ok()
                            .and_then(|u| {
                                u.query_pairs()
                                    .find(|(k, _)| k == "location[directory]" || k == "directory")
                                    .map(|(_, v)| v.into_owned())
                            })
                            .unwrap_or_else(|| h.root.to_string_lossy().into_owned());
                        Json(json!({
                            "directory": requested,
                            "project": { "id": "prj_cascade", "directory": h.root, "canonical": h.root }
                        }))
                        .into_response()
                    }
                    (Method::POST, "/api/worktree/refresh") => {
                        if h.reject_refresh.load(std::sync::atomic::Ordering::Relaxed) {
                            Status::SERVICE_UNAVAILABLE.into_response()
                        } else {
                            if h.register_feature_on_refresh.load(std::sync::atomic::Ordering::Relaxed) {
                                h.feature_registered.store(true, std::sync::atomic::Ordering::Relaxed);
                            }
                            Status::NO_CONTENT.into_response()
                        }
                    }
                    (Method::GET, "/api/worktree") => {
                        let mut rows = vec![json!({"directory": h.root}), json!({"directory": h.other})];
                        if h.feature_registered.load(std::sync::atomic::Ordering::Relaxed) {
                            rows.push(json!({"directory": h.feature}));
                        }
                        if let Some(extra) = h.additional_checkout.lock().unwrap().as_ref() {
                            rows.push(json!({"directory": extra}));
                        }
                        Json(rows).into_response()
                    }
                    (Method::GET, "/api/session") => {
                        let url = reqwest::Url::parse(&format!("http://localhost/?{query}")).unwrap();
                        let project = url.query_pairs().find(|(k, _)| k == "project").map(|(_, v)| v.into_owned());
                        let parent = url.query_pairs().find(|(k, _)| k == "parentID").map(|(_, v)| v.into_owned());
                        if parent.is_none() {
                            h.project_scans.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        } else {
                            hold_once(&h.hold_children).await;
                        }
                        let rows: Vec<_> = h
                            .sessions
                            .lock()
                            .unwrap()
                            .iter()
                            .filter(|row| project.as_deref().is_none_or(|project| row["projectID"] == project))
                            .filter(|row| parent.as_deref().is_none_or(|parent| row["parentID"] == parent))
                            .cloned()
                            .collect();
                        Json(json!({ "data": rows, "cursor": {} })).into_response()
                    }
                    (Method::GET, "/api/session/active") => Json(json!({ "data": {} })).into_response(),
                    (Method::GET, "/api/plugin") => Json(json!([])).into_response(),
                    (Method::GET, p) if p.starts_with("/api/session/") => {
                        let id = p.trim_start_matches("/api/session/");
                        let row = h.sessions.lock().unwrap().iter().find(|s| s["id"] == id).cloned();
                        match row {
                            Some(row) => Json(json!({ "data": row })).into_response(),
                            None => Status::NOT_FOUND.into_response(),
                        }
                    }
                    (Method::POST, p) if p.starts_with("/api/session/") && p.ends_with("/move") => {
                        let id = p.trim_start_matches("/api/session/").trim_end_matches("/move").to_owned();
                        let payload: Value = serde_json::from_slice(&body).unwrap();
                        let target_dir = payload["directory"].as_str().unwrap().to_owned();
                        let call_num = {
                            let mut calls = h.move_calls.lock().unwrap();
                            calls.push(id.clone());
                            calls.len()
                        };
                        if h.hold_move_at.load(std::sync::atomic::Ordering::Relaxed) == call_num {
                            hold_once(&h.hold_move).await;
                        }
                        if h.fail_move.lock().unwrap().as_ref().is_some_and(|(fid, n)| fid == &id && *n == call_num) {
                            return Status::INTERNAL_SERVER_ERROR.into_response();
                        }
                        // OpenCode 2.4.2+ cascading Session.move: move target session and all
                        // transitive descendants that currently share its exact directory.
                        let mut rows = h.sessions.lock().unwrap();
                        let prev_dir = rows
                            .iter()
                            .find(|s| s["id"] == id)
                            .and_then(|s| s["location"]["directory"].as_str())
                            .unwrap()
                            .to_owned();
                        let mut moving = HashSet::from([id]);
                        loop {
                            let mut grew = false;
                            for row in rows.iter() {
                                let rid = row["id"].as_str().unwrap();
                                if !moving.contains(rid)
                                    && row["location"]["directory"].as_str() == Some(prev_dir.as_str())
                                    && row["parentID"].as_str().is_some_and(|p| moving.contains(p))
                                {
                                    moving.insert(rid.to_owned());
                                    grew = true;
                                }
                            }
                            if !grew {
                                break;
                            }
                        }
                        for row in rows.iter_mut() {
                            if row["id"].as_str().is_some_and(|rid| moving.contains(rid)) {
                                row["location"]["directory"] = json!(target_dir);
                            }
                        }
                        Json(json!({ "ok": true })).into_response()
                    }
                    _ => Status::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let http = tokio::spawn(async move { axum::serve(listener, fake_router).await.unwrap() });

    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let dir_canon = dunce::canonicalize(&dir).unwrap();
    let app = Arc::new(App::new(
        auth,
        0,
        dir.clone(),
        dir_canon,
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(addr),
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let ws_id = Uuid::new_v4();
    let ws = Workspace {
        id: ws_id,
        request_id: None,
        path: main_canon.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{ws_id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory": main_canon, "project": {"id": "prj_cascade", "directory": main_canon, "canonical": main_canon}}),
        temporary: None,
    };
    app.inner.lock().unwrap().workspaces.push(ws);
    (dir, app, ws_id, harness, http)
}

#[tokio::test]
async fn place_cascades_same_location_family_in_one_move() {
    let _serial = crate::git::test_git_serial().await;
    let (dir, app, ws_id, harness, http) = setup_cascade_fixture(
        "cascade-single-move",
        |main, _feature, _other| {
            vec![
                session_row("ses_cascade_root", None, main),
                session_row("ses_cascade_child", Some("ses_cascade_root"), main),
                session_row("ses_cascade_grand", Some("ses_cascade_child"), main),
            ]
        },
        None,
    )
    .await;

    let feature_slug = catalogue(&app, &app.workspace(&ws_id.to_string()).unwrap(), false)
        .await
        .unwrap()
        .trees
        .iter()
        .find(|t| t.registered() == harness.feature)
        .unwrap()
        .slug
        .clone();
    let principal = crate::auth::Principal(tokio_util::sync::CancellationToken::new());
    let Json(result) = place(
        State(app.clone()),
        Route((ws_id.to_string(), "ses_cascade_child".into())),
        Extension(principal),
        Json(Move { worktree_slug: feature_slug.clone() }),
    )
    .await
    .unwrap();

    assert_eq!(result["rootSessionId"], "ses_cascade_root");
    assert_eq!(result["sessionIds"], json!(["ses_cascade_root", "ses_cascade_child", "ses_cascade_grand"]));
    assert_eq!(result["worktreeSlug"], feature_slug);
    assert_eq!(*harness.move_calls.lock().unwrap(), vec!["ses_cascade_root"]);
    assert_eq!(harness.project_scans.load(std::sync::atomic::Ordering::Relaxed), 1);
    let feature = harness.feature.to_string_lossy().into_owned();
    assert_eq!(harness.dir_of("ses_cascade_root"), feature);
    assert_eq!(harness.dir_of("ses_cascade_child"), feature);
    assert_eq!(harness.dir_of("ses_cascade_grand"), feature);

    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn unrelated_family_move_proceeds_while_first_native_move_is_held() {
    concurrent_family_moves(false).await;
}

#[tokio::test]
async fn a_second_family_cannot_move_to_the_held_destination() {
    concurrent_family_moves(true).await;
}

async fn concurrent_family_moves(shared_destination: bool) {
    let _serial = crate::git::test_git_serial().await;
    let (dir, app, ws, harness, http) = setup_cascade_fixture(
        "concurrent-family-moves",
        |main, _, other| vec![session_row("ses_first", None, main), session_row("ses_second", None, other)],
        None,
    )
    .await;
    let extra = dir.join("fourth");
    if !shared_destination {
        run_git(&harness.root, &["worktree", "add", "-b", "fourth", extra.to_str().unwrap()]).await;
        *harness.additional_checkout.lock().unwrap() = Some(dunce::canonicalize(&extra).unwrap());
    }
    let id = ws.to_string();
    let inventory = catalogue(&app, &app.workspace(&id).unwrap(), false).await.unwrap();
    let slug_for = |path: &Path| inventory.trees.iter().find(|t| t.registered() == path).unwrap().slug.clone();
    let first = slug_for(&harness.feature);
    let second = if shared_destination { first.clone() } else { slug_for(&dunce::canonicalize(extra).unwrap()) };
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    *harness.hold_move.lock().unwrap() = Some((entered.clone(), release.clone()));
    let first = tokio::spawn(place_session(&app, ws, "ses_first", first));
    tokio::time::timeout(Duration::from_secs(30), entered.notified()).await.unwrap();
    let second = tokio::time::timeout(Duration::from_secs(30), place_session(&app, ws, "ses_second", second)).await;
    release.notify_one();
    let second = second.expect("a second admission must not wait on a repository-wide lock");
    if shared_destination {
        assert_eq!(second.unwrap_err().0, Status::CONFLICT);
        assert_eq!(*harness.move_calls.lock().unwrap(), vec!["ses_first"]);
    } else {
        assert_eq!(second.unwrap().0["sessionIds"], json!(["ses_second"]));
    }
    assert_eq!(first.await.unwrap().unwrap().0["sessionIds"], json!(["ses_first"]));
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn partial_move_reserves_its_rollback_checkout_against_another_family() {
    let _serial = crate::git::test_git_serial().await;
    let (dir, app, ws, harness, http) = setup_cascade_fixture(
        "concurrent-rollback",
        |a, _, c| vec![session_row("ses_root", None, a), session_row("ses_child", Some("ses_root"), c)],
        Some(("ses_child", 2)),
    )
    .await;
    let extra = dir.join("fourth");
    run_git(&harness.root, &["worktree", "add", "-b", "fourth", extra.to_str().unwrap()]).await;
    let extra = dunce::canonicalize(extra).unwrap();
    *harness.additional_checkout.lock().unwrap() = Some(extra.clone());
    harness.sessions.lock().unwrap().extend([
        session_row("ses_compete_root", None, extra.to_str().unwrap()),
        session_row("ses_compete_other", None, extra.to_str().unwrap()),
    ]);
    let catalogue = catalogue(&app, &app.workspace(&ws.to_string()).unwrap(), false).await.unwrap();
    let target = catalogue.trees.iter().find(|t| t.registered() == harness.feature).unwrap().slug.clone();
    let other = catalogue.trees.iter().find(|t| t.registered() == harness.other).unwrap().slug.clone();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    harness.hold_move_at.store(2, std::sync::atomic::Ordering::Relaxed);
    *harness.hold_move.lock().unwrap() = Some((entered.clone(), release.clone()));
    let first = tokio::spawn(place_session(&app, ws, "ses_root", target));
    tokio::time::timeout(Duration::from_secs(30), entered.notified()).await.unwrap();
    assert_eq!(harness.dir_of("ses_root"), harness.feature.to_string_lossy());
    let compete = tokio::time::timeout(Duration::from_secs(30), async {
        let to_root = place_session(&app, ws, "ses_compete_root", "root".into()).await;
        let to_other = place_session(&app, ws, "ses_compete_other", other).await;
        (to_root, to_other)
    })
    .await;
    release.notify_one();
    let (to_root, to_other) = compete.unwrap();
    for refusal in [to_root.unwrap_err(), to_other.unwrap_err()] {
        assert_eq!(refusal.0, Status::CONFLICT);
        assert_eq!(refusal.1.0["error"], "A session or destination move is in progress");
    }
    assert_eq!(first.await.unwrap().unwrap_err().0, Status::BAD_GATEWAY);
    assert_eq!(harness.dir_of("ses_root"), harness.root.to_string_lossy());
    assert_eq!(harness.dir_of("ses_compete_root"), extra.to_string_lossy());
    assert_eq!(harness.dir_of("ses_compete_other"), extra.to_string_lossy());
    assert_eq!(
        place_session(&app, ws, "ses_compete_root", "root".into()).await.unwrap().0["sessionIds"],
        json!(["ses_compete_root"])
    );
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn projected_link_and_direct_destination_share_the_move_fence() {
    let _serial = crate::git::test_git_serial().await;
    let (dir, app, ws, harness, http) = setup_cascade_fixture("move-projected-fence", |_, _, _| vec![], None).await;
    let extra = dir.join("fourth");
    run_git(&harness.root, &["worktree", "add", "-b", "fourth", extra.to_str().unwrap()]).await;
    let extra = dunce::canonicalize(extra).unwrap();
    *harness.additional_checkout.lock().unwrap() = Some(extra.clone());
    let opened = harness.root.join("nested");
    let direct = harness.other.join("nested");
    let linked = harness.feature.join("nested");
    let second_source = extra.join("nested");
    for path in [&opened, &direct, &second_source] {
        std::fs::create_dir(path).unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&direct, &linked).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        let output = std::process::Command::new("cmd")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["/c", "mklink", "/J"])
            .arg(&linked)
            .arg(&direct)
            .output()
            .unwrap();
        assert!(output.status.success(), "mklink /J: {}", String::from_utf8_lossy(&output.stderr));
    }
    {
        let mut inner = app.inner.lock().unwrap();
        let workspace = inner.workspaces.iter_mut().find(|item| item.id == ws).unwrap();
        workspace.path = opened.clone();
        workspace.location["directory"] = json!(opened);
    }
    harness.sessions.lock().unwrap().extend([
        session_row("ses_alias", None, opened.to_str().unwrap()),
        session_row("ses_direct", None, second_source.to_str().unwrap()),
    ]);
    let inventory = catalogue(&app, &app.workspace(&ws.to_string()).unwrap(), false).await.unwrap();
    let slug = |path| inventory.trees.iter().find(|tree| tree.path == path).unwrap().slug.clone();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    *harness.hold_move.lock().unwrap() = Some((entered.clone(), release.clone()));
    let first = tokio::spawn(place_session(&app, ws, "ses_alias", slug(linked)));
    tokio::time::timeout(Duration::from_secs(30), entered.notified()).await.unwrap();
    let second =
        tokio::time::timeout(Duration::from_secs(30), place_session(&app, ws, "ses_direct", slug(direct))).await;
    release.notify_one();
    assert_eq!(second.unwrap().unwrap_err().0, Status::CONFLICT);
    assert_eq!(first.await.unwrap().unwrap().0["sessionIds"], json!(["ses_alias"]));
    assert_eq!(*harness.move_calls.lock().unwrap(), vec!["ses_alias"]);
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn local_family_move_ignores_a_child_in_another_project() {
    let _serial = crate::git::test_git_serial().await;
    let (dir, app, ws, harness, http) = setup_cascade_fixture(
        "move-with-foreign-child",
        |main, _, _| {
            let mut foreign = session_row("ses_foreign", Some("ses_root"), "/other/project");
            foreign["projectID"] = json!("prj_other");
            vec![session_row("ses_root", None, main), foreign]
        },
        None,
    )
    .await;
    let inventory = catalogue(&app, &app.workspace(&ws.to_string()).unwrap(), false).await.unwrap();
    let slug = inventory.trees.iter().find(|t| t.registered() == harness.feature).unwrap().slug.clone();
    let Json(result) = place_session(&app, ws, "ses_root", slug).await.unwrap();
    assert_eq!(result["sessionIds"], json!(["ses_root"]));
    assert_eq!(harness.dir_of("ses_foreign"), "/other/project");
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn ordinary_move_accepts_a_commit_at_the_same_destination() {
    let _serial = crate::git::test_git_serial().await;
    let (dir, app, ws, harness, http) = setup_cascade_fixture(
        "move-after-external-commit",
        |main, _, _| vec![session_row("ses_root", None, main)],
        None,
    )
    .await;
    let inventory = catalogue(&app, &app.workspace(&ws.to_string()).unwrap(), false).await.unwrap();
    let slug = inventory.trees.iter().find(|t| t.registered() == harness.feature).unwrap().slug.clone();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    *harness.hold_children.lock().unwrap() = Some((entered.clone(), release.clone()));
    let move_task = tokio::spawn(place_session(&app, ws, "ses_root", slug));
    tokio::time::timeout(Duration::from_secs(30), entered.notified()).await.unwrap();
    run_git(&harness.feature, &["commit", "--allow-empty", "-m", "Unrelated destination commit"]).await;
    release.notify_one();
    assert_eq!(move_task.await.unwrap().unwrap().0["sessionIds"], json!(["ses_root"]));
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn move_refreshes_a_missing_source_even_when_the_destination_is_registered() {
    let _serial = crate::git::test_git_serial().await;
    let (dir, app, ws, harness, http) = setup_cascade_fixture(
        "move-with-discovered-source",
        |_, feature, _| vec![session_row("ses_root", None, feature)],
        None,
    )
    .await;
    use std::sync::atomic::Ordering::Relaxed;
    harness.feature_registered.store(false, Relaxed);
    harness.register_feature_on_refresh.store(true, Relaxed);
    let Json(result) = place_session(&app, ws, "ses_root", "root".into()).await.unwrap();
    assert_eq!(result["sessionIds"], json!(["ses_root"]));
    assert_eq!(harness.project_scans.load(Relaxed), 1);
    assert_eq!(harness.dir_of("ses_root"), harness.root.to_string_lossy());
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn move_refuses_a_destination_unregistered_during_family_verification() {
    let _serial = crate::git::test_git_serial().await;
    let (dir, app, ws, harness, http) = setup_cascade_fixture(
        "move-destination-registration",
        |main, _, _| vec![session_row("ses_first", None, main)],
        None,
    )
    .await;
    let id = ws.to_string();
    let inventory = catalogue(&app, &app.workspace(&id).unwrap(), false).await.unwrap();
    let slug = inventory.trees.iter().find(|t| t.registered() == harness.feature).unwrap().slug.clone();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    *harness.hold_children.lock().unwrap() = Some((entered.clone(), release.clone()));
    let pending = tokio::spawn(place(
        State(app),
        Route((id, "ses_first".into())),
        Extension(crate::auth::Principal(tokio_util::sync::CancellationToken::new())),
        Json(Move { worktree_slug: slug }),
    ));
    tokio::time::timeout(Duration::from_secs(30), entered.notified()).await.unwrap();
    harness.feature_registered.store(false, std::sync::atomic::Ordering::Relaxed);
    release.notify_one();
    assert_eq!(pending.await.unwrap().unwrap_err().0, Status::CONFLICT);
    assert!(harness.move_calls.lock().unwrap().is_empty());
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn move_to_registered_destination_does_not_depend_on_discovery() {
    let _serial = crate::git::test_git_serial().await;
    let (dir, app, ws, harness, http) =
        setup_cascade_fixture("move-without-discovery", |main, _, _| vec![session_row("ses_root", None, main)], None)
            .await;
    let id = ws.to_string();
    let inventory = catalogue(&app, &app.workspace(&id).unwrap(), false).await.unwrap();
    let slug = inventory.trees.iter().find(|t| t.registered() == harness.feature).unwrap().slug.clone();
    harness.reject_refresh.store(true, std::sync::atomic::Ordering::Relaxed);
    let Json(result) = place(
        State(app),
        Route((id, "ses_root".into())),
        Extension(crate::auth::Principal(tokio_util::sync::CancellationToken::new())),
        Json(Move { worktree_slug: slug }),
    )
    .await
    .unwrap();
    assert_eq!(result["sessionIds"], json!(["ses_root"]));
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn place_rolls_back_split_locations_including_descendants_already_at_target() {
    let _serial = crate::git::test_git_serial().await;
    // 1. Standard split rollback matching TS `project-session-families.test.ts`:
    //    root at main, child at other -> fail on child (call #2) -> moves: [root, child, root].
    let (dir, app, ws_id, harness, http) = setup_cascade_fixture(
        "cascade-split-rollback",
        |main, _feature, other| {
            vec![session_row("ses_root", None, main), session_row("ses_child", Some("ses_root"), other)]
        },
        Some(("ses_child", 2)),
    )
    .await;
    let feature_slug = catalogue(&app, &app.workspace(&ws_id.to_string()).unwrap(), false)
        .await
        .unwrap()
        .trees
        .iter()
        .find(|t| t.registered() == harness.feature)
        .unwrap()
        .slug
        .clone();
    let err = place(
        State(app.clone()),
        Route((ws_id.to_string(), "ses_root".into())),
        Extension(crate::auth::Principal(tokio_util::sync::CancellationToken::new())),
        Json(Move { worktree_slug: feature_slug }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.0, Status::BAD_GATEWAY);
    assert_eq!(*harness.move_calls.lock().unwrap(), vec!["ses_root", "ses_child", "ses_root"]);
    assert_eq!(harness.dir_of("ses_root"), harness.root.to_string_lossy());
    assert_eq!(harness.dir_of("ses_child"), harness.other.to_string_lossy());
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);

    // 2. Cascading rollback across a descendant that originally sat at target (`wt-feature`),
    //    with a grandchild back in `main`: rolling `ses_root` back to `main` cascades `ses_mid`
    //    to `main`, which must then be restored to `wt-feature`, and `ses_leaf` back to `main`.
    let (dir2, app2, ws_id2, harness2, http2) = setup_cascade_fixture(
        "cascade-target-descendant-rollback",
        |main, feature, other| {
            vec![
                session_row("ses_root", None, main),
                session_row("ses_mid", Some("ses_root"), feature),
                session_row("ses_leaf", Some("ses_mid"), main),
                session_row("ses_fail", Some("ses_root"), other),
            ]
        },
        Some(("ses_fail", 2)),
    )
    .await;
    let feature_slug2 = catalogue(&app2, &app2.workspace(&ws_id2.to_string()).unwrap(), false)
        .await
        .unwrap()
        .trees
        .iter()
        .find(|t| t.registered() == harness2.feature)
        .unwrap()
        .slug
        .clone();
    let err = place(
        State(app2.clone()),
        Route((ws_id2.to_string(), "ses_root".into())),
        Extension(crate::auth::Principal(tokio_util::sync::CancellationToken::new())),
        Json(Move { worktree_slug: feature_slug2 }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.0, Status::BAD_GATEWAY);
    assert_eq!(*harness2.move_calls.lock().unwrap(), vec!["ses_root", "ses_fail", "ses_root", "ses_mid", "ses_leaf"]);
    assert_eq!(harness2.dir_of("ses_root"), harness2.root.to_string_lossy());
    assert_eq!(harness2.dir_of("ses_mid"), harness2.feature.to_string_lossy());
    assert_eq!(harness2.dir_of("ses_leaf"), harness2.root.to_string_lossy());
    assert_eq!(harness2.dir_of("ses_fail"), harness2.other.to_string_lossy());
    http2.abort();
    let _ = std::fs::remove_dir_all(&dir2);
}
