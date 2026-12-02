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
            None,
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

    // 3. exact_root_supported on a Git repo: 1 rev-parse only.
    assert!(
        REQUEST.scope(("exact-root", h.trace.clone()), exact_root_supported(&h.app, &h.ws)).await.unwrap(),
        "exact_root_supported must succeed on the opened Git checkout"
    );
    assert_eq!(h.rev_parse_runs("exact-root"), 1);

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
    let response = crate::opencode::proxy::relay(State(h.app.clone()), req).await.unwrap();
    assert_eq!(response.status(), Status::OK);
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    let payload: Value = serde_json::from_slice(&body).unwrap();
    assert!(
        payload["data"]["listWorktreeSlug"].as_str().is_some_and(|slug| slug.starts_with("worktree-")),
        "expected linked worktree slug, got: {payload}"
    );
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
    let err = crate::opencode::proxy::relay(State(h.app.clone()), foreign_req).await.unwrap_err();
    assert_eq!(err.0, Status::FORBIDDEN);
}

#[tokio::test]
async fn owns_proof_and_active_sessions_handle_non_git_linked_proof_revocation_and_cancel_write() {
    let _git = crate::git::test_git_serial().await;

    // 1. Confirmed non-Git workspace returns Ok(None) (not Err(())) for another canonical
    //    directory under app.scope, so `/api/session/active` never 502s on non-Git workspaces.
    let non_git = Harness::new("owns-non-git", false, false).await;
    let sibling_in_scope = non_git.ws.path.parent().unwrap().join("sibling-other-project");
    std::fs::create_dir_all(&sibling_in_scope).unwrap();
    let sibling_str = dunce::canonicalize(&sibling_in_scope).unwrap().to_string_lossy().into_owned();
    let res = owns_proof(&non_git.app, &non_git.ws, &sibling_str).await;
    assert!(
        matches!(res, Ok(None)),
        "confirmed non-Git workspace must classify sibling directory as confirmed non-owned Ok(None)"
    );

    // 2. Git workspace with linked worktree: exercise `/api/session/active` on a COLD inventory
    //    (not prewarmed), verifying linked-worktree retention and CancelWrite attachment.
    let h = Harness::new("active-linked-proof", true, true).await;
    let linked = h.linked.clone().unwrap();
    let linked_str = linked.to_string_lossy().into_owned();

    let principal = Principal(CancellationToken::new());
    let mut req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(principal);
    let response = crate::opencode::proxy::relay(State(h.app.clone()), req).await.unwrap();
    assert_eq!(response.status(), Status::OK);
    let cancel_abort = response
        .extensions()
        .get::<crate::shared::CancelWrite>()
        .and_then(crate::shared::CancelWrite::take)
        .expect("/api/session/active response must carry CancelWrite protection");
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    let payload: Value = serde_json::from_slice(&body).unwrap();
    assert!(
        payload["data"].get("ses_linked").is_some(),
        "owned linked-worktree session must be included in cold /api/session/active: {payload}"
    );
    assert!(payload.get("incomplete").is_none());

    // 2b. Verify CancelWrite actually cancels a stalled write when linked registration authority
    //     changes via a fresh inventory that drops the linked worktree (without calling invalidate).
    let proof_before_drop = owns_proof(&h.app, &h.ws, &linked_str)
        .await
        .expect("owned linked worktree lookup must succeed")
        .expect("linked worktree must be owned");
    assert!(proof_before_drop.live(&h.app));
    h.fixture.drop_linked_registration.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = crate::worktrees::inventory::http_read(&h.app, &h.ws, crate::worktrees::inventory::ReadMode::Fresh)
        .await
        .unwrap();
    assert!(
        !proof_before_drop.live(&h.app),
        "OwnedProof::live must invalidate when fresh inventory drops a native registration"
    );
    tokio::time::timeout(Duration::from_secs(2), cancel_abort)
        .await
        .expect("CancelWrite abort future must resolve immediately when linked registration authority changes");
    h.fixture.drop_linked_registration.store(false, std::sync::atomic::Ordering::SeqCst);
    let _ = crate::worktrees::inventory::http_read(&h.app, &h.ws, crate::worktrees::inventory::ReadMode::Fresh)
        .await
        .unwrap();

    // 2c. Non-paginated callers (Solid / blank-session cleanup) get HTTP 502 on unresolved
    //     ownership instead of a truncated 200 map; `?paginated=1` gets 200 with `incomplete: true`.
    h.fixture.include_uncertain_session.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut non_paginated = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    non_paginated.extensions_mut().insert(Principal(CancellationToken::new()));
    let non_paginated_err = crate::opencode::proxy::relay(State(h.app.clone()), non_paginated).await.unwrap_err();
    assert_eq!(non_paginated_err.0, Status::BAD_GATEWAY);

    let mut paginated = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    paginated.extensions_mut().insert(Principal(CancellationToken::new()));
    let paginated_resp = crate::opencode::proxy::relay(State(h.app.clone()), paginated).await.unwrap();
    assert_eq!(paginated_resp.status(), Status::OK);
    let paginated_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(paginated_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(paginated_body["incomplete"], json!(true));
    assert!(paginated_body["data"].get("ses_linked").is_some());
    assert!(paginated_body["data"].get("ses_uncertain").is_none());
    h.fixture.include_uncertain_session.store(false, std::sync::atomic::Ordering::SeqCst);

    // 2d. Session moving to a foreign directory mid-scan (between initial lookup and publication
    //     recheck) must NOT be published even though its former checkout stays live.
    let foreign_dir = h._dir.0.join("foreign-other");
    std::fs::create_dir_all(&foreign_dir).unwrap();
    *h.fixture.move_linked_on_recheck.lock().unwrap() = Some((foreign_dir, 0));
    let mut moved_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    moved_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let moved_resp = crate::opencode::proxy::relay(State(h.app.clone()), moved_req).await.unwrap();
    assert_eq!(moved_resp.status(), Status::OK);
    let moved_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(moved_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert!(
        moved_body["data"].get("ses_linked").is_none(),
        "session that moved elsewhere before publication must be omitted: {moved_body}"
    );
    *h.fixture.move_linked_on_recheck.lock().unwrap() = None;

    // 3. Opaque workspace-bound continuation cursor never exposes foreign session IDs and
    //    cannot be resolved by a second workspace in the SAME App cursor store.
    let second_ws_id = Uuid::new_v4();
    let mut second_ws = h.ws.clone();
    second_ws.id = second_ws_id;
    second_ws.proxy_path = format!("/workspaces/{second_ws_id}/instance");
    h.app.inner.lock().unwrap().workspaces.push(second_ws.clone());
    let token = h.app.issue_active_cursor(h.ws.id, "ses_foreign_secret".to_owned(), 0);
    assert!(!token.contains("ses_foreign_secret"));
    assert_eq!(h.app.resolve_active_cursor(h.ws.id, &token).map(|(sid, _)| sid).as_deref(), Some("ses_foreign_secret"));
    assert!(h.app.resolve_active_cursor(second_ws_id, &token).is_none());
    let mut cross_ws_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1&after={token}", second_ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    cross_ws_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let cross_ws_err = crate::opencode::proxy::relay(State(h.app.clone()), cross_ws_req).await.unwrap_err();
    assert_eq!(cross_ws_err.0, Status::BAD_REQUEST);

    // 4. OwnedProof invalidates on registration invalidation even while the checkout still exists,
    //    and also after the linked worktree is removed on disk.
    let proof = owns_proof(&h.app, &h.ws, &linked_str)
        .await
        .expect("owned linked worktree lookup must succeed")
        .expect("linked worktree must be owned");
    assert!(proof.live(&h.app), "proof must be live while linked worktree registration is valid");
    crate::worktrees::linked::invalidate(&h.app);
    assert!(
        !proof.live(&h.app),
        "retained OwnedProof must invalidate immediately when worktree registration is revoked"
    );

    let proof2 = owns_proof(&h.app, &h.ws, &linked_str).await.unwrap().unwrap();
    assert!(proof2.live(&h.app));

    // 5. Catalogue::classify_directory separates a confirmed inventory miss (`Ok(None)`) from a
    //    registered tree whose live Git/identity check failed (`Err(())`).
    let cat = crate::worktrees::inventory::http_read(&h.app, &h.ws, crate::worktrees::inventory::ReadMode::Validated)
        .await
        .unwrap()
        .snapshot
        .catalogue()
        .unwrap();
    let unregistered_dir = h._dir.0.join("unregistered-other");
    std::fs::create_dir_all(&unregistered_dir).unwrap();
    assert!(
        matches!(cat.classify_directory(unregistered_dir.to_str().unwrap()), Ok(None)),
        "unregistered existing directory must classify as confirmed miss Ok(None)"
    );

    // 6. Stalled socket write: serve `/api/session/active` through real `WriteStallIo` +
    //    `abortable_service` over a small duplex pipe that fills before the response completes;
    //    corrupt/remove the linked worktree on disk WITHOUT invalidating the cache and verify
    //    the stalled connection aborts!
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let app_srv = h.app.clone();
        let router = axum::Router::new().fallback(any(move |mut req: Request| {
            let app = app_srv.clone();
            async move {
                req.extensions_mut().insert(Principal(CancellationToken::new()));
                crate::opencode::proxy::relay(State(app), req).await
            }
        }));
        let (mut client, server_io) = tokio::io::duplex(32);
        let cancel = crate::shared::WriteCancel::new();
        let io = crate::shared::WriteStallIo::new(server_io, Duration::from_secs(30), cancel.clone());
        let (conn_done_tx, conn_done_rx) = tokio::sync::oneshot::channel();
        let _conn = tokio::spawn(async move {
            let res = hyper::server::conn::http1::Builder::new()
                .serve_connection(hyper_util::rt::TokioIo::new(io), crate::shared::abortable_service(router, cancel))
                .await;
            let _ = conn_done_tx.send(res.is_ok());
        });
        let raw_req = format!("GET {}/api/session/active HTTP/1.1\r\nHost: localhost\r\n\r\n", h.ws.proxy_path);
        client.write_all(raw_req.as_bytes()).await.unwrap();
        // Read just 16 bytes of the HTTP status line so the server begins writing and stalls on
        // the 32-byte duplex buffer without finishing the response body.
        let mut prefix = [0u8; 16];
        tokio::time::timeout(Duration::from_secs(5), client.read_exact(&mut prefix)).await.unwrap().unwrap();
        assert!(prefix.starts_with(b"HTTP/1.1 200 OK"));
        // Filesystem-only revocation: remove the linked worktree's `.git` pointer on disk
        // (NO `invalidate()` call and NO cache refresh!).
        std::fs::remove_file(linked.join(".git")).unwrap();
        assert!(
            cat.classify_directory(&linked_str).is_err(),
            "registered tree whose live Git layout failed must classify as Err(()), not confirmed miss Ok(None)"
        );
        let conn_ok = tokio::time::timeout(Duration::from_secs(5), conn_done_rx)
            .await
            .expect("stalled socket write must abort promptly after filesystem-only checkout revocation")
            .unwrap();
        assert!(!conn_ok, "aborted stalled write must terminate the HTTP connection with an error");
    }

    assert!(!proof2.live(&h.app), "retained OwnedProof must report not live after linked checkout .git removal");

    // 7. Root OwnedProof invalidates when the root directory is replaced by a different directory
    //    at the exact same path (different directory identity).
    let root_dir_str = non_git.ws.location["directory"].as_str().unwrap().to_owned();
    let root_proof = owns_proof(&non_git.app, &non_git.ws, &root_dir_str).await.unwrap().unwrap();
    assert!(root_proof.live(&non_git.app));
    let moved_aside = non_git._dir.0.join("project-replaced");
    std::fs::rename(&non_git.ws.path, &moved_aside).unwrap();
    std::fs::create_dir(&non_git.ws.path).unwrap();
    assert!(
        !root_proof.live(&non_git.app),
        "Root OwnedProof must invalidate when the checkout directory is replaced at the same path"
    );
}

#[tokio::test]
async fn active_sessions_rechecks_after_mid_publication_move_and_warms_cold_inventory_past_root_session() {
    let h = Harness::new("active-mid-move", true, true).await;
    let linked = h.linked.clone().unwrap();
    let outside = h._dir.0.join("moved-outside-mid-recheck");
    std::fs::create_dir_all(&outside).unwrap();
    let root_dir = h.ws.path.clone();

    // Verify cold cache starts not warm.
    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws));

    // Replace the fake native endpoint with one serving BOTH `ses_a_root` (sorted first, fast)
    // and `ses_z_linked` (sorted second, requires linked inventory).
    let app_for_move = h.app.clone();
    let root_for_srv = root_dir.clone();
    let linked_for_srv = linked.clone();
    let outside_for_srv = outside.clone();
    let enable_mid_move = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let enable_mid_move_srv = enable_mid_move.clone();
    let ses_a_moved = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ses_a_moved_srv = ses_a_moved.clone();
    let ses_z_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let ses_z_calls_srv = ses_z_calls.clone();

    let custom_router = Router::new().fallback(any(move |request: Request| {
        let app_for_move = app_for_move.clone();
        let root = root_for_srv.clone();
        let linked = linked_for_srv.clone();
        let outside = outside_for_srv.clone();
        let enable_mid_move = enable_mid_move_srv.clone();
        let ses_a_moved = ses_a_moved_srv.clone();
        let ses_z_calls = ses_z_calls_srv.clone();
        async move {
            let path = request.uri().path();
            match (request.method().clone(), path) {
                (Method::GET, "/api/location") => {
                    let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                        .ok()
                        .and_then(|url| {
                            url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                        })
                        .unwrap_or_else(|| root.to_string_lossy().into_owned());
                    Json(json!({
                        "directory": requested,
                        "project": {"id": "project_root_probe", "directory": root, "canonical": root}
                    }))
                    .into_response()
                }
                (Method::GET, "/api/worktree") => {
                    Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                }
                (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                (Method::GET, "/api/session/active") => Json(json!({
                    "data": {
                        "ses_a_root": {"type": "running"},
                        "ses_z_linked": {"type": "running"}
                    }
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_a_root") => {
                    let dir = if ses_a_moved.load(std::sync::atomic::Ordering::SeqCst) { &outside } else { &root };
                    Json(json!({
                        "data": {"id": "ses_a_root", "projectID": "project_root_probe", "location": {"directory": dir}}
                    }))
                    .into_response()
                }
                (Method::GET, "/api/session/ses_z_linked") => {
                    let n = ses_z_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    // During the first publication placement recheck of `ses_z_linked` (call 2),
                    // AFTER `ses_a_root` already passed its first placement check, move `ses_a_root`
                    // out of scope and fire `note_session_placement_change()`.
                    if enable_mid_move.load(std::sync::atomic::Ordering::SeqCst) && n == 1 {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        if !ses_a_moved.swap(true, std::sync::atomic::Ordering::SeqCst) {
                            app_for_move.note_session_placement_change(Some("ses_a_root"));
                        }
                    }
                    Json(json!({
                        "data": {"id": "ses_z_linked", "projectID": "project_root_probe", "location": {"directory": linked}}
                    }))
                    .into_response()
                }
                _ => Status::NOT_IMPLEMENTED.into_response(),
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let custom_addr = listener.local_addr().unwrap();
    let custom_task = tokio::spawn(async move {
        let _ = axum::serve(listener, custom_router).await;
    });
    h.app.native.replace_test_endpoint(custom_addr);

    // 1. Cold cache with `ses_a_root` sorted before `ses_z_linked`: inventory warms and both publish.
    let mut cold_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    cold_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let cold_res = crate::opencode::proxy::relay(State(h.app.clone()), cold_req).await.unwrap();
    assert_eq!(cold_res.status(), Status::OK);
    let cold_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(cold_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(cold_body["data"].get("ses_a_root").is_some());
    assert!(cold_body["data"].get("ses_z_linked").is_some());
    assert!(crate::worktrees::is_inventory_warm(&h.app, &h.ws));

    // 2. Mid-publication move: `ses_a_root` passes its placement recheck first, then moves while
    //    `ses_z_linked` is rechecking. The placement revision fence triggers a confirmation pass
    //    that drops `ses_a_root` before publishing!
    ses_z_calls.store(0, std::sync::atomic::Ordering::SeqCst);
    enable_mid_move.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut move_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    move_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let move_res = crate::opencode::proxy::relay(State(h.app.clone()), move_req).await.unwrap();
    assert_eq!(move_res.status(), Status::OK);
    let move_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(move_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(
        move_body["data"].get("ses_a_root").is_none(),
        "session that moved after its first placement check must not publish: {move_body}"
    );
    assert!(move_body["data"].get("ses_z_linked").is_some());

    // 3. Invalidating the cached inventory immediately marks it NOT warm so a subsequent
    //    paginated `/api/session/active` keeps the full cold-scan budget while refreshing.
    crate::worktrees::inventory::invalidate(&h.app);
    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws), "expired/invalidated inventory must not report warm");

    // 4. Removing `linked/.git` DURING the placement recheck prevents `ses_z_linked` from
    //    publishing (legacy caller receives 502; paginated caller gets `incomplete: true` with
    //    `ses_z_linked` excluded).
    let remove_git_on_recheck = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let remove_git_srv = remove_git_on_recheck.clone();
    let linked_for_rm = linked.clone();
    let root_for_rm = root_dir.clone();
    let z_calls_rm = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let z_calls_rm_srv = z_calls_rm.clone();
    let rm_router = Router::new().fallback(any(move |request: Request| {
        let remove_git = remove_git_srv.clone();
        let linked = linked_for_rm.clone();
        let root = root_for_rm.clone();
        let z_calls = z_calls_rm_srv.clone();
        async move {
            let path = request.uri().path();
            match (request.method().clone(), path) {
                (Method::GET, "/api/location") => {
                    let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                        .ok()
                        .and_then(|url| {
                            url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                        })
                        .unwrap_or_else(|| root.to_string_lossy().into_owned());
                    Json(json!({
                        "directory": requested,
                        "project": {"id": "project_root_probe", "directory": root, "canonical": root}
                    }))
                    .into_response()
                }
                (Method::GET, "/api/worktree") => {
                    Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                }
                (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                (Method::GET, "/api/session/active") => Json(json!({
                    "data": {"ses_z_linked": {"type": "running"}}
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_z_linked") => {
                    let n = z_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if n == 1 && remove_git.swap(false, std::sync::atomic::Ordering::SeqCst) {
                        let _ = std::fs::remove_file(linked.join(".git"));
                    }
                    Json(json!({
                        "data": {"id": "ses_z_linked", "projectID": "project_root_probe", "location": {"directory": linked}}
                    }))
                    .into_response()
                }
                _ => Status::NOT_IMPLEMENTED.into_response(),
            }
        }
    }));
    let rm_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let rm_addr = rm_listener.local_addr().unwrap();
    let rm_task = tokio::spawn(async move {
        let _ = axum::serve(rm_listener, rm_router).await;
    });
    h.app.native.replace_test_endpoint(rm_addr);
    let mut rm_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    rm_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let rm_res = crate::opencode::proxy::relay(State(h.app.clone()), rm_req).await.unwrap();
    assert_eq!(rm_res.status(), Status::OK);
    let rm_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(rm_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(
        rm_body["data"].get("ses_z_linked").is_none() && rm_body["incomplete"] == true,
        "checkout .git removed during placement recheck must exclude ses_z_linked before publication: {rm_body}"
    );

    rm_task.abort();
    custom_task.abort();
}

#[tokio::test]
async fn active_sessions_guards_two_checkout_revocation_shared_deadline_and_foreign_isolation() {
    use axum::{Router, body::Body, http::Request, routing::any};
    use tokio_util::sync::CancellationToken;

    let h = Harness::new("active-r8-guards", true, true).await;
    let root_dir = h.ws.path.clone();
    let linked_a = h.linked.clone().unwrap();
    // Create a second linked worktree (`linked-b`) in the same repo so we have two distinct
    // linked checkouts A and B.
    let linked_b_raw = h._dir.0.join("linked-b");
    git_fixture(&root_dir, &["worktree", "add", "--quiet", "--detach", linked_b_raw.to_str().unwrap()]).await;
    let linked_b = dunce::canonicalize(&linked_b_raw).unwrap();
    let linked_a_git_backup = std::fs::read(linked_a.join(".git")).unwrap();
    let linked_a_admin_dir = {
        let git_text = String::from_utf8(linked_a_git_backup.clone()).unwrap();
        let raw = git_text.trim().strip_prefix("gitdir:").unwrap().trim();
        let path = Path::new(raw);
        if path.is_absolute() { path.to_path_buf() } else { linked_a.join(path) }
    };
    let linked_a_commondir_path = linked_a_admin_dir.join("commondir");
    let linked_a_commondir_backup = std::fs::read(&linked_a_commondir_path).unwrap();
    let foreign_same_proj = h._dir.0.join("foreign-unowned-checkout");
    std::fs::create_dir_all(&foreign_same_proj).unwrap();
    let foreign_same_proj = dunce::canonicalize(&foreign_same_proj).unwrap();

    let linked_a_str = linked_a.to_string_lossy().into_owned();
    let linked_b_str = linked_b.to_string_lossy().into_owned();

    let mode = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mode_srv = mode.clone();
    let slow_tail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let slow_tail_srv = slow_tail.clone();
    let root_srv = root_dir.clone();
    let a_srv = linked_a.clone();
    let b_srv = linked_b.clone();
    let foreign_srv = foreign_same_proj.clone();

    let router = Router::new().fallback(any(move |request: Request<Body>| {
        let mode = mode_srv.clone();
        let slow_tail = slow_tail_srv.clone();
        let root = root_srv.clone();
        let linked_a = a_srv.clone();
        let linked_b = b_srv.clone();
        let foreign_dir = foreign_srv.clone();
        async move {
            let path = request.uri().path();
            let current_mode = mode.load(std::sync::atomic::Ordering::SeqCst);
            match (request.method().clone(), path) {
                (Method::GET, "/api/location") => {
                    let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                        .ok()
                        .and_then(|url| {
                            url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                        })
                        .unwrap_or_else(|| root.to_string_lossy().into_owned());
                    Json(json!({
                        "directory": requested,
                        "project": {"id": "project_root_probe", "directory": root, "canonical": root}
                    }))
                    .into_response()
                }
                (Method::GET, "/api/worktree") => {
                    if current_mode == 2 {
                        // Cold inventory near the shared filter deadline.
                        tokio::time::sleep(Duration::from_millis(160)).await;
                    }
                    Json(json!([{"directory": root}, {"directory": linked_a}, {"directory": linked_b}])).into_response()
                }
                (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                (Method::GET, "/api/session") => {
                    // Mode 3: healthy workspace with foreign broken lookups (same projectID outside
                    // owned checkouts + native workspaceID exclusion).
                    // Mode 4: workspace with an owned broken lookup (`ses_own_broken` in project list).
                    let mut rows = vec![
                        json!({"id": "ses_a", "projectID": "project_root_probe", "location": {"directory": linked_a}}),
                        json!({"id": "ses_b", "projectID": "project_root_probe", "location": {"directory": linked_b}}),
                        json!({"id": "ses_foreign_same_proj", "projectID": "project_root_probe", "location": {"directory": foreign_dir}}),
                        json!({"id": "ses_foreign_ws", "projectID": "project_root_probe", "location": {"directory": root, "workspaceID": "ws_remote"}}),
                    ];
                    if current_mode == 4 {
                        rows.push(json!({"id": "ses_own_broken", "projectID": "project_root_probe", "location": {"directory": root}}));
                    }
                    Json(json!({"data": rows, "cursor": {"next": null}})).into_response()
                }
                (Method::GET, "/api/session/active") => {
                    if current_mode == 2 && slow_tail.load(std::sync::atomic::Ordering::SeqCst) {
                        // Delay upstream headers before cold inventory runs so both share one deadline.
                        tokio::time::sleep(Duration::from_millis(150)).await;
                    }
                    let data = match current_mode {
                        2 => json!({
                            "ses_01": {"type": "running"},
                            "ses_02": {"type": "running"},
                            "ses_03": {"type": "running"},
                            "ses_04": {"type": "running"},
                        }),
                        3 => json!({
                            "ses_a": {"type": "running"},
                            "ses_b": {"type": "running"},
                            "ses_foreign_broken": {"type": "running"},
                            "ses_foreign_same_proj": {"type": "running"},
                            "ses_foreign_ws": {"type": "running"},
                        }),
                        4 => json!({
                            "ses_a": {"type": "running"},
                            "ses_own_broken": {"type": "running"},
                        }),
                        _ => json!({
                            "ses_a": {"type": "running"},
                            "ses_b": {"type": "running"},
                        }),
                    };
                    Json(json!({ "data": data })).into_response()
                }
                (Method::GET, "/api/session/ses_a") => Json(json!({
                    "data": {"id": "ses_a", "projectID": "project_root_probe", "location": {"directory": linked_a}}
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_b") => Json(json!({
                    "data": {"id": "ses_b", "projectID": "project_root_probe", "location": {"directory": linked_b}}
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_01") => Json(json!({
                    "data": {"id": "ses_01", "projectID": "project_root_probe", "location": {"directory": root}}
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_02") => {
                    if current_mode == 2 {
                        tokio::time::sleep(Duration::from_millis(60)).await;
                    }
                    Json(json!({
                        "data": {"id": "ses_02", "projectID": "project_root_probe", "location": {"directory": linked_a}}
                    }))
                    .into_response()
                }
                (Method::GET, "/api/session/ses_03" | "/api/session/ses_04") => {
                    if current_mode == 2 && slow_tail.load(std::sync::atomic::Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(1200)).await;
                    }
                    let sid = path.rsplit('/').next().unwrap();
                    Json(json!({
                        "data": {"id": sid, "projectID": "project_root_probe", "location": {"directory": linked_b}}
                    }))
                    .into_response()
                }
                (
                    Method::GET,
                    "/api/session/ses_foreign_broken"
                    | "/api/session/ses_foreign_same_proj"
                    | "/api/session/ses_foreign_ws"
                    | "/api/session/ses_own_broken",
                ) => Status::INTERNAL_SERVER_ERROR.into_response(),
                _ => Status::NOT_IMPLEMENTED.into_response(),
            }
        }
    }));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    h.app.native.replace_test_endpoint(addr);

    // 1. Two-checkout mid-proof revocation race on a non-stalled response:
    //    `linked-a` is checked first and passes; while `linked-b` is checked, `linked-a/.git` is
    //    removed on disk. Neither legacy nor paginated responses may publish `ses_a`.
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let armed_hook = armed.clone();
    let linked_a_hook = linked_a.clone();
    let linked_b_match = linked_b_str.clone();
    crate::opencode::proxy::active_sessions::set_test_proof_hook(
        h.ws.id,
        Some(Arc::new(move |dir: &str| {
            if dir == linked_b_match && armed_hook.swap(false, std::sync::atomic::Ordering::SeqCst) {
                let _ = std::fs::remove_file(linked_a_hook.join(".git"));
            }
        })),
    );
    let mut legacy_race_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    legacy_race_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let legacy_race_err = crate::opencode::proxy::relay(State(h.app.clone()), legacy_race_req).await.unwrap_err();
    assert_eq!(
        legacy_race_err.0,
        Status::BAD_GATEWAY,
        "legacy /api/session/active must fail closed with 502 when checkout A loses .git while checkout B is checked"
    );

    // Restore `linked-a/.git` and verify paginated non-stalled response also omits `ses_a` and
    // marks `incomplete: true` while keeping `ses_b`.
    std::fs::write(linked_a.join(".git"), &linked_a_git_backup).unwrap();
    crate::worktrees::inventory::invalidate(&h.app);
    armed.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut paged_race_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    paged_race_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let paged_race_res = crate::opencode::proxy::relay(State(h.app.clone()), paged_race_req).await.unwrap();
    assert_eq!(paged_race_res.status(), Status::OK);
    let paged_race_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(paged_race_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(
        paged_race_body["data"].get("ses_a").is_none(),
        "revoked checkout A must not publish on paginated non-stalled response: {paged_race_body}"
    );
    assert!(paged_race_body["data"].get("ses_b").is_some(), "live checkout B should publish: {paged_race_body}");
    assert_eq!(paged_race_body["incomplete"], json!(true));
    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.ws.id, None);
    std::fs::write(linked_a.join(".git"), &linked_a_git_backup).unwrap();

    // 1b. Administrative marker revocation race while leaving checkout `.git` pointer intact:
    //     alter `<admin>/commondir` during checkout B's proof check without touching `linked-a/.git`.
    let admin_armed = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let admin_armed_hook = admin_armed.clone();
    let commondir_hook = linked_a_commondir_path.clone();
    let linked_b_admin_match = linked_b_str.clone();
    crate::worktrees::inventory::invalidate(&h.app);
    crate::opencode::proxy::active_sessions::set_test_proof_hook(
        h.ws.id,
        Some(Arc::new(move |dir: &str| {
            if dir == linked_b_admin_match && admin_armed_hook.swap(false, std::sync::atomic::Ordering::SeqCst) {
                let _ = std::fs::write(&commondir_hook, b"../foreign-git-admin\n");
            }
        })),
    );
    let mut admin_legacy_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    admin_legacy_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let admin_legacy_err = crate::opencode::proxy::relay(State(h.app.clone()), admin_legacy_req).await.unwrap_err();
    assert_eq!(
        admin_legacy_err.0,
        Status::BAD_GATEWAY,
        "altering admin commondir while leaving checkout .git intact must block legacy publication"
    );
    std::fs::write(&linked_a_commondir_path, &linked_a_commondir_backup).unwrap();
    crate::worktrees::inventory::invalidate(&h.app);
    admin_armed.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut admin_paged_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    admin_paged_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let admin_paged_res = crate::opencode::proxy::relay(State(h.app.clone()), admin_paged_req).await.unwrap();
    assert_eq!(admin_paged_res.status(), Status::OK);
    let admin_paged_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(admin_paged_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(
        admin_paged_body["data"].get("ses_a").is_none() && admin_paged_body["incomplete"] == true,
        "altering admin commondir must omit ses_a from paginated response while .git pointer stays intact: {admin_paged_body}"
    );
    assert!(admin_paged_body["data"].get("ses_b").is_some());
    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.ws.id, None);
    std::fs::write(&linked_a_commondir_path, &linked_a_commondir_backup).unwrap();

    // 2. Unrelated session deletion during final proof pass must NOT cause 502 for this workspace.
    let app_for_unrelated = h.app.clone();
    let linked_a_match = linked_a_str.clone();
    crate::opencode::proxy::active_sessions::set_test_proof_hook(
        h.ws.id,
        Some(Arc::new(move |dir: &str| {
            if dir == linked_a_match {
                app_for_unrelated.note_session_placement_change(Some("ses_unrelated_other_workspace"));
            }
        })),
    );
    crate::worktrees::inventory::invalidate(&h.app);
    let mut unrelated_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    unrelated_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let unrelated_res = crate::opencode::proxy::relay(State(h.app.clone()), unrelated_req).await.unwrap();
    assert_eq!(unrelated_res.status(), Status::OK);
    let unrelated_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(unrelated_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(unrelated_body["data"].get("ses_a").is_some() && unrelated_body["data"].get("ses_b").is_some());
    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.ws.id, None);

    // 3. Repeated cold reads with delayed upstream headers near the shared pre-dispatch deadline
    //    publish a verified page + cursor well within total budget and complete via continuation.
    mode.store(2, std::sync::atomic::Ordering::SeqCst);
    let tight = crate::opencode::proxy::active_sessions::ActiveBudgets {
        total: Duration::from_millis(1400),
        publication_reserve: Duration::from_millis(350),
        final_proof_reserve: Duration::from_millis(100),
        page: Duration::from_millis(350),
    };
    crate::opencode::proxy::active_sessions::set_test_budgets(h.ws.id, Some(tight));
    for _ in 0..2 {
        crate::worktrees::inventory::invalidate(&h.app);
        slow_tail.store(true, std::sync::atomic::Ordering::SeqCst);
        let started = std::time::Instant::now();
        let mut cold_req = Request::builder()
            .method(Method::GET)
            .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        cold_req.extensions_mut().insert(Principal(CancellationToken::new()));
        let cold_res = crate::opencode::proxy::relay(State(h.app.clone()), cold_req).await.unwrap();
        let elapsed = started.elapsed();
        assert_eq!(cold_res.status(), Status::OK);
        assert!(
            elapsed < tight.total + Duration::from_millis(300),
            "cold page near shared deadline must publish within end-to-end budget, took {elapsed:?}"
        );
        let page1: Value =
            serde_json::from_slice(&axum::body::to_bytes(cold_res.into_body(), usize::MAX).await.unwrap()).unwrap();
        let cursor = page1["nextCursor"]
            .as_str()
            .expect("cold page hitting filter deadline must still return a valid nextCursor");
        assert!(page1["data"].get("ses_01").is_some());

        // Follow-up continuation completes the remaining sessions cleanly with warm inventory.
        slow_tail.store(false, std::sync::atomic::Ordering::SeqCst);
        let mut next_req = Request::builder()
            .method(Method::GET)
            .uri(format!("{}/api/session/active?paginated=1&after={cursor}", h.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        next_req.extensions_mut().insert(Principal(CancellationToken::new()));
        let next_res = crate::opencode::proxy::relay(State(h.app.clone()), next_req).await.unwrap();
        assert_eq!(next_res.status(), Status::OK);
        let page2: Value =
            serde_json::from_slice(&axum::body::to_bytes(next_res.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert!(
            page2["data"].get("ses_03").is_some() && page2["data"].get("ses_04").is_some(),
            "continuation after cold page must finish remaining sessions cleanly: {page2}"
        );
    }
    crate::opencode::proxy::active_sessions::set_test_budgets(h.ws.id, None);

    // 4. Foreign failed lookup (`ses_foreign_broken` -> 500) does NOT cause 502 for a healthy
    //    legacy workspace once `GET /api/session?project=...` establishes it is foreign; an OWN
    //    failed lookup (`ses_own_broken` -> 500) STILL returns 502 for legacy callers.
    mode.store(3, std::sync::atomic::Ordering::SeqCst);
    let mut foreign_broken_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    foreign_broken_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let foreign_broken_res = crate::opencode::proxy::relay(State(h.app.clone()), foreign_broken_req).await.unwrap();
    assert_eq!(foreign_broken_res.status(), Status::OK);
    let foreign_broken_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(foreign_broken_res.into_body(), usize::MAX).await.unwrap())
            .unwrap();
    assert!(foreign_broken_body["data"].get("ses_a").is_some() && foreign_broken_body["data"].get("ses_b").is_some());
    assert!(foreign_broken_body["data"].get("ses_foreign_broken").is_none());
    assert!(foreign_broken_body["data"].get("ses_foreign_same_proj").is_none());
    assert!(foreign_broken_body["data"].get("ses_foreign_ws").is_none());

    mode.store(4, std::sync::atomic::Ordering::SeqCst);
    let mut own_broken_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    own_broken_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let own_broken_err = crate::opencode::proxy::relay(State(h.app.clone()), own_broken_req).await.unwrap_err();
    assert_eq!(
        own_broken_err.0,
        Status::BAD_GATEWAY,
        "legacy /api/session/active must still return 502 when an OWNED session's record lookup fails"
    );

    // 5. Non-Git workspace failed-lookup fallback uses literal `directory` query parameter (not
    //    `location[directory]`) and ignores unrelated foreign failed sessions.
    let ng = Harness::new("active-r9-nongit", false, false).await;
    let ng_root = ng.ws.path.clone();
    let ng_foreign = ng._dir.0.join("ng-foreign");
    std::fs::create_dir_all(&ng_foreign).unwrap();
    let ng_foreign = dunce::canonicalize(&ng_foreign).unwrap();
    let seen_session_list_query = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let seen_q_srv = seen_session_list_query.clone();
    let ng_root_srv = ng_root.clone();
    let ng_foreign_srv = ng_foreign.clone();
    let ng_router = Router::new().fallback(any(move |request: Request<Body>| {
        let seen_q = seen_q_srv.clone();
        let ng_root = ng_root_srv.clone();
        let ng_foreign = ng_foreign_srv.clone();
        async move {
            match (request.method().clone(), request.uri().path()) {
                (Method::GET, "/api/session/active") => Json(json!({
                    "data": {
                        "ses_ng_own": {"type": "running"},
                        "ses_ng_foreign_broken": {"type": "running"},
                    }
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_ng_own") => Json(json!({
                    "data": {"id": "ses_ng_own", "location": {"directory": ng_root}}
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_ng_foreign_broken") => Status::INTERNAL_SERVER_ERROR.into_response(),
                (Method::GET, "/api/session") => {
                    let pairs: Vec<(String, String)> =
                        reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                            .map(|u| u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect())
                            .unwrap_or_default();
                    *seen_q.lock().unwrap() = pairs.clone();
                    // Only honor literal `directory` filter (matching native OpenCode `session.list`).
                    let filtered = pairs.iter().any(|(k, v)| k == "directory" && v == ng_root.to_str().unwrap());
                    let rows = if filtered {
                        vec![json!({"id": "ses_ng_own", "location": {"directory": ng_root}})]
                    } else {
                        vec![
                            json!({"id": "ses_ng_own", "location": {"directory": ng_root}}),
                            json!({"id": "ses_ng_foreign_broken", "location": {"directory": ng_foreign}}),
                        ]
                    };
                    Json(json!({"data": rows, "cursor": {"next": null}})).into_response()
                }
                _ => Status::NOT_IMPLEMENTED.into_response(),
            }
        }
    }));
    let ng_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ng_addr = ng_listener.local_addr().unwrap();
    let ng_task = tokio::spawn(async move {
        let _ = axum::serve(ng_listener, ng_router).await;
    });
    ng.app.native.replace_test_endpoint(ng_addr);
    let mut ng_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", ng.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    ng_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let ng_res = crate::opencode::proxy::relay(State(ng.app.clone()), ng_req).await.unwrap();
    assert_eq!(ng_res.status(), Status::OK);
    let ng_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(ng_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(ng_body["data"].get("ses_ng_own").is_some());
    assert!(ng_body["data"].get("ses_ng_foreign_broken").is_none());
    let qs = seen_session_list_query.lock().unwrap().clone();
    assert!(
        qs.iter().any(|(k, _)| k == "directory") && !qs.iter().any(|(k, _)| k == "location[directory]"),
        "non-Git fallback must query native literal `directory` parameter: {qs:?}"
    );

    ng_task.abort();
    task.abort();
}

#[tokio::test]
async fn active_sessions_fences_withheld_sse_moves_inbound_moves_and_post_status_body() {
    use axum::{Json, Router, body::Body, extract::Request, http::Method, response::IntoResponse, routing::any};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let h = Harness::new("active-r10-fences", true, true).await;
    let root_str = h.ws.path.to_string_lossy().into_owned();
    let linked_a = h.linked.clone().unwrap();
    let outside = h._dir.0.join("outside-r10");
    std::fs::create_dir_all(&outside).unwrap();
    let outside = dunce::canonicalize(&outside).unwrap();
    let linked_a_str = linked_a.to_string_lossy().into_owned();
    let outside_str = outside.to_string_lossy().into_owned();

    // Modes:
    // 1: `ses_a` moves out during `TEST_PROOF_HOOK` AFTER Step 4's lookup with NO SSE event.
    // 2: `ses_a_in` starts foreign in Step 2, moves INTO `linked_a` while `ses_z` is looked up
    //    (with SSE event), and recheck succeeds.
    // 3: Same as mode 2, except recheck of `ses_a_in` fails with 500.
    // 4: Healthy single session used to verify reading body AFTER `total_deadline` succeeds once
    //    HTTP 200 has been selected.
    let mode = Arc::new(AtomicUsize::new(1));
    let ses_a_moved = Arc::new(AtomicBool::new(false));
    let ses_a_calls = Arc::new(AtomicUsize::new(0));
    let ses_a_in_moved = Arc::new(AtomicBool::new(false));
    let ses_z_seen = Arc::new(AtomicUsize::new(0));

    let mode_srv = mode.clone();
    let ses_a_moved_srv = ses_a_moved.clone();
    let ses_a_calls_srv = ses_a_calls.clone();
    let ses_a_in_moved_srv = ses_a_in_moved.clone();
    let ses_z_seen_srv = ses_z_seen.clone();
    let app_srv = h.app.clone();
    let root_srv = root_str.clone();
    let linked_srv = linked_a_str.clone();
    let outside_srv = outside_str.clone();

    let router = Router::new().fallback(any(move |req: Request<Body>| {
        let mode = mode_srv.load(Ordering::SeqCst);
        let ses_a_moved = ses_a_moved_srv.clone();
        let ses_a_calls = ses_a_calls_srv.clone();
        let ses_a_in_moved = ses_a_in_moved_srv.clone();
        let ses_z_seen = ses_z_seen_srv.clone();
        let app = app_srv.clone();
        let root = root_srv.clone();
        let linked = linked_srv.clone();
        let outside = outside_srv.clone();
        async move {
            match (req.method().clone(), req.uri().path()) {
                (Method::GET, "/api/location") => Json(json!({
                    "directory": root,
                    "project": {"id": "project_r10", "directory": root, "canonical": root}
                }))
                .into_response(),
                (Method::GET, "/api/worktree") => {
                    Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                }
                (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                (Method::GET, "/api/session/active") => match mode {
                    1 | 4 => Json(json!({"data": {"ses_a": {"type": "running"}}})).into_response(),
                    2 | 3 => Json(json!({
                        "data": {
                            "ses_a_in": {"type": "running"},
                            "ses_z": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    _ => Status::NOT_IMPLEMENTED.into_response(),
                },
                (Method::GET, "/api/session/ses_a") => {
                    ses_a_calls.fetch_add(1, Ordering::SeqCst);
                    let dir = if ses_a_moved.load(Ordering::SeqCst) { &outside } else { &linked };
                    Json(json!({"data": {"id": "ses_a", "projectID": "project_r10", "location": {"directory": dir}}}))
                        .into_response()
                }
                (Method::GET, "/api/session/ses_a_in") => {
                    if ses_a_in_moved.load(Ordering::SeqCst) {
                        if mode == 3 {
                            return Status::INTERNAL_SERVER_ERROR.into_response();
                        }
                        Json(json!({
                            "data": {"id": "ses_a_in", "projectID": "project_r10", "location": {"directory": linked}}
                        }))
                        .into_response()
                    } else {
                        Json(json!({
                            "data": {"id": "ses_a_in", "projectID": "project_other", "location": {"directory": outside}}
                        }))
                        .into_response()
                    }
                }
                (Method::GET, "/api/session/ses_z") => {
                    let n = ses_z_seen.fetch_add(1, Ordering::SeqCst);
                    if matches!(mode, 2 | 3) && n == 0 {
                        // Give `ses_a_in` time to classify as foreign first, then move it IN.
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        ses_a_in_moved.store(true, Ordering::SeqCst);
                        app.note_session_placement_change(Some("ses_a_in"));
                    }
                    Json(json!({
                        "data": {"id": "ses_z", "projectID": "project_r10", "location": {"directory": linked}}
                    }))
                    .into_response()
                }
                _ => Status::NOT_IMPLEMENTED.into_response(),
            }
        }
    }));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    h.app.native.replace_test_endpoint(addr);

    // 1. Move `ses_a` out of the workspace during Step 5's filesystem proof pass (AFTER Step 4's
    //    lookup) while withholding its SSE event (no `note_session_placement_change`).
    //    Publication must fail closed with 502 instead of publishing the moved session.
    let ses_a_moved_hook = ses_a_moved.clone();
    crate::opencode::proxy::active_sessions::set_test_proof_hook(
        h.ws.id,
        Some(Arc::new(move |_| {
            ses_a_moved_hook.store(true, Ordering::SeqCst);
        })),
    );
    let mut withheld_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    withheld_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let withheld_err = crate::opencode::proxy::relay(State(h.app.clone()), withheld_req).await.unwrap_err();
    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.ws.id, None);
    assert_eq!(
        withheld_err.0,
        Status::BAD_GATEWAY,
        "session moved out after Step 4 lookup with SSE withheld must fail closed, never publish"
    );
    assert!(ses_a_moved.load(Ordering::SeqCst), "proof hook must actually have executed after Step 4 lookup");
    assert_eq!(
        ses_a_calls.load(Ordering::SeqCst),
        3,
        "must execute Step 2 lookup, Step 4 recheck, and Step 5c final authoritative confirmation"
    );
    ses_a_moved.store(false, Ordering::SeqCst);

    // 2a. Session initially classified foreign moves INTO workspace during Step 2 -> both legacy
    //     and paginated responses recheck and include `ses_a_in`, and paginated emits `paginated: true`.
    mode.store(2, Ordering::SeqCst);
    for (suffix, expect_paginated) in [("", false), ("?paginated=1", true)] {
        ses_a_in_moved.store(false, Ordering::SeqCst);
        ses_z_seen.store(0, Ordering::SeqCst);
        let mut req = Request::builder()
            .method(Method::GET)
            .uri(format!("{}/api/session/active{suffix}", h.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(Principal(CancellationToken::new()));
        let res = crate::opencode::proxy::relay(State(h.app.clone()), req).await.unwrap();
        assert_eq!(res.status(), Status::OK);
        let body: Value =
            serde_json::from_slice(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert!(
            body["data"].get("ses_a_in").is_some(),
            "session moving INTO workspace mid-scan must be rechecked and included ({suffix}): {body}"
        );
        assert!(body["data"].get("ses_z").is_some());
        if expect_paginated {
            assert_eq!(body["paginated"], json!(true));
        } else {
            assert!(body.get("paginated").is_none());
        }
    }

    // 2b. When rechecking the foreign-turned-owned session fails, legacy fails closed with 502
    //     and paginated returns `incomplete: true` with `paginated: true` and no cursor skipping it.
    mode.store(3, Ordering::SeqCst);
    ses_a_in_moved.store(false, Ordering::SeqCst);
    ses_z_seen.store(0, Ordering::SeqCst);
    let mut legacy_fail_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    legacy_fail_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let legacy_fail_err = crate::opencode::proxy::relay(State(h.app.clone()), legacy_fail_req).await.unwrap_err();
    assert_eq!(legacy_fail_err.0, Status::BAD_GATEWAY);

    ses_a_in_moved.store(false, Ordering::SeqCst);
    ses_z_seen.store(0, Ordering::SeqCst);
    let mut paged_fail_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    paged_fail_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let paged_fail_res = crate::opencode::proxy::relay(State(h.app.clone()), paged_fail_req).await.unwrap();
    assert_eq!(paged_fail_res.status(), Status::OK);
    let paged_fail_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(paged_fail_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(paged_fail_body["paginated"], json!(true));
    assert_eq!(paged_fail_body["incomplete"], json!(true));
    assert!(paged_fail_body.get("nextCursor").is_none());

    // 3. Budgeted validation completes BEFORE selecting HTTP 200: reading the body AFTER
    //    `total_deadline` has elapsed must NOT abort or truncate the already-validated 200 body.
    mode.store(4, Ordering::SeqCst);
    crate::opencode::proxy::active_sessions::set_test_budgets(
        h.ws.id,
        Some(crate::opencode::proxy::active_sessions::ActiveBudgets {
            total: Duration::from_millis(800),
            publication_reserve: Duration::from_millis(300),
            final_proof_reserve: Duration::from_millis(150),
            page: Duration::from_millis(400),
        }),
    );
    let mut body_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    body_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let body_res = crate::opencode::proxy::relay(State(h.app.clone()), body_req).await.unwrap();
    crate::opencode::proxy::active_sessions::set_test_budgets(h.ws.id, None);
    assert_eq!(body_res.status(), Status::OK);
    tokio::time::sleep(Duration::from_millis(900)).await;
    let body_bytes = axum::body::to_bytes(body_res.into_body(), usize::MAX)
        .await
        .expect("already-validated 200 response body must not abort on post-status deadline expiry");
    let body_json: Value = serde_json::from_slice(&body_bytes).unwrap();
    assert!(body_json["data"].get("ses_a").is_some());

    task.abort();
}

#[tokio::test]
async fn active_sessions_fences_brokered_moves_reverse_confirm_omitted_returns_and_cursor_prefix() {
    use axum::{Json, Router, body::Body, extract::Request, http::Method, response::IntoResponse, routing::any};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let h = Harness::new("active-r11-fences", true, true).await;
    let root_str = h.ws.path.to_string_lossy().into_owned();
    let linked_a = h.linked.clone().unwrap();
    let outside = h._dir.0.join("outside-r11");
    std::fs::create_dir_all(&outside).unwrap();
    let outside = dunce::canonicalize(&outside).unwrap();
    let linked_a_str = linked_a.to_string_lossy().into_owned();
    let outside_str = outside.to_string_lossy().into_owned();

    // Modes:
    // 1: Brokered `POST /api/session/ses_a/move` held mid-flight (with SSE withheld) while
    //    `GET /api/session/active` runs.
    // 2: Two sessions (`ses_a`, `ses_b`): `ses_a` moves out (withheld SSE) during `ses_b`'s
    //    Step 5c forward check; sequential reverse Step 5c must catch `ses_a`.
    // 3: Provisionally omitted `MovedOrGone`: `ses_a` starts owned in Step 2, moves out for
    //    Step 4 (`MovedOrGone`, leaving `owned_proofs` empty), then moves back in before
    //    publication (`note_session_placement_change(Some("ses_a"))`).
    // 4: Paginated cursor prefix invalidation: Page 1 stops at `ses_mid`; `ses_below` (< `ses_mid`)
    //    moves in before Page 2 -> Page 2 must mark `incomplete: true`.
    let mode = Arc::new(AtomicUsize::new(1));
    let move_entered = Arc::new(tokio::sync::Notify::new());
    let move_release = Arc::new(tokio::sync::Notify::new());
    let ses_a_moved = Arc::new(AtomicBool::new(false));
    let ses_a_calls = Arc::new(AtomicUsize::new(0));
    let ses_b_calls = Arc::new(AtomicUsize::new(0));
    let slow_page1_tail = Arc::new(AtomicBool::new(false));

    let mode_srv = mode.clone();
    let move_entered_srv = move_entered.clone();
    let move_release_srv = move_release.clone();
    let ses_a_moved_srv = ses_a_moved.clone();
    let ses_a_calls_srv = ses_a_calls.clone();
    let ses_b_calls_srv = ses_b_calls.clone();
    let slow_page1_tail_srv = slow_page1_tail.clone();
    let app_srv = h.app.clone();
    let root_srv = root_str.clone();
    let linked_srv = linked_a_str.clone();
    let outside_srv = outside_str.clone();

    let router = Router::new().fallback(any(move |req: Request<Body>| {
        let mode = mode_srv.load(Ordering::SeqCst);
        let move_entered = move_entered_srv.clone();
        let move_release = move_release_srv.clone();
        let ses_a_moved = ses_a_moved_srv.clone();
        let ses_a_calls = ses_a_calls_srv.clone();
        let ses_b_calls = ses_b_calls_srv.clone();
        let slow_page1_tail = slow_page1_tail_srv.clone();
        let app = app_srv.clone();
        let root = root_srv.clone();
        let linked = linked_srv.clone();
        let outside = outside_srv.clone();
        async move {
            match (req.method().clone(), req.uri().path()) {
                (Method::GET, "/api/location") => {
                    let requested = reqwest::Url::parse(&format!("http://localhost{}", req.uri()))
                        .ok()
                        .and_then(|url| {
                            url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                        })
                        .unwrap_or_else(|| root.clone());
                    Json(json!({
                        "directory": requested,
                        "project": {"id": "project_root_probe", "directory": root, "canonical": root}
                    }))
                    .into_response()
                }
                (Method::GET, "/api/worktree") => {
                    Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                }
                (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                (Method::POST, "/api/rpc/codenomad.missions/scheduleCarrierRead") => {
                    Json(json!({"output": {"owned": false}})).into_response()
                }
                (Method::DELETE, "/api/session/ses_a") => {
                    move_entered.notify_one();
                    move_release.notified().await;
                    ses_a_moved.store(true, Ordering::SeqCst);
                    Status::NO_CONTENT.into_response()
                }
                (Method::GET, "/api/session/active") => match mode {
                    1 | 3 => Json(json!({"data": {"ses_a": {"type": "running"}}})).into_response(),
                    2 => Json(json!({
                        "data": {
                            "ses_a": {"type": "running"},
                            "ses_b": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    4 => Json(json!({
                        "data": {
                            "ses_01": {"type": "running"},
                            "ses_02_mid": {"type": "running"},
                            "ses_03_tail": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    _ => Status::NOT_IMPLEMENTED.into_response(),
                },
                (Method::GET, "/api/session/ses_a") => {
                    let n = ses_a_calls.fetch_add(1, Ordering::SeqCst);
                    if mode == 3 {
                        // Call 0 (Step 2): owned at `linked`, then move `ses_a` out + fire SSE so
                        // Step 4 runs and observes `MovedOrGone`.
                        // Call 1 (Step 4): returns `outside` (`MovedOrGone`), and simultaneously
                        // moves `ses_a` back IN via `note_session_placement_change` so publication
                        // must NOT return a false-empty 200.
                        if n == 0 {
                            app.note_session_placement_change(Some("ses_a"));
                            return Json(json!({
                                "data": {"id": "ses_a", "projectID": "project_root_probe", "location": {"directory": linked}}
                            }))
                            .into_response();
                        }
                        if n == 1 {
                            app.note_session_placement_change(Some("ses_a"));
                            return Json(json!({
                                "data": {"id": "ses_a", "projectID": "project_other", "location": {"directory": outside}}
                            }))
                            .into_response();
                        }
                        return Json(json!({
                            "data": {"id": "ses_a", "projectID": "project_root_probe", "location": {"directory": linked}}
                        }))
                        .into_response();
                    }
                    let dir = if ses_a_moved.load(Ordering::SeqCst) { &outside } else { &linked };
                    Json(json!({"data": {"id": "ses_a", "projectID": "project_root_probe", "location": {"directory": dir}}}))
                        .into_response()
                }
                (Method::GET, "/api/session/ses_b") => {
                    let n = ses_b_calls.fetch_add(1, Ordering::SeqCst);
                    if mode == 2 && n == 1 {
                        // Call 0 is Step 2; call 1 is Step 5c forward pass (after `ses_a` already
                        // passed forward Step 5c). Move `ses_a` out WITHOUT any SSE event!
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        ses_a_moved.store(true, Ordering::SeqCst);
                    }
                    Json(json!({
                        "data": {"id": "ses_b", "projectID": "project_root_probe", "location": {"directory": linked}}
                    }))
                    .into_response()
                }
                (Method::GET, "/api/session/ses_01") => Json(json!({
                    "data": {"id": "ses_01", "projectID": "project_root_probe", "location": {"directory": root}}
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_02_mid") => {
                    if slow_page1_tail.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(40)).await;
                    }
                    Json(json!({
                        "data": {"id": "ses_02_mid", "projectID": "project_root_probe", "location": {"directory": linked}}
                    }))
                    .into_response()
                }
                (Method::GET, "/api/session/ses_03_tail") => {
                    if slow_page1_tail.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(700)).await;
                    }
                    Json(json!({
                        "data": {"id": "ses_03_tail", "projectID": "project_root_probe", "location": {"directory": linked}}
                    }))
                    .into_response()
                }
                _ => Status::NOT_IMPLEMENTED.into_response(),
            }
        }
    }));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    h.app.native.replace_test_endpoint(addr);

    // 1. Brokered `DELETE /api/session/ses_a` held mid-flight with SSE withheld fences
    //    `GET /api/session/active` via `PlacementMutationGuard` so it never publishes `ses_a`
    //    while the brokered mutation is in flight.
    {
        let del_app = h.app.clone();
        let del_path = format!("{}/api/session/ses_a", h.ws.proxy_path);
        let del_task = tokio::spawn(async move {
            let mut del_req = Request::builder().method(Method::DELETE).uri(del_path).body(Body::empty()).unwrap();
            del_req.extensions_mut().insert(Principal(CancellationToken::new()));
            crate::opencode::proxy::relay(State(del_app), del_req).await
        });
        tokio::time::timeout(Duration::from_secs(3), move_entered.notified()).await.unwrap();

        let mut active_req = Request::builder()
            .method(Method::GET)
            .uri(format!("{}/api/session/active", h.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        active_req.extensions_mut().insert(Principal(CancellationToken::new()));
        let active_err = crate::opencode::proxy::relay(State(h.app.clone()), active_req).await.unwrap_err();
        assert_eq!(
            active_err.0,
            Status::BAD_GATEWAY,
            "active sessions must fail closed while a brokered session delete is in flight"
        );

        move_release.notify_one();
        let del_res = del_task.await.unwrap().unwrap();
        assert_eq!(del_res.status(), Status::NO_CONTENT);
    }

    // 1b. Global brokered move guard (`begin_session_placement_mutation(None)`) also fences
    //     `GET /api/session/active` even when SSE is withheld.
    {
        ses_a_moved.store(false, Ordering::SeqCst);
        let _global_guard = h.app.begin_session_placement_mutation(None);
        let mut active_req = Request::builder()
            .method(Method::GET)
            .uri(format!("{}/api/session/active", h.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        active_req.extensions_mut().insert(Principal(CancellationToken::new()));
        let active_err = crate::opencode::proxy::relay(State(h.app.clone()), active_req).await.unwrap_err();
        assert_eq!(
            active_err.0,
            Status::BAD_GATEWAY,
            "active sessions must fail closed while a global placement mutation guard is held"
        );
    }

    // 2. Two-session sequential forward-then-reverse Step 5c catches `ses_a` moving out during
    //    `ses_b`'s forward check even with SSE completely withheld.
    mode.store(2, Ordering::SeqCst);
    ses_a_moved.store(false, Ordering::SeqCst);
    ses_a_calls.store(0, Ordering::SeqCst);
    ses_b_calls.store(0, Ordering::SeqCst);
    let mut rev_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    rev_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let rev_err = crate::opencode::proxy::relay(State(h.app.clone()), rev_req).await.unwrap_err();
    assert_eq!(
        rev_err.0,
        Status::BAD_GATEWAY,
        "reverse Step 5c confirmation must catch earlier session moving out during later session's check"
    );
    assert!(
        ses_a_calls.load(Ordering::SeqCst) >= 3,
        "ses_a must be checked in Step 2, forward Step 5c, and reverse Step 5c"
    );

    // 3. Provisionally omitted `MovedOrGone` session returning to the workspace before publication
    //    must fail closed for legacy (502) and mark `incomplete: true` for paginated, never a
    //    false-empty authoritative 200.
    mode.store(3, Ordering::SeqCst);
    ses_a_calls.store(0, Ordering::SeqCst);
    let mut legacy_ret_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    legacy_ret_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let legacy_ret_err = crate::opencode::proxy::relay(State(h.app.clone()), legacy_ret_req).await.unwrap_err();
    assert_eq!(
        legacy_ret_err.0,
        Status::BAD_GATEWAY,
        "legacy /api/session/active must return 502 if a provisionally omitted MovedOrGone session moves back in"
    );

    ses_a_calls.store(0, Ordering::SeqCst);
    let mut paged_ret_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    paged_ret_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let paged_ret_res = crate::opencode::proxy::relay(State(h.app.clone()), paged_ret_req).await.unwrap();
    assert_eq!(paged_ret_res.status(), Status::OK);
    let paged_ret_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(paged_ret_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(paged_ret_body["paginated"], json!(true));
    assert_eq!(
        paged_ret_body["incomplete"],
        json!(true),
        "paginated response must mark incomplete when a provisionally omitted MovedOrGone session moves back in: {paged_ret_body}"
    );

    // 4. Paginated continuation cursor binds to prefix placement authority: if a session sorting
    //    at or before the cursor moves in between Page 1 and Page 2, Page 2 marks `incomplete: true`.
    mode.store(4, Ordering::SeqCst);
    slow_page1_tail.store(true, Ordering::SeqCst);
    crate::opencode::proxy::active_sessions::set_test_budgets(
        h.ws.id,
        Some(crate::opencode::proxy::active_sessions::ActiveBudgets {
            total: Duration::from_millis(2000),
            publication_reserve: Duration::from_millis(300),
            final_proof_reserve: Duration::from_millis(100),
            page: Duration::from_millis(220),
        }),
    );
    let mut page1_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    page1_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let page1_res = crate::opencode::proxy::relay(State(h.app.clone()), page1_req).await.unwrap();
    assert_eq!(page1_res.status(), Status::OK);
    let page1_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(page1_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    let cursor =
        page1_body["nextCursor"].as_str().expect("page 1 hitting page budget before ses_03_tail must issue nextCursor");
    assert!(page1_body["data"].get("ses_01").is_some());

    // Move a session sorting below the cursor into the workspace before Page 2 runs.
    h.app.note_session_placement_change(Some("ses_00_inbound"));
    slow_page1_tail.store(false, Ordering::SeqCst);
    let mut page2_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1&after={cursor}", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    page2_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let page2_res = crate::opencode::proxy::relay(State(h.app.clone()), page2_req).await.unwrap();
    crate::opencode::proxy::active_sessions::set_test_budgets(h.ws.id, None);
    assert_eq!(page2_res.status(), Status::OK);
    let page2_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(page2_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(page2_body["paginated"], json!(true));
    assert_eq!(
        page2_body["incomplete"],
        json!(true),
        "continuation page must mark incomplete when a session at or before the cursor moved after page 1: {page2_body}"
    );
    assert!(page2_body["data"].get("ses_03_tail").is_some());

    task.abort();
}
