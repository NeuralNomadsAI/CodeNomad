//! A lane is ordered: a prompt's events must not make its reply wait for Git.
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{Json, Router, extract::Request, http::StatusCode, response::IntoResponse, routing::any};
use serde_json::json;
use tokio::time::timeout;

use super::super::{
    lanes::Lanes,
    routes::{Routes, lane},
};
use super::{build_bridge_test_app, drain_hub};

#[tokio::test]
async fn a_prompt_and_its_reply_arrive_from_any_worktree_while_git_is_hung() {
    let _serial = crate::git::test_git_serial().await;
    let dir = crate::shared::test_dir("bridge-slow-git");
    let root = dir.join("repo");
    let nested = root.join(".codenomad").join("worktrees").join("nested");
    let external = dir.join("external");
    let brand_new = dir.join("brand-new");
    std::fs::create_dir_all(&root).unwrap();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    };
    let add_worktree =
        |path: &std::path::Path| git(&["worktree", "add", "--quiet", "--detach", path.to_str().unwrap()]);
    git(&["init", "-q"]);
    git(&["-c", "user.name=test", "-c", "user.email=test@example.com", "commit", "--allow-empty", "-q", "-m", "init"]);
    add_worktree(&nested);
    add_worktree(&external);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let location = json!({"directory": root, "project": {"id": "prj_slow", "directory": root, "canonical": root}});
    let rows = json!([{"directory": root}, {"directory": nested}, {"directory": external}]);
    let router = Router::new().fallback(any(move |req: Request| {
        let (location, rows) = (location.clone(), rows.clone());
        async move {
            match (req.method().as_str(), req.uri().path()) {
                ("GET", "/api/location") => Json(location).into_response(),
                ("GET", "/api/worktree") => Json(rows).into_response(),
                ("POST", "/api/worktree/refresh") => StatusCode::NO_CONTENT.into_response(),
                _ => StatusCode::NOT_FOUND.into_response(),
            }
        }
    }));
    let http = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (app, ws) = build_bridge_test_app(&dir, &root, addr);
    let endpoint = app.native.endpoint().unwrap();
    assert!(crate::worktrees::linked::event_catalogue_at(&app, &ws, &endpoint).await.is_some());
    crate::worktrees::linked::invalidate(&app);

    let hang = crate::git_exec::block_git_for_test().await;
    add_worktree(&brand_new);
    let routes = Arc::new(Routes::default());
    let generation = routes.reset_locations();
    let lanes = Arc::new(Lanes::default());
    let sub = app.events.subscribe();
    let sent = ["session.inbox.enqueued", "session.inbox.delivered", "session.text.delta"];
    for (session, directory) in [("ses_nested", &nested), ("ses_external", &external), ("ses_new", &brand_new)] {
        for kind in sent {
            let event = json!({"type": kind, "data": {"sessionID": session}, "location": {"directory": directory}});
            assert!(lanes.enqueue_root(
                &app,
                &routes,
                lane(&event),
                512,
                event,
                endpoint.clone(),
                (Instant::now(), 0),
                generation,
                1,
            ));
        }
        let mut received = Vec::new();
        let arrived = timeout(Duration::from_secs(5), async {
            while received.len() < sent.len() {
                received.extend(
                    drain_hub(&app, &sub)
                        .into_iter()
                        .filter(|frame| frame["event"]["data"]["sessionID"] == session)
                        .map(|frame| frame["event"]["type"].as_str().unwrap().to_owned()),
                );
                if received.len() < sent.len() {
                    sub.ready.notified().await;
                }
            }
        })
        .await;
        assert!(arrived.is_ok(), "{session}: only {received:?} arrived while Git was hung");
        assert_eq!(received, sent, "{session}");
    }

    drop(hang);
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
