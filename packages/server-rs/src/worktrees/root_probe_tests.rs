use super::*;
use crate::{
    auth::Principal,
    opencode::Native,
    worktrees::fence_test_trace::{REQUEST, Trace},
};
use axum::{
    Router,
    body::Body,
    extract::Request,
    http::Method,
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct Fixture {
    root: PathBuf,
    linked: Option<PathBuf>,
    session_dir: PathBuf,
    trace: Trace,
    drop_linked_registration: std::sync::atomic::AtomicBool,
    include_uncertain_session: std::sync::atomic::AtomicBool,
    move_linked_on_recheck: Mutex<Option<(PathBuf, usize)>>,
}

async fn git_fixture(path: &Path, args: &[&str]) {
    let output = crate::git::command(path, args).output().await.unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

async fn fake_native(State(f): State<Arc<Fixture>>, request: Request) -> Response {
    let path = request.uri().path();
    f.trace.lock().unwrap_or_else(|e| e.into_inner()).push(format!("native {} {path}", request.method()));
    let json = |body: Value| Json(body).into_response();
    match (request.method().clone(), path) {
        (Method::GET, "/api/location") => {
            let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                .ok()
                .and_then(|url| {
                    url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                })
                .unwrap_or_else(|| f.root.to_string_lossy().into_owned());
            json(json!({
                "directory": requested,
                "project": {"id": "project_root_probe", "directory": f.root, "canonical": f.root}
            }))
        }
        (Method::GET, "/api/worktree") => {
            let mut rows = vec![json!({"directory": f.root})];
            if let Some(linked) = &f.linked
                && !f.drop_linked_registration.load(std::sync::atomic::Ordering::SeqCst)
            {
                rows.push(json!({"directory": linked}));
            }
            json(json!(rows))
        }
        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/session") => {
            if f.include_uncertain_session.load(std::sync::atomic::Ordering::SeqCst) {
                return Status::INTERNAL_SERVER_ERROR.into_response();
            }
            let dir = {
                let mut guard = f.move_linked_on_recheck.lock().unwrap();
                if let Some((moved_dir, seen)) = guard.as_mut() {
                    *seen += 1;
                    if *seen >= 2 { moved_dir.clone() } else { f.session_dir.clone() }
                } else {
                    f.session_dir.clone()
                }
            };
            json(json!({
                "data": [{
                    "id": "ses_linked",
                    "projectID": "project_root_probe",
                    "location": {"directory": dir},
                    "title": "Linked",
                    "time": {"created": 1}
                }],
                "cursor": {"next": null}
            }))
        }
        (Method::GET, "/api/session/ses_linked") => {
            let dir = {
                let mut guard = f.move_linked_on_recheck.lock().unwrap();
                if let Some((moved_dir, seen)) = guard.as_mut() {
                    *seen += 1;
                    if *seen >= 2 { moved_dir.clone() } else { f.session_dir.clone() }
                } else {
                    f.session_dir.clone()
                }
            };
            json(json!({
                "data": {
                    "id": "ses_linked",
                    "projectID": "project_root_probe",
                    "location": {"directory": dir},
                    "title": "Linked",
                    "time": {"created": 1}
                }
            }))
        }
        (Method::PATCH | Method::DELETE, "/api/session/ses_linked") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/session/ses_uncertain") => Status::INTERNAL_SERVER_ERROR.into_response(),
        (Method::GET, "/api/session/active") => {
            let mut data = serde_json::Map::new();
            data.insert("ses_linked".into(), json!({"type": "running"}));
            if f.include_uncertain_session.load(std::sync::atomic::Ordering::SeqCst) {
                data.insert("ses_uncertain".into(), json!({"type": "running"}));
            }
            json(json!({ "data": data }))
        }
        _ => Status::NOT_IMPLEMENTED.into_response(),
    }
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn encode_header_json(value: &Value) -> String {
    let mut out = String::new();
    for byte in value.to_string().bytes() {
        if byte.is_ascii_graphic() && byte != b'%' {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

struct Harness {
    _dir: TempDir,
    linked: Option<PathBuf>,
    fixture: Arc<Fixture>,
    trace: Trace,
    app: Shared,
    id: Uuid,
    ws: Workspace,
    http: tokio::task::JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.http.abort();
    }
}

impl Harness {
    async fn new(label: &str, init_git: bool, with_linked: bool) -> Self {
        let dir = TempDir(crate::shared::test_dir(label));
        let root = dir.0.join("project");
        std::fs::create_dir(&root).unwrap();
        let linked = if with_linked { Some(dir.0.join("review")) } else { None };
        if init_git {
            git_fixture(&root, &["init", "--quiet"]).await;
            git_fixture(
                &root,
                &[
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@invalid",
                    "commit",
                    "--quiet",
                    "--allow-empty",
                    "-m",
                    "fixture",
                ],
            )
            .await;
            if let Some(checkout) = &linked {
                git_fixture(&root, &["worktree", "add", "--quiet", "--detach", checkout.to_str().unwrap()]).await;
            }
        }
        Self::attach(dir, root, linked).await
    }

    async fn attach(dir: TempDir, root: PathBuf, linked: Option<PathBuf>) -> Self {
        let session_dir = linked.clone().unwrap_or_else(|| root.clone());
        let trace = Arc::new(Mutex::new(Vec::new()));
        let fixture = Arc::new(Fixture {
            root: root.clone(),
            linked: linked.clone(),
            session_dir,
            trace: trace.clone(),
            drop_linked_registration: std::sync::atomic::AtomicBool::new(false),
            include_uncertain_session: std::sync::atomic::AtomicBool::new(false),
            move_linked_on_recheck: Mutex::new(None),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native = Native::test_connection(listener.local_addr().unwrap());
        let fixture_srv = Arc::clone(&fixture);
        let http = tokio::spawn(async move {
            axum::serve(listener, Router::new().fallback(any(fake_native)).with_state(fixture_srv)).await.unwrap()
        });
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
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.0.join("config.yaml").to_str().unwrap(),
        ));
        let app = Arc::new(App::new(
            auth,
            0,
            dir.0.clone(),
            dir.0.clone(),
            false,
            settings,
            Value::Null,
            native,
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let id = Uuid::new_v4();
        let ws = Workspace {
            id,
            request_id: None,
            path: root.clone(),
            name: None,
            status: "running",
            proxy_path: format!("/workspaces/{id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": root}),
            temporary: None,
        };
        app.inner.lock().unwrap().workspaces.push(ws.clone());
        Self { _dir: dir, linked, fixture, trace, app, id, ws, http }
    }

    fn git_runs(&self, tag: &str) -> usize {
        let needle = format!("{tag} git semaphore held");
        self.trace.lock().unwrap().iter().filter(|line| line.as_str() == needle).count()
    }

    fn rev_parse_runs(&self, tag: &str) -> usize {
        let needle = format!("{tag} git command rev-parse");
        self.trace.lock().unwrap().iter().filter(|line| line.as_str() == needle).count()
    }

    fn native_calls(&self, needle: &str) -> usize {
        self.trace.lock().unwrap().iter().filter(|line| line.as_str() == needle).count()
    }
}

pub(super) async fn assert_warm_git_fallback(
    scope: &Path,
    opened: &Path,
    inside: &Path,
    linked: &Path,
    git_available: bool,
    expected_event_ownership: EventOwnership,
) {
    let h = Harness::attach(TempDir(scope.to_path_buf()), opened.to_path_buf(), Some(linked.to_path_buf())).await;
    let response = list(State(h.app.clone()), Path(h.id.to_string()), Ok(Query(Input { fresh: None }))).await.unwrap();
    assert_eq!(response.status(), Status::OK);
    let body: Value =
        serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let mut root = json!({"slug": "root", "kind": "root", "directory": opened, "serviceDirectory": opened});
    let expected = if git_available {
        json!({"isGitRepo": false, "worktrees": [root]})
    } else {
        root["directoryOnly"] = json!(true);
        json!({"gitAvailable": false, "worktrees": [root]})
    };
    assert_eq!(body, expected, "display uses the root fallback");
    assert!(is_inventory_warm(&h.app, &h.ws));

    let (opened, inside, linked) = (opened.to_str().unwrap(), inside.to_str().unwrap(), linked.to_str().unwrap());
    let resolve = |directory, strict| ownership::resolve_checked(&h.app, &h.ws, directory, strict);
    assert!(resolve(opened, true).await.unwrap().is_some(), "the exact opened root remains owned");
    if git_available {
        assert!(
            resolve(inside, false).await.unwrap().is_some(),
            "the display fallback keeps descendant browsing usable"
        );
        assert!(resolve(linked, false).await.unwrap().is_none());
    } else {
        assert!(resolve(linked, false).await.is_err(), "directory-only fallback refuses linked checkout requests");
    }
    assert!(resolve(inside, true).await.is_err(), "strict ownership must distrust the warm fallback");
    assert!(resolve(linked, true).await.is_err());
    let endpoint = h.app.native.endpoint().unwrap();
    assert_eq!(
        event_ownership(&h.app, &h.ws, &endpoint, linked).await,
        expected_event_ownership,
        "the warm display fallback must not confer linked checkout ownership for events"
    );
}

#[tokio::test]
async fn memory_checks_the_opened_root_without_git_regardless_of_workspace_order() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("memory-exact-root", true, false).await;
    let mut root = h.ws.clone();
    root.path = dunce::canonicalize(&root.path).unwrap();
    let mut nested = root.clone();
    nested.id = Uuid::new_v4();
    nested.path = root.path.join("sub");
    std::fs::create_dir(&nested.path).unwrap();
    nested.location = json!({"directory": nested.path});

    for workspaces in [vec![nested.clone(), root.clone()], vec![root, nested]] {
        h.app.inner.lock().unwrap().workspaces = workspaces;
        let response = REQUEST
            .scope(("memory-root", h.trace.clone()), crate::memory::bridge(&h.app, "memory-probe", "ses_linked", None))
            .await
            .unwrap();
        assert_eq!(response.0["result"]["available"], true);
    }
    assert_eq!(h.git_runs("memory-root"), 0);
    assert_eq!(h.native_calls("native GET /api/worktree"), 0);
    assert_eq!(h.native_calls("native POST /api/worktree/refresh"), 0);
}

#[tokio::test]
async fn memory_context_allows_closed_workspace_and_rejects_missing_folder_before_capability_or_storage() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("memory-context-closed", false, false).await;
    std::fs::write(h._dir.0.join("config.yaml"), "server:\n  memoryEnabled: true\n").unwrap();
    // Keep capability discovery cold, so it would be visible to the native fixture.
    h.app.inner.lock().unwrap().generation = u64::MAX;
    let saved = crate::memory::bridge(
        &h.app,
        "memory-input",
        "ses_linked",
        Some(json!({
            "action": "save", "scope": "global",
            "content": {"title": "Pending deletion", "type": "fact", "text": "Test memory."}
        })),
    )
    .await
    .unwrap();
    // A storage read would recover this admitted delete.
    let file = format!("global/{}.md", saved.0["result"]["id"].as_str().unwrap());
    let memory = h._dir.0.join("memory");
    let journal = memory.join(".transaction.json");
    let pending = json!({"version": 1, "id": Uuid::new_v4(), "file": file, "content": null}).to_string();
    std::fs::write(&journal, &pending).unwrap();
    h.app.inner.lock().unwrap().workspaces.clear();

    // Closing the workspace must not break an in-scope live session's memory probe.
    let probe = crate::memory::bridge(&h.app, "memory-probe", "ses_linked", None).await.unwrap().0;
    assert_eq!(probe["result"]["available"], true);

    // Removing the session's folder rejects memory-context before capability discovery or journal recovery.
    std::fs::remove_dir_all(&h.ws.path).unwrap();
    let (status, Json(body)) = crate::memory::bridge(&h.app, "memory-context", "ses_linked", None).await.unwrap_err();
    assert_eq!(status, Status::BAD_REQUEST);
    assert_eq!(body["code"], "invalid");
    assert_eq!(h.native_calls("native GET /openapi.json"), 0);
    assert_eq!(std::fs::read_to_string(journal).unwrap(), pending);
    assert!(memory.join(file).exists());
}

#[tokio::test]
#[cfg(any(unix, windows))]
async fn memory_linked_directory_is_resolved_again_after_the_git_directory_check() {
    use crate::worktrees::fence_test_trace::{AFTER_SHARED_DIRECTORY, Pause};
    use tokio::sync::Semaphore;

    fn link_directory(link: &Path, target: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // A directory junction needs no Windows symlink privilege.
            let created = std::process::Command::new("cmd.exe")
                .creation_flags(0x0800_0000)
                .args(["/d", "/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .unwrap();
            assert!(created.status.success(), "{}", String::from_utf8_lossy(&created.stderr));
        }
    }

    fn unlink_directory(alias: &Path) {
        #[cfg(unix)]
        std::fs::remove_file(alias).unwrap();
        #[cfg(windows)]
        std::fs::remove_dir(alias).unwrap();
    }

    async fn assert_retarget_refused(h: &Harness, initial: &Path, destination: &Path) {
        let alias = h._dir.0.join("alias");
        link_directory(&alias, initial);
        let directory = alias.to_str().unwrap();
        assert!(ownership::resolve_session_directory(&h.app, directory).await.is_some());

        let pause = Arc::new(Pause { reached: Semaphore::new(0), release: Semaphore::new(0) });
        let check =
            AFTER_SHARED_DIRECTORY.scope(pause.clone(), ownership::resolve_session_directory(&h.app, directory));
        let retarget = async {
            tokio::time::timeout(Duration::from_secs(10), pause.reached.acquire()).await.unwrap().unwrap().forget();
            unlink_directory(&alias);
            link_directory(&alias, destination);
            pause.release.add_permits(1);
        };
        let (owned, ()) = tokio::join!(check, retarget);
        unlink_directory(&alias);
        assert!(owned.is_none(), "retargeted alias to {destination:?} was authorized: {owned:?}");
    }

    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("memory-retarget-directory", true, true).await;
    let linked = h.linked.as_deref().unwrap();
    let outside = TempDir(crate::shared::test_dir("memory-retarget-outside"));
    assert!(!crate::files::paths::under(&h.app.scope, &outside.0));
    assert_retarget_refused(&h, linked, &outside.0).await;

    // The first workspace projects only `narrow`. The second used to see the
    // original location under its root and skip checking the destination's Git repository.
    let mut first = h.ws.clone();
    first.id = Uuid::new_v4();
    first.path = h.ws.path.join("narrow");
    first.location = json!({"directory": first.path});
    let initial = h.ws.path.join("initial");
    let foreign = linked.join("foreign");
    for path in [&first.path, &linked.join("narrow"), &initial, &foreign] {
        std::fs::create_dir(path).unwrap();
    }
    git_fixture(&foreign, &["init", "--quiet"]).await;
    assert!(crate::files::paths::under(&h.app.scope, &foreign));
    h.app.inner.lock().unwrap().workspaces = vec![first, h.ws.clone()];
    assert_retarget_refused(&h, &initial, &foreign).await;
}

#[tokio::test]
async fn root_only_uses_shared_git_runner_and_classifies_git_and_non_git() {
    let _git = crate::git::test_git_serial().await;
    let git_h = Harness::new("root-only-git", true, false).await;
    let res = REQUEST.scope(("root-only", git_h.trace.clone()), root_only(&git_h.ws)).await.unwrap();
    assert_eq!(res, None, "Git checkout must be recognized as Git");
    assert_eq!(git_h.git_runs("root-only"), 1, "root_only must run through git::run semaphore");
    assert_eq!(git_h.rev_parse_runs("root-only"), 1);

    let non_git = Harness::new("root-only-non-git", false, false).await;
    let res = REQUEST.scope(("root-only", non_git.trace.clone()), root_only(&non_git.ws)).await.unwrap();
    assert_eq!(res, Some(true), "non-Git folder must be recognized as directory-only");
    assert_eq!(non_git.git_runs("root-only"), 1, "non-Git root_only must run through git::run semaphore");
    assert_eq!(non_git.rev_parse_runs("root-only"), 1);

    let child = non_git.ws.path.join("child");
    std::fs::create_dir(&child).unwrap();
    std::fs::write(non_git.ws.path.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let resolve = |strict| ownership::resolve_checked(&non_git.app, &non_git.ws, child.to_str().unwrap(), strict);
    assert!(resolve(false).await.unwrap().is_some(), "Git with a stray HEAD still permits non-Git browsing");
    assert!(resolve(true).await.is_err(), "a stray HEAD prevents strict proof that the folder is non-Git");

    // Broken gitfile ("fatal: not a git repository: ..."): display list falls back to isGitRepo=false
    // (TS native-worktree-fallback.test.ts), while authority checks fail closed (503) and strict
    // readable_checkout returns false (no departure verdict).
    let broken = Harness::new("root-only-broken-gitfile", false, false).await;
    std::fs::write(broken.ws.path.join(".git"), "gitdir: ./missing-admin\n").unwrap();
    let broken_list = REQUEST
        .scope(
            ("broken-list", broken.trace.clone()),
            list(
                State(broken.app.clone()),
                Path(broken.id.to_string()),
                Ok(Query(Input { fresh: Some("false".into()) })),
            ),
        )
        .await
        .unwrap();
    assert_eq!(broken_list.status(), Status::OK);
    let broken_body = axum::body::to_bytes(broken_list.into_body(), 64 * 1024).await.unwrap();
    let broken_json: Value = serde_json::from_slice(&broken_body).unwrap();
    assert_eq!(broken_json["isGitRepo"], false);
    assert_eq!(broken.rev_parse_runs("broken-list"), 1);
    assert_eq!(root_only(&broken.ws).await.unwrap_err().0, Status::SERVICE_UNAVAILABLE);
    assert_eq!(exact_root_supported(&broken.app, &broken.ws).await.unwrap_err().0, Status::SERVICE_UNAVAILABLE);
    assert!(!linked::readable_checkout(&broken.ws.path).await);

    // Invalid gitfile format (exit 128 without "not a git repository"): display list falls back to
    // isGitRepo=false (TS git-worktrees.ts:14-22), while authority checks fail closed.
    let invalid_gitfile = Harness::new("root-only-invalid-gitfile", false, false).await;
    std::fs::write(invalid_gitfile.ws.path.join(".git"), "not-a-gitdir-header\n").unwrap();
    let invalid_list = REQUEST
        .scope(
            ("invalid-list", invalid_gitfile.trace.clone()),
            list(
                State(invalid_gitfile.app.clone()),
                Path(invalid_gitfile.id.to_string()),
                Ok(Query(Input { fresh: Some("false".into()) })),
            ),
        )
        .await
        .unwrap();
    assert_eq!(invalid_list.status(), Status::OK);
    let invalid_body = axum::body::to_bytes(invalid_list.into_body(), 64 * 1024).await.unwrap();
    let invalid_json: Value = serde_json::from_slice(&invalid_body).unwrap();
    assert_eq!(invalid_json["isGitRepo"], false);
    assert_eq!(root_only(&invalid_gitfile.ws).await.unwrap_err().0, Status::SERVICE_UNAVAILABLE);
    assert_eq!(
        exact_root_supported(&invalid_gitfile.app, &invalid_gitfile.ws).await.unwrap_err().0,
        Status::SERVICE_UNAVAILABLE
    );
    assert!(strict_non_git_workspace(&invalid_gitfile.ws).await.is_err());
    assert!(!linked::readable_checkout(&invalid_gitfile.ws.path).await);
}

#[tokio::test]
async fn repo_target_and_worktrees_list_avoid_duplicate_root_probe() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("no-dup-root-probe", true, false).await;

    // 1. GET /worktrees?fresh=false on a 1-checkout repo: 1 rev-parse only (no duplicate root probe).
    let list_res = REQUEST
        .scope(
            ("list", h.trace.clone()),
            list(State(h.app.clone()), Path(h.id.to_string()), Ok(Query(Input { fresh: Some("false".into()) }))),
        )
        .await
        .unwrap();
    assert_eq!(list_res.status(), Status::OK);
    assert_eq!(
        h.rev_parse_runs("list"),
        1,
        "worktrees::list must run rev-parse once, not twice: {:?}",
        h.trace.lock().unwrap()
    );

    // 2. Warm git::repo hits the 10 s HTTP cache (0 rev-parse, 0 native HTTP worktree calls);
    //    after blocking invalidation, cold git::repo runs rev-parse once (no duplicate root probe).
    let worktree_gets_before = h.native_calls("native GET /api/worktree");
    let worktree_refreshes_before = h.native_calls("native POST /api/worktree/refresh");
    let warm_repo =
        REQUEST.scope(("repo-warm", h.trace.clone()), crate::git::repo(&h.app, &h.id.to_string(), "root")).await;
    if let Err(err) = warm_repo {
        panic!("warm repo_target must succeed: {err:?}");
    }
    assert_eq!(
        h.rev_parse_runs("repo-warm"),
        0,
        "warm git::repo_target must reuse the 10 s worktree cache: {:?}",
        h.trace.lock().unwrap()
    );
    assert_eq!(
        h.native_calls("native GET /api/worktree"),
        worktree_gets_before,
        "warm git::repo_target must not query native /api/worktree: {:?}",
        h.trace.lock().unwrap()
    );
    assert_eq!(
        h.native_calls("native POST /api/worktree/refresh"),
        worktree_refreshes_before,
        "warm git::repo_target must not trigger native /api/worktree/refresh: {:?}",
        h.trace.lock().unwrap()
    );
    linked::invalidate_blocking(&h.app);
    let repo_res = REQUEST.scope(("repo", h.trace.clone()), crate::git::repo(&h.app, &h.id.to_string(), "root")).await;
    if let Err(err) = repo_res {
        panic!("repo_target must succeed: {err:?}");
    }
    assert_eq!(
        h.rev_parse_runs("repo"),
        1,
        "git::repo_target must run rev-parse once, not twice: {:?}",
        h.trace.lock().unwrap()
    );
    assert_eq!(
        h.native_calls("native POST /api/worktree/refresh"),
        worktree_refreshes_before,
        "cold git::repo_target on a registered checkout must not trigger native /api/worktree/refresh: {:?}",
        h.trace.lock().unwrap()
    );

    // 3. exact_root_supported reuses warm HTTP inventory (0 rev-parse, 0 /api/location), falls back to
    //    1 rev-parse when cold after invalidation, and reuses the cached root proof on repeated calls.
    let location_before_warm = h.native_calls("native GET /api/location");
    assert!(
        REQUEST.scope(("exact-root-warm", h.trace.clone()), exact_root_supported(&h.app, &h.ws)).await.unwrap(),
        "warm exact_root_supported must succeed on the opened Git checkout"
    );
    assert_eq!(h.rev_parse_runs("exact-root-warm"), 0);
    assert_eq!(h.native_calls("native GET /api/location"), location_before_warm);

    linked::invalidate_blocking(&h.app);
    assert!(
        REQUEST.scope(("exact-root-cold", h.trace.clone()), exact_root_supported(&h.app, &h.ws)).await.unwrap(),
        "cold exact_root_supported must succeed on the opened Git checkout"
    );
    assert_eq!(h.rev_parse_runs("exact-root-cold"), 1);

    let location_before_repeat = h.native_calls("native GET /api/location");
    assert!(
        REQUEST.scope(("exact-root-repeat", h.trace.clone()), exact_root_supported(&h.app, &h.ws)).await.unwrap(),
        "repeated exact_root_supported must reuse its root proof cache"
    );
    assert_eq!(h.rev_parse_runs("exact-root-repeat"), 0);
    assert_eq!(h.native_calls("native GET /api/location"), location_before_repeat);

    // 4. Non-Git workspace still rejects with 400 and never hits native HTTP.
    let non_git = Harness::new("no-dup-non-git", false, false).await;
    let err = match REQUEST
        .scope(("non-git-repo", non_git.trace.clone()), crate::git::repo(&non_git.app, &non_git.id.to_string(), "root"))
        .await
    {
        Err(err) => err,
        Ok(_) => panic!("non-Git repo_target must fail"),
    };
    assert_eq!(err.0, Status::BAD_REQUEST);
    assert_eq!(err.1.0["error"], "Workspace is not a Git repository");
    assert_eq!(non_git.rev_parse_runs("non-git-repo"), 1);
    assert_eq!(non_git.git_runs("non-git-repo"), 1);
    assert_eq!(non_git.native_calls("native GET /api/location"), 0);
}

#[tokio::test]
async fn proxy_linked_session_reuses_placement_without_second_catalogue() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("proxy-linked-once", true, true).await;
    let linked = h.linked.clone().unwrap();
    let principal = Principal(CancellationToken::new());

    // 1. Session GET with placement header + matching x-codenomad-location: placement() verifies
    //    the linked checkout once; owns() and x-codenomad-location must NOT trigger a second/third catalogue().
    let location_header = encode_header_json(&json!({"directory": linked}));
    let mut req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/ses_linked", h.ws.proxy_path))
        .header(crate::opencode::SESSION_PLACEMENT_HEADER, "1")
        .header("x-codenomad-location", location_header)
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(principal.clone());
    let response = crate::opencode_proxy::relay(State(h.app.clone()), req).await.unwrap();
    assert_eq!(response.status(), Status::OK);
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    let payload: Value = serde_json::from_slice(&body).unwrap();
    assert!(
        payload["data"]["listWorktreeSlug"].as_str().is_some_and(|slug| slug.starts_with("worktree-")),
        "expected linked worktree slug, got: {payload}"
    );
    // The inventory read runs after the response: wait for that flight to publish.
    for _ in 0..200 {
        if crate::worktrees::linked::is_http_inventory_warm(&h.app, h.id) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        h.native_calls("native GET /api/location"),
        1,
        "linked session GET must enter catalogue once (not even a failed second /api/location): {:?}",
        h.trace.lock().unwrap()
    );
    assert_eq!(
        h.native_calls("native GET /api/worktree"),
        1,
        "linked session GET must run catalogue once, not repeat it in owns() or x-codenomad-location: {:?}",
        h.trace.lock().unwrap()
    );
    assert_eq!(
        h.native_calls("native POST /api/worktree/refresh"),
        0,
        "cold linked session GET on a registered worktree must not trigger native /api/worktree/refresh: {:?}",
        h.trace.lock().unwrap()
    );

    // 2. An existing foreign directory in x-codenomad-location outside app.scope is still refused with 403.
    let foreign_dir = TempDir(crate::shared::test_dir("outside-scope-dir"));
    let foreign_header = encode_header_json(&json!({"directory": foreign_dir.0}));
    let mut foreign_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/ses_linked", h.ws.proxy_path))
        .header(crate::opencode::SESSION_PLACEMENT_HEADER, "1")
        .header("x-codenomad-location", foreign_header)
        .body(Body::empty())
        .unwrap();
    foreign_req.extensions_mut().insert(principal);
    let err = crate::opencode_proxy::relay(State(h.app.clone()), foreign_req).await.unwrap_err();
    assert_eq!(err.0, Status::FORBIDDEN);
}

#[tokio::test]
async fn warm_event_ownership_skips_git_rev_parse_and_falls_back_when_git_changes() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("warm-event-ownership", true, true).await;
    let endpoint = h.app.native.endpoint().unwrap();
    let linked = h.linked.clone().unwrap();
    let linked_str = linked.to_string_lossy().into_owned();
    let foreign = h._dir.0.join("foreign");
    std::fs::create_dir_all(&foreign).unwrap();
    let foreign_str = foreign.to_string_lossy().into_owned();

    // 1. A cold call owns the linked worktree from the filesystem and warms the catalogue behind it.
    let first =
        REQUEST.scope(("cold-event", h.trace.clone()), event_ownership(&h.app, &h.ws, &endpoint, &linked_str)).await;
    assert_eq!(first, EventOwnership::Owned);
    assert_eq!(h.git_runs("cold-event"), 0, "a cold event must not wait for Git");
    assert!(crate::worktrees::linked::event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_some());

    // 2. Subsequent warm checks for both linked worktree and foreign directory must spawn ZERO git processes.
    let warm_linked =
        REQUEST.scope(("warm-linked", h.trace.clone()), event_ownership(&h.app, &h.ws, &endpoint, &linked_str)).await;
    assert_eq!(warm_linked, EventOwnership::Owned);
    assert_eq!(
        h.git_runs("warm-linked"),
        0,
        "warm linked event_ownership must not spawn git: {:?}",
        h.trace.lock().unwrap()
    );
    assert_eq!(h.rev_parse_runs("warm-linked"), 0);

    let warm_foreign =
        REQUEST.scope(("warm-foreign", h.trace.clone()), event_ownership(&h.app, &h.ws, &endpoint, &foreign_str)).await;
    assert_eq!(warm_foreign, EventOwnership::NotOwned);
    assert_eq!(
        h.git_runs("warm-foreign"),
        0,
        "warm foreign event_ownership must not spawn git: {:?}",
        h.trace.lock().unwrap()
    );
    assert_eq!(h.rev_parse_runs("warm-foreign"), 0);

    // 3. Removing `.git` breaks `root_live_for`, so event_ownership falls back to `root_only`,
    //    rejecting the former linked worktree and admitting subfolders of the now non-Git root.
    let subfolder = h.ws.path.join("subdir");
    std::fs::create_dir_all(&subfolder).unwrap();
    let subfolder_str = subfolder.to_string_lossy().into_owned();
    std::fs::remove_dir_all(h.ws.path.join(".git")).unwrap();

    let after_linked = REQUEST
        .scope(("post-remove-linked", h.trace.clone()), event_ownership(&h.app, &h.ws, &endpoint, &linked_str))
        .await;
    assert_eq!(after_linked, EventOwnership::NotOwned);
    assert_eq!(h.rev_parse_runs("post-remove-linked"), 0);

    let after_sub = REQUEST
        .scope(("post-remove-sub", h.trace.clone()), event_ownership(&h.app, &h.ws, &endpoint, &subfolder_str))
        .await;
    assert_eq!(after_sub, EventOwnership::Owned);
    assert_eq!(h.rev_parse_runs("post-remove-sub"), 1);
}

#[tokio::test]
async fn non_git_workspace_external_event_ownership_skips_git_rev_parse() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("nongit-external-event", false, false).await;
    let endpoint = h.app.native.endpoint().unwrap();
    let other = h._dir.0.join("other-workspace");
    std::fs::create_dir_all(&other).unwrap();
    let other_str = other.to_string_lossy().into_owned();

    let owned = REQUEST
        .scope(("nongit-external", h.trace.clone()), event_ownership(&h.app, &h.ws, &endpoint, &other_str))
        .await;
    assert_eq!(owned, EventOwnership::NotOwned);
    assert_eq!(
        h.git_runs("nongit-external"),
        0,
        "non-Git workspace must reject external events without spawning git: {:?}",
        h.trace.lock().unwrap()
    );

    // Once `git init` turns the workspace into a Git repo, an unrelated folder is still
    // dismissed from the filesystem.
    let status = std::process::Command::new("git").args(["init", "-q"]).current_dir(&h.ws.path).status().unwrap();
    assert!(status.success());
    let after_init =
        REQUEST.scope(("post-git-init", h.trace.clone()), event_ownership(&h.app, &h.ws, &endpoint, &other_str)).await;
    assert_eq!(after_init, EventOwnership::NotOwned);
    assert_eq!(h.git_runs("post-git-init"), 0);

    // If a non-Git workspace's canonical path changes (deleted/renamed/replaced), external-event
    // ownership must return Unavailable rather than NotOwned so routing resync still runs.
    let gone = Harness::new("nongit-canonical-changed", false, false).await;
    let gone_ep = gone.app.native.endpoint().unwrap();
    let gone_other = gone._dir.0.join("other-ws");
    std::fs::create_dir_all(&gone_other).unwrap();
    let gone_other_str = gone_other.to_string_lossy().into_owned();
    std::fs::remove_dir_all(&gone.ws.path).unwrap();
    let missing_owned = REQUEST
        .scope(("nongit-gone", gone.trace.clone()), event_ownership(&gone.app, &gone.ws, &gone_ep, &gone_other_str))
        .await;
    assert_eq!(missing_owned, EventOwnership::Unavailable);
}

mod active_sessions;
mod active_sessions_fences;
mod active_sessions_guards;
mod active_sessions_paged;
mod active_sessions_paged_bounds;
mod active_sessions_perf;
mod event_storm;
mod registered_fast_path;
mod slow_git_reads;
