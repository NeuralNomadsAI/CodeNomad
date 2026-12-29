//! Read-path non-blocking behaviour under a hung Git process, case-independent main
//! checkout recognition, removal/replacement detection, and preserved write proofs.
use super::{Harness, git_fixture};
use crate::{
    auth::Principal,
    worktrees::{
        linked,
        ownership::{self, media_directory},
        placement_for, placement_verified,
    },
};
use axum::{
    body::Body,
    extract::Request,
    http::{Method, StatusCode as Status},
    response::IntoResponse,
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

const FAST_BUDGET: Duration = Duration::from_millis(500);

#[tokio::test]
async fn a_nested_repository_proves_departure_from_a_plain_folder_or_after_an_inventory_read() {
    let _git = crate::git::test_git_serial().await;
    for git in [false, true] {
        let h = Harness::new("nested-departure", git, false).await;
        if git {
            std::fs::write(h.ws.path.join(".git/extra.cfg"), "[user]\n\tname = Fixture\n").unwrap();
            git_fixture(&h.ws.path, &["config", "include.path", "extra.cfg"]).await;
        }
        let child = h.ws.path.join("child");
        std::fs::create_dir(&child).unwrap();
        let location = json!({"directory": child});
        if !git {
            assert!(placement_for(&h.app, &h.ws, &location, true).await.is_ok());
        }
        git_fixture(&child, &["init", "--quiet"]).await;
        assert_eq!(placement_for(&h.app, &h.ws, &location, true).await.err(), Some(true));
    }
}

fn other_case(path: &std::path::Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) { path.to_uppercase() } else { path.into_owned() }
}

#[tokio::test]
async fn reads_never_wait_for_hung_git_nested_external_cold_and_invalidated() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("slow-git-reads", true, true).await;
    let endpoint = h.app.native.endpoint().unwrap();
    let external = h.linked.clone().unwrap();
    let nested = h.ws.path.join(".codenomad").join("worktrees").join("nested-wt");
    std::fs::create_dir_all(nested.parent().unwrap()).unwrap();
    git_fixture(&h.ws.path, &["worktree", "add", "--quiet", "--detach", nested.to_str().unwrap()]).await;
    let subfolder = h.ws.path.join("sub");
    std::fs::create_dir(&subfolder).unwrap();
    let other_repository = h.ws.path.join("other");
    std::fs::create_dir(&other_repository).unwrap();
    git_fixture(&other_repository, &["init", "--quiet"]).await;
    let other_str = other_repository.to_string_lossy().into_owned();

    for (folder, plain) in [(&subfolder, true), (&h.ws.path, false), (&other_repository, false), (&nested, false)] {
        assert_eq!(ownership::plain_subfolder(&h.app.scope, &h.ws.path, folder), plain, "{folder:?}");
    }

    // The main checkout is recognised whatever the letter case of its path (Windows).
    let root_case = other_case(&h.ws.path);
    let nested_str = nested.to_string_lossy().into_owned();
    let external_str = external.to_string_lossy().into_owned();
    let sub_str = subfolder.to_string_lossy().into_owned();

    // 1. Cold / post-restart (empty cache) with Git completely hung.
    let hang = crate::git_exec::block_git_for_test().await;

    let main_placed =
        tokio::time::timeout(FAST_BUDGET, placement_for(&h.app, &h.ws, &json!({"directory": root_case}), true))
            .await
            .expect("main checkout with another letter case must not wait for Git")
            .expect("main checkout with another letter case must be accepted");
    assert_eq!(main_placed.slug, "root");
    assert!(main_placed.owns_now(&h.app.scope, &h.ws, &root_case));

    let cold_nested =
        tokio::time::timeout(FAST_BUDGET, placement_for(&h.app, &h.ws, &json!({"directory": nested_str}), true))
            .await
            .expect("cold nested worktree placement must not wait for Git")
            .expect("cold nested worktree must be owned");
    assert!(cold_nested.slug.starts_with("worktree-"), "slug={}", cold_nested.slug);

    let cold_external =
        tokio::time::timeout(FAST_BUDGET, placement_for(&h.app, &h.ws, &json!({"directory": external_str}), true))
            .await
            .expect("cold external worktree placement must not wait for Git")
            .expect("cold external worktree must be owned");
    assert!(cold_external.slug.starts_with("worktree-"), "slug={}", cold_external.slug);

    let cold_nested_media =
        tokio::time::timeout(FAST_BUDGET, media_directory(&h.app, &h.ws, &endpoint, &nested, &nested, false))
            .await
            .expect("cold nested worktree media_directory must not wait for Git")
            .expect("cold nested media ok");
    assert!(cold_nested_media.is_some());

    let cold_ext_media =
        tokio::time::timeout(FAST_BUDGET, media_directory(&h.app, &h.ws, &endpoint, &external, &external, false))
            .await
            .expect("cold external worktree media_directory must not wait for Git")
            .expect("cold external media ok");
    assert!(cold_ext_media.is_some());

    let cold_sub_media =
        tokio::time::timeout(FAST_BUDGET, media_directory(&h.app, &h.ws, &endpoint, &subfolder, &subfolder, false))
            .await
            .expect("cold subfolder media_directory must not wait for Git")
            .expect("cold subfolder media ok");
    assert!(cold_sub_media.is_some());

    let cold_sub_place =
        tokio::time::timeout(FAST_BUDGET, placement_for(&h.app, &h.ws, &json!({"directory": sub_str}), true))
            .await
            .expect("cold subfolder placement must not wait for Git")
            .expect("a subfolder of the opened checkout is readable");
    assert_eq!(cold_sub_place.slug, "root");
    assert!(cold_sub_place.owns_now(&h.app.scope, &h.ws, &sub_str));

    let other = tokio::time::timeout(FAST_BUDGET, placement_for(&h.app, &h.ws, &json!({"directory": other_str}), true))
        .await
        .expect("another repository must not wait for Git");
    assert_eq!(other.err(), Some(true), "a different Git repository proves departure even inside the project");

    // Release Git and verify the slugs a scan would give.
    drop(hang);
    let fresh_cat =
        linked::http_read(&h.app, &h.ws, linked::ReadMode::Validated).await.unwrap().snapshot.catalogue().unwrap();
    let expected_ext_slug = fresh_cat.by_directory(&external_str).unwrap().slug.clone();
    assert_eq!(cold_external.slug, expected_ext_slug, "cold FS slug must match Git-scanned slug");

    // 2. Warm, post-`worktree.updated` (invalidated), and during an active hung scan.
    let hang = crate::git_exec::block_git_for_test().await;

    for phase in ["warm", "post-invalidate", "during-scan"] {
        if phase == "post-invalidate" {
            linked::invalidate(&h.app);
        }
        let scan_task = if phase == "during-scan" {
            linked::invalidate(&h.app);
            let (app, ws) = (h.app.clone(), h.ws.clone());
            let task = tokio::spawn(async move {
                let _ = linked::http_read(&app, &ws, linked::ReadMode::Fresh).await;
            });
            tokio::time::sleep(Duration::from_millis(30)).await;
            Some(task)
        } else {
            None
        };

        let m = tokio::time::timeout(FAST_BUDGET, placement_for(&h.app, &h.ws, &json!({"directory": root_case}), true))
            .await
            .unwrap_or_else(|_| panic!("{phase}: main other-case placement hung on Git"))
            .unwrap();
        assert_eq!(m.slug, "root");

        let n =
            tokio::time::timeout(FAST_BUDGET, placement_for(&h.app, &h.ws, &json!({"directory": nested_str}), true))
                .await
                .unwrap_or_else(|_| panic!("{phase}: nested placement hung on Git"))
                .unwrap();
        assert_eq!(n.slug, cold_nested.slug);

        let e =
            tokio::time::timeout(FAST_BUDGET, placement_for(&h.app, &h.ws, &json!({"directory": external_str}), true))
                .await
                .unwrap_or_else(|_| panic!("{phase}: external placement hung on Git"))
                .unwrap();
        assert_eq!(e.slug, expected_ext_slug);

        let nm = tokio::time::timeout(FAST_BUDGET, media_directory(&h.app, &h.ws, &endpoint, &nested, &nested, false))
            .await
            .unwrap_or_else(|_| panic!("{phase}: nested media hung on Git"))
            .unwrap();
        assert!(nm.is_some());

        let em =
            tokio::time::timeout(FAST_BUDGET, media_directory(&h.app, &h.ws, &endpoint, &external, &external, false))
                .await
                .unwrap_or_else(|_| panic!("{phase}: external media hung on Git"))
                .unwrap();
        assert!(em.is_some());

        if let Some(task) = scan_task {
            task.abort();
        }
    }

    drop(hang);
}

#[tokio::test]
async fn removed_and_replaced_worktrees_are_noticed_and_writes_still_wait_for_git() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("slow-git-mutations", true, true).await;
    let endpoint = h.app.native.endpoint().unwrap();
    let external = h.linked.clone().unwrap();
    let nested = h.ws.path.join(".codenomad").join("worktrees").join("nested-replace");
    std::fs::create_dir_all(nested.parent().unwrap()).unwrap();
    git_fixture(&h.ws.path, &["worktree", "add", "--quiet", "--detach", nested.to_str().unwrap()]).await;

    // Warm the cache first.
    let _ = linked::http_read(&h.app, &h.ws, linked::ReadMode::Fresh).await.unwrap();

    // 1. Writes (`capture_directory_with_refresh`) and strict media (`strict_media: true`)
    //    must still wait for their fresh Git proof when invalidated and Git is hung.
    linked::invalidate(&h.app);
    let hang = crate::git_exec::block_git_for_test().await;

    let nested_location = json!({"directory": nested.to_string_lossy()});
    assert!(
        tokio::time::timeout(Duration::from_millis(150), placement_verified(&h.app, &h.ws, &nested_location))
            .await
            .is_err(),
        "write and cleanup placement must still wait for Git after invalidation"
    );
    assert!(
        tokio::time::timeout(
            Duration::from_millis(150),
            ownership::awaited_media_directory(&h.app, &h.ws, &endpoint, &external, &external),
        )
        .await
        .is_err(),
        "pruning proof must still wait for Git"
    );
    assert!(
        tokio::time::timeout(
            Duration::from_millis(150),
            ownership::capture_directory_with_refresh(&h.app, &h.ws, &external, true),
        )
        .await
        .is_err(),
        "write ownership proof must still wait for Git after invalidation"
    );
    assert!(
        tokio::time::timeout(
            Duration::from_millis(150),
            media_directory(&h.app, &h.ws, &endpoint, &external, &external, true),
        )
        .await
        .is_err(),
        "strict_media proof must still wait for Git"
    );
    drop(hang);

    // 2. Remove the external worktree: noticed immediately (even with Git hung) and after refresh.
    git_fixture(&h.ws.path, &["worktree", "remove", "--force", external.to_str().unwrap()]).await;
    let ext_str = external.to_string_lossy().into_owned();
    {
        let _hang = crate::git_exec::block_git_for_test().await;
        let place =
            tokio::time::timeout(FAST_BUDGET, placement_for(&h.app, &h.ws, &json!({"directory": ext_str}), true))
                .await
                .expect("removed external worktree check must not wait for Git");
        assert_eq!(place.err(), Some(false), "a missing directory cannot prove another owner");
        let media = tokio::time::timeout(
            FAST_BUDGET,
            media_directory(&h.app, &h.ws, &endpoint, &external, external.parent().unwrap(), false),
        )
        .await
        .expect("removed external media check must not wait for Git")
        .unwrap();
        assert!(media.is_none(), "removed external worktree must not be owned");
    }
    let _ = linked::http_read(&h.app, &h.ws, linked::ReadMode::Fresh).await.unwrap();
    assert!(placement_for(&h.app, &h.ws, &json!({"directory": ext_str}), true).await.is_err());

    // 3. Replace both external and nested worktrees with independent repositories: noticed
    //    immediately and after refresh.
    std::fs::create_dir_all(&external).unwrap();
    git_fixture(&external, &["init", "--quiet"]).await;

    git_fixture(&h.ws.path, &["worktree", "remove", "--force", nested.to_str().unwrap()]).await;
    std::fs::create_dir_all(&nested).unwrap();
    git_fixture(&nested, &["init", "--quiet"]).await;
    let nested_str = nested.to_string_lossy().into_owned();

    {
        let _hang = crate::git_exec::block_git_for_test().await;
        let ext_place =
            tokio::time::timeout(FAST_BUDGET, placement_for(&h.app, &h.ws, &json!({"directory": ext_str}), true))
                .await
                .expect("replaced external worktree placement must not wait for Git");
        assert_eq!(ext_place.err(), Some(true), "foreign external repo must report departure");

        let ext_media =
            tokio::time::timeout(FAST_BUDGET, media_directory(&h.app, &h.ws, &endpoint, &external, &external, false))
                .await
                .expect("replaced external worktree media must not wait for Git")
                .unwrap();
        assert!(ext_media.is_none(), "foreign external repo must be refused for media");

        let nested_place =
            tokio::time::timeout(FAST_BUDGET, placement_for(&h.app, &h.ws, &json!({"directory": nested_str}), true))
                .await
                .expect("replaced nested worktree placement must not wait for Git");
        assert_eq!(nested_place.err(), Some(true), "a replacement repository owns the nested folder");
    }
    let _ = linked::http_read(&h.app, &h.ws, linked::ReadMode::Fresh).await.unwrap();
    assert!(placement_for(&h.app, &h.ws, &json!({"directory": ext_str}), true).await.is_err());
    assert!(placement_for(&h.app, &h.ws, &json!({"directory": nested_str}), true).await.is_err());
}

/// A repository that moves its worktree has no marker there: the filesystem must not call that
/// folder foreign on any of the three paths that trust it.
#[tokio::test]
async fn a_moved_worktree_of_the_opened_repository_is_left_to_git() {
    let _git = crate::git::test_git_serial().await;
    for through_include in [false, true] {
        let h = Harness::new("slow-git-moved-worktree", true, false).await;
        let endpoint = h.app.native.endpoint().unwrap();
        let outside = h._dir.0.join("outside");
        std::fs::create_dir(&outside).unwrap();
        let moved = outside.to_string_lossy().replace('\\', "/");
        if through_include {
            std::fs::write(h.ws.path.join(".git").join("extra"), format!("[core]\n\tworktree = {moved}\n")).unwrap();
            git_fixture(&h.ws.path, &["config", "include.path", "extra"]).await;
        } else {
            git_fixture(&h.ws.path, &["config", "core.worktree", &moved]).await;
        }
        let _hang = crate::git_exec::block_git_for_test().await;

        assert_eq!(ownership::fs_event_owner(&h.app.scope, &h.ws.path, &outside), None, "events");
        assert!(
            matches!(
                ownership::resolve_read_placement(&h.app, &h.ws, &outside).await,
                ownership::FastPlacement::Indeterminate
            ),
            "session read"
        );
        let missing = outside.join("missing");
        let media =
            tokio::time::timeout(FAST_BUDGET, media_directory(&h.app, &h.ws, &endpoint, &missing, &outside, false))
                .await;
        assert!(!matches!(media, Ok(Ok(None))), "conversation read");
    }
}

#[tokio::test]
async fn proxy_session_get_accepts_other_case_main_checkout_with_hung_git() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("proxy-other-case-root", true, false).await;
    let root_case = other_case(&h.ws.path);

    // An upstream session recorded with another letter case than the opened folder.
    let recorded = root_case.clone();
    let router = axum::Router::new().fallback(axum::routing::any(move |req: Request<Body>| {
        let recorded = recorded.clone();
        async move {
            if req.method() == Method::GET && req.uri().path() == "/api/session/ses_case" {
                axum::Json(json!({
                    "data": {
                        "id": "ses_case",
                        "location": {"directory": recorded},
                        "time": {"created": 1}
                    }
                }))
                .into_response()
            } else {
                Status::NOT_IMPLEMENTED.into_response()
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let _hang = crate::git_exec::block_git_for_test().await;
    let principal = Principal(CancellationToken::new());
    let mut req = Request::builder()
        .method(Method::GET)
        .uri(format!(
            "{}/api/session/ses_case?directory={}",
            h.ws.proxy_path,
            url::form_urlencoded::byte_serialize(h.ws.path.to_string_lossy().as_bytes()).collect::<String>()
        ))
        .header(crate::opencode::SESSION_PLACEMENT_HEADER, "1")
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(principal);

    let response =
        tokio::time::timeout(FAST_BUDGET, crate::opencode_proxy::relay(axum::extract::State(h.app.clone()), req))
            .await
            .expect("GET /api/session/:id with other-case directory must not wait for Git")
            .expect("GET /api/session/:id must succeed");
    assert_eq!(response.status(), Status::OK);
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    let payload: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(payload["data"]["listWorktreeSlug"], "root");

    server.abort();
}

#[tokio::test]
async fn proxy_session_rename_and_delete_reach_a_plain_subfolder_only() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("subfolder-session-writes", true, false).await;
    let subfolder = h.ws.path.join("sub");
    std::fs::create_dir(&subfolder).unwrap();
    let other_repository = h.ws.path.join("other");
    std::fs::create_dir(&other_repository).unwrap();
    git_fixture(&other_repository, &["init", "--quiet"]).await;

    for (folder, admitted) in [(subfolder, true), (other_repository, false)] {
        // The fixture answers `session.get` with this folder.
        *h.fixture.move_linked_on_recheck.lock().unwrap() = Some((folder.clone(), 1));
        for (method, body) in [(Method::PATCH, r#"{"title":"Renamed"}"#), (Method::DELETE, "")] {
            h.trace.lock().unwrap().clear();
            let mut req = Request::builder()
                .method(method.clone())
                .uri(format!("{}/api/session/ses_linked", h.ws.proxy_path))
                .header("content-type", "application/json")
                .header("content-length", body.len())
                .body(Body::from(body))
                .unwrap();
            req.extensions_mut().insert(Principal(CancellationToken::new()));
            let response = crate::opencode_proxy::relay(axum::extract::State(h.app.clone()), req).await;
            if !admitted {
                assert_eq!(response.expect_err("another repository is refused").0, Status::FORBIDDEN);
            }
            let sent = format!("native {method} /api/session/ses_linked");
            assert_eq!(h.trace.lock().unwrap().contains(&sent), admitted, "{method} {folder:?}");
        }
    }

    // Export, background jobs and favorite take the same folders.
    for (folder, admitted) in [("sub", true), ("other", false)] {
        let directory = h.ws.path.join(folder).to_string_lossy().into_owned();
        let proof = crate::worktrees::conversation_proof(&h.app, &h.ws, &directory).await.unwrap();
        assert_eq!(proof.is_some_and(|proof| proof.live(&h.app)), admitted, "{folder}");
    }
}

#[tokio::test]
async fn proxy_session_row_writes_never_wait_for_hung_git() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("slow-git-row-writes", true, true).await;
    let linked = h.linked.clone().unwrap();
    let foreign = h.ws.path.parent().unwrap().join("foreign");
    std::fs::create_dir(&foreign).unwrap();
    git_fixture(&foreign, &["init", "--quiet"]).await;
    let _hang = crate::git_exec::block_git_for_test().await;

    let request = |folder: &std::path::Path, method: &Method, query: &str, body: &'static str| {
        // The fixture answers `session.get` with this folder.
        *h.fixture.move_linked_on_recheck.lock().unwrap() = Some((folder.to_path_buf(), 1));
        h.trace.lock().unwrap().clear();
        let mut req = Request::builder()
            .method(method)
            .uri(format!("{}/api/session/ses_linked{query}", h.ws.proxy_path))
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap();
        req.extensions_mut().insert(Principal(CancellationToken::new()));
        crate::opencode_proxy::relay(axum::extract::State(h.app.clone()), req)
    };
    let sent = |method: &Method| {
        let line = format!("native {method} /api/session/ses_linked");
        h.trace.lock().unwrap().contains(&line)
    };

    // A bulk deletion also names the folder it confirmed.
    for (folder, named, admitted) in
        [(&linked, false, true), (&linked, true, true), (&h.ws.path, false, true), (&foreign, false, false)]
    {
        let mut query = String::new();
        if named {
            query.push_str("?directory=");
            query.extend(url::form_urlencoded::byte_serialize(folder.to_string_lossy().as_bytes()));
        }
        for (method, body) in
            [(Method::DELETE, ""), (Method::PATCH, r#"{"title":"Renamed"}"#), (Method::PATCH, r#"{"archived":true}"#)]
        {
            let response = tokio::time::timeout(FAST_BUDGET, request(folder, &method, &query, body))
                .await
                .expect("a write of the row alone must not wait for Git");
            let status = response.map_or_else(|refused| refused.0, |answer| answer.status());
            let expected = if admitted { Status::NO_CONTENT } else { Status::FORBIDDEN };
            assert_eq!(status, expected, "{method} {body} {folder:?}");
            assert_eq!(sent(&method), admitted, "{method} {body} {folder:?}");
        }
    }

    // Permissions change what the conversation may run: naming them keeps Git's proof.
    let permissions = request(&linked, &Method::PATCH, "", r#"{"title":"Renamed","permissions":[]}"#);
    assert!(tokio::time::timeout(FAST_BUDGET, permissions).await.is_err(), "a permissions change waits for Git");
    assert!(!sent(&Method::PATCH));
}

#[tokio::test]
async fn a_failing_post_read_proof_is_attempted_once_however_many_reads_arrive() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("read-proof-backoff", true, true).await;
    let external = h.linked.clone().unwrap().to_string_lossy().into_owned();
    let attempts = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&attempts);
    let router = axum::Router::new().fallback(axum::routing::any(move |req: Request<Body>| {
        if req.uri().path() == "/api/location" {
            counter.fetch_add(1, Ordering::SeqCst);
        }
        async { Status::INTERNAL_SERVER_ERROR }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let endpoint = h.app.native.endpoint().unwrap();

    let read = || ownership::refresh_after_read(&h.app, &h.ws, &endpoint, &external);
    for _ in 0..5 {
        read();
    }
    for _ in 0..200 {
        if attempts.load(Ordering::SeqCst) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Let that attempt fail, then keep reading inside the retry delay.
    tokio::time::sleep(Duration::from_millis(500)).await;
    for _ in 0..5 {
        read();
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(attempts.load(Ordering::SeqCst), 1);

    server.abort();
}
