use super::super::{Move, catalogue, place, remove::remove_owned};
use super::{cascade_move, make_app, run_git, session_row};
use crate::{App, auth::Principal};
use axum::{
    Extension, Json, Router,
    extract::{Path as Route, Request, State},
    http::{Method, StatusCode as Status},
    response::IntoResponse,
    routing::any,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn remove_rollback_guards_active_descendants_unexpected_children_and_placement_state() {
    let _serial = crate::git::test_git_serial().await;

    #[derive(Clone, Copy)]
    enum Mode {
        ActiveChild,
        UnexpectedDescendant,
        CleanRollbackChecksGuards,
    }

    for mode in [Mode::ActiveChild, Mode::UnexpectedDescendant, Mode::CleanRollbackChecksGuards] {
        let label = match mode {
            Mode::ActiveChild => "remove-rb-active-child",
            Mode::UnexpectedDescendant => "remove-rb-unexpected-child",
            Mode::CleanRollbackChecksGuards => "remove-rb-placement-guards",
        };
        let dir = crate::shared::test_dir(label);
        let main_repo = dir.join("repo");
        std::fs::create_dir_all(&main_repo).unwrap();
        run_git(&main_repo, &["init", "-q", "-b", "main"]).await;
        run_git(&main_repo, &["config", "user.email", "test@example.com"]).await;
        run_git(&main_repo, &["config", "user.name", "Test"]).await;
        std::fs::write(main_repo.join("README.md"), "ok\n").unwrap();
        run_git(&main_repo, &["add", "README.md"]).await;
        run_git(&main_repo, &["commit", "-q", "-m", "init"]).await;

        let wt_target = dir.join("wt-target");
        run_git(&main_repo, &["worktree", "add", "-q", "-b", "target", wt_target.to_str().unwrap()]).await;
        let main_canon = dunce::canonicalize(&main_repo).unwrap();
        let target_canon = dunce::canonicalize(&wt_target).unwrap();

        struct GuardFixture {
            root: PathBuf,
            target: PathBuf,
            mode: Mode,
            sessions: Mutex<Vec<Value>>,
            active: Mutex<HashMap<String, Value>>,
            moves: Mutex<Vec<(String, String)>>,
            delete_seen: AtomicBool,
            app_slot: Mutex<Option<Arc<App>>>,
            child_guard_observed: AtomicBool,
        }

        let fixture = Arc::new(GuardFixture {
            root: main_canon.clone(),
            target: target_canon.clone(),
            mode,
            sessions: Mutex::new(vec![
                session_row("ses_rb_guard_parent", "prj_rb_guard", None, target_canon.to_str().unwrap()),
                session_row(
                    "ses_rb_guard_child",
                    "prj_rb_guard",
                    Some("ses_rb_guard_parent"),
                    target_canon.to_str().unwrap(),
                ),
            ]),
            active: Mutex::new(HashMap::new()),
            moves: Mutex::new(Vec::new()),
            delete_seen: AtomicBool::new(false),
            app_slot: Mutex::new(None),
            child_guard_observed: AtomicBool::new(false),
        });

        let router = Router::new().fallback(any({
            let f = fixture.clone();
            move |req: Request| {
                let f = f.clone();
                async move {
                    let method = req.method().clone();
                    let path = req.uri().path().to_owned();
                    let query = req.uri().query().unwrap_or_default().to_owned();
                    let body = axum::body::to_bytes(req.into_body(), 256 * 1024).await.unwrap_or_default();
                    match (method, path.as_str()) {
                        (Method::GET, "/api/location") => {
                            let requested = reqwest::Url::parse(&format!("http://localhost/?{query}"))
                                .ok()
                                .and_then(|u| {
                                    u.query_pairs()
                                        .find(|(k, _)| k == "location[directory]")
                                        .map(|(_, v)| v.into_owned())
                                })
                                .unwrap_or_else(|| f.root.to_string_lossy().into_owned());
                            Json(json!({
                                "directory": requested,
                                "project": {"id": "prj_rb_guard", "directory": f.root, "canonical": f.root}
                            }))
                            .into_response()
                        }
                        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                        (Method::GET, "/api/worktree") => {
                            Json(json!([{"directory": f.root}, {"directory": f.target}])).into_response()
                        }
                        (Method::GET, "/api/debug/location" | "/api/project") => Json(json!([])).into_response(),
                        (Method::GET, "/api/shell" | "/api/pty") => Json(json!({"data": []})).into_response(),
                        (Method::GET, "/api/session/active") => {
                            let map = f.active.lock().unwrap().clone();
                            Json(json!({"data": map})).into_response()
                        }
                        (Method::GET, "/api/session") => {
                            let url = reqwest::Url::parse(&format!("http://localhost/?{query}")).unwrap();
                            let parent = url.query_pairs().find(|(k, _)| k == "parentID").map(|(_, v)| v.into_owned());
                            let rows: Vec<_> = f
                                .sessions
                                .lock()
                                .unwrap()
                                .iter()
                                .filter(|r| parent.as_deref().is_none_or(|p| r["parentID"] == p))
                                .cloned()
                                .collect();
                            Json(json!({"data": rows, "cursor": {}})).into_response()
                        }
                        (Method::GET, p) if p.starts_with("/api/experimental/session/") && p.ends_with("/terminal") => {
                            Json(json!({"data": []})).into_response()
                        }
                        (Method::GET, p) if p.starts_with("/api/session/") => {
                            let id = p.trim_start_matches("/api/session/");
                            let row = f.sessions.lock().unwrap().iter().find(|s| s["id"] == id).cloned();
                            match row {
                                Some(row) => Json(json!({"data": row})).into_response(),
                                None => Status::NOT_FOUND.into_response(),
                            }
                        }
                        (Method::POST, p) if p.starts_with("/api/session/") && p.ends_with("/move") => {
                            let id = p.trim_start_matches("/api/session/").trim_end_matches("/move").to_owned();
                            let payload: Value = serde_json::from_slice(&body).unwrap();
                            let dest = payload["directory"].as_str().unwrap().to_owned();
                            if f.delete_seen.load(Ordering::SeqCst)
                                && let Some(app) = f.app_slot.lock().unwrap().clone()
                            {
                                // Take snapshot during rollback move: `changed_since(now, ["ses_child"])` is true
                                // only when `ses_child` has an active in-flight placement mutation guard.
                                let rev = app.session_placement_snapshot();
                                if app.session_placement_changed_since(rev, &["ses_rb_guard_child".to_owned()]) {
                                    f.child_guard_observed.store(true, Ordering::SeqCst);
                                }
                            }
                            f.moves.lock().unwrap().push((id.clone(), dest.clone()));
                            cascade_move(&mut f.sessions.lock().unwrap(), &id, &dest);
                            Json(json!({"ok": true})).into_response()
                        }
                        (Method::DELETE, "/api/worktree") => {
                            f.delete_seen.store(true, Ordering::SeqCst);
                            match f.mode {
                                Mode::ActiveChild => {
                                    f.active
                                        .lock()
                                        .unwrap()
                                        .insert("ses_rb_guard_child".into(), json!({"status": "busy"}));
                                }
                                Mode::UnexpectedDescendant => {
                                    f.sessions.lock().unwrap().push(session_row(
                                        "ses_rb_guard_intruder",
                                        "prj_rb_guard",
                                        Some("ses_rb_guard_parent"),
                                        f.root.to_str().unwrap(),
                                    ));
                                }
                                Mode::CleanRollbackChecksGuards => {}
                            }
                            Status::BAD_REQUEST.into_response()
                        }
                        _ => Status::NOT_IMPLEMENTED.into_response(),
                    }
                }
            }
        }));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let http = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let (app, ws_id, ws) = make_app(&dir, &main_canon, addr, "prj_rb_guard");
        *fixture.app_slot.lock().unwrap() = Some(app.clone());
        let slug = catalogue(&app, &ws, false)
            .await
            .unwrap()
            .trees
            .iter()
            .find(|t| t.registered() == target_canon)
            .unwrap()
            .slug
            .clone();

        let err =
            remove_owned(app, ws_id.to_string(), slug, false, Principal(CancellationToken::new())).await.unwrap_err();
        let moves = fixture.moves.lock().unwrap().clone();
        match mode {
            Mode::ActiveChild => {
                assert_eq!(err.0, Status::CONFLICT);
                assert_eq!(err.1["error"], "Active sessions block this operation");
                assert_eq!(moves.len(), 1, "active child must block rollback before parent moves");
            }
            Mode::UnexpectedDescendant => {
                assert_eq!(err.0, Status::CONFLICT);
                assert_eq!(err.1["error"], "Evacuation rollback requires manual reconciliation");
                assert_eq!(moves.len(), 1, "unexpected descendant at root must block rollback before parent moves");
            }
            Mode::CleanRollbackChecksGuards => {
                assert_eq!(err.0, Status::BAD_GATEWAY);
                assert_eq!(moves.len(), 2, "evacuation + parent rollback move");
                assert!(
                    fixture.child_guard_observed.load(Ordering::SeqCst),
                    "rollback must hold family placement-mutation guards for descendants"
                );
            }
        }

        http.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[tokio::test]
async fn place_rollback_checks_inactive_and_unexpected_descendants() {
    let _serial = crate::git::test_git_serial().await;

    #[derive(Clone, Copy)]
    enum Mode {
        ActiveChild,
        UnexpectedDescendant,
    }

    for mode in [Mode::ActiveChild, Mode::UnexpectedDescendant] {
        let label = match mode {
            Mode::ActiveChild => "place-rb-active-child",
            Mode::UnexpectedDescendant => "place-rb-unexpected-child",
        };
        let dir = crate::shared::test_dir(label);
        let main_repo = dir.join("repo");
        std::fs::create_dir_all(&main_repo).unwrap();
        run_git(&main_repo, &["init", "-q", "-b", "main"]).await;
        run_git(&main_repo, &["config", "user.email", "test@example.com"]).await;
        run_git(&main_repo, &["config", "user.name", "Test"]).await;
        std::fs::write(main_repo.join("README.md"), "ok\n").unwrap();
        run_git(&main_repo, &["add", "README.md"]).await;
        run_git(&main_repo, &["commit", "-q", "-m", "init"]).await;

        let wt_feature = dir.join("wt-feature");
        let wt_other = dir.join("wt-other");
        run_git(&main_repo, &["worktree", "add", "-q", "-b", "feature", wt_feature.to_str().unwrap()]).await;
        run_git(&main_repo, &["worktree", "add", "-q", "-b", "other", wt_other.to_str().unwrap()]).await;
        let main_canon = dunce::canonicalize(&main_repo).unwrap();
        let feature_canon = dunce::canonicalize(&wt_feature).unwrap();
        let other_canon = dunce::canonicalize(&wt_other).unwrap();

        struct PlaceRollbackFixture {
            root: PathBuf,
            feature: PathBuf,
            other: PathBuf,
            mode: Mode,
            sessions: Mutex<Vec<Value>>,
            active: Mutex<HashMap<String, Value>>,
            moves: Mutex<Vec<String>>,
        }

        let fixture = Arc::new(PlaceRollbackFixture {
            root: main_canon.clone(),
            feature: feature_canon.clone(),
            other: other_canon.clone(),
            mode,
            sessions: Mutex::new(vec![
                session_row("ses_place_rb_root", "prj_place_rb", None, main_canon.to_str().unwrap()),
                session_row(
                    "ses_place_rb_child",
                    "prj_place_rb",
                    Some("ses_place_rb_root"),
                    main_canon.to_str().unwrap(),
                ),
                session_row(
                    "ses_place_rb_fail",
                    "prj_place_rb",
                    Some("ses_place_rb_root"),
                    other_canon.to_str().unwrap(),
                ),
            ]),
            active: Mutex::new(HashMap::new()),
            moves: Mutex::new(Vec::new()),
        });

        let router = Router::new().fallback(any({
            let f = fixture.clone();
            move |req: Request| {
                let f = f.clone();
                async move {
                    let method = req.method().clone();
                    let path = req.uri().path().to_owned();
                    let query = req.uri().query().unwrap_or_default().to_owned();
                    let body = axum::body::to_bytes(req.into_body(), 256 * 1024).await.unwrap_or_default();
                    match (method, path.as_str()) {
                        (Method::GET, "/api/location") => {
                            let requested = reqwest::Url::parse(&format!("http://localhost/?{query}"))
                                .ok()
                                .and_then(|u| {
                                    u.query_pairs()
                                        .find(|(k, _)| k == "location[directory]")
                                        .map(|(_, v)| v.into_owned())
                                })
                                .unwrap_or_else(|| f.root.to_string_lossy().into_owned());
                            Json(json!({
                                "directory": requested,
                                "project": {"id": "prj_place_rb", "directory": f.root, "canonical": f.root}
                            }))
                            .into_response()
                        }
                        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                        (Method::GET, "/api/worktree") => Json(json!([
                            {"directory": f.root},
                            {"directory": f.feature},
                            {"directory": f.other},
                        ]))
                        .into_response(),
                        (Method::GET, "/api/session/active") => {
                            let map = f.active.lock().unwrap().clone();
                            Json(json!({"data": map})).into_response()
                        }
                        (Method::GET, "/api/session") => {
                            let url = reqwest::Url::parse(&format!("http://localhost/?{query}")).unwrap();
                            let parent = url.query_pairs().find(|(k, _)| k == "parentID").map(|(_, v)| v.into_owned());
                            let rows: Vec<_> = f
                                .sessions
                                .lock()
                                .unwrap()
                                .iter()
                                .filter(|r| parent.as_deref().is_none_or(|p| r["parentID"] == p))
                                .cloned()
                                .collect();
                            Json(json!({"data": rows, "cursor": {}})).into_response()
                        }
                        (Method::GET, p) if p.starts_with("/api/session/") => {
                            let id = p.trim_start_matches("/api/session/");
                            let row = f.sessions.lock().unwrap().iter().find(|s| s["id"] == id).cloned();
                            match row {
                                Some(row) => Json(json!({"data": row})).into_response(),
                                None => Status::NOT_FOUND.into_response(),
                            }
                        }
                        (Method::POST, p) if p.starts_with("/api/session/") && p.ends_with("/move") => {
                            let id = p.trim_start_matches("/api/session/").trim_end_matches("/move").to_owned();
                            let payload: Value = serde_json::from_slice(&body).unwrap();
                            let dest = payload["directory"].as_str().unwrap().to_owned();
                            f.moves.lock().unwrap().push(id.clone());
                            if id == "ses_place_rb_fail" {
                                match f.mode {
                                    Mode::ActiveChild => {
                                        f.active
                                            .lock()
                                            .unwrap()
                                            .insert("ses_place_rb_child".into(), json!({"status": "busy"}));
                                    }
                                    Mode::UnexpectedDescendant => {
                                        f.sessions.lock().unwrap().push(session_row(
                                            "ses_place_rb_intruder",
                                            "prj_place_rb",
                                            Some("ses_place_rb_root"),
                                            f.feature.to_str().unwrap(),
                                        ));
                                    }
                                }
                                return Status::INTERNAL_SERVER_ERROR.into_response();
                            }
                            cascade_move(&mut f.sessions.lock().unwrap(), &id, &dest);
                            Json(json!({"ok": true})).into_response()
                        }
                        _ => Status::NOT_IMPLEMENTED.into_response(),
                    }
                }
            }
        }));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let http = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let (app, ws_id, ws) = make_app(&dir, &main_canon, addr, "prj_place_rb");
        let feature_slug = catalogue(&app, &ws, false)
            .await
            .unwrap()
            .trees
            .iter()
            .find(|t| t.registered() == feature_canon)
            .unwrap()
            .slug
            .clone();

        let err = place(
            State(app.clone()),
            Route((ws_id.to_string(), "ses_place_rb_root".into())),
            Extension(Principal(CancellationToken::new())),
            Json(Move { worktree_slug: feature_slug }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, Status::CONFLICT);
        match mode {
            Mode::ActiveChild => assert_eq!(err.1["error"], "Active sessions block this operation"),
            Mode::UnexpectedDescendant => assert_eq!(err.1["error"], "Session move requires manual recovery"),
        }
        assert_eq!(
            *fixture.moves.lock().unwrap(),
            vec!["ses_place_rb_root", "ses_place_rb_fail"],
            "rollback must abort before issuing a cascading move on ses_place_rb_root"
        );

        http.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
