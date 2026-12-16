//! Cross-route contracts exercised against the same temporary Git checkout and fake native service.
use super::*;
use axum::{
    Extension,
    extract::{Path as Param, Query, RawQuery},
    routing::{get, post},
};
use std::collections::HashMap;
use tokio::time::timeout;

#[tokio::test]
async fn git_catalogue_miss_cannot_disprove_pre_init_activity() {
    let fail = Arc::new(AtomicBool::new(false));
    let in_directory = Arc::new(AtomicBool::new(true));
    let routes = Router::new()
        .route(
            "/api/location",
            get(|State(f): State<Arc<FakeNative>>, Query(q): Query<HashMap<String, String>>| async move {
                let directory = &q["location[directory]"];
                Json(json!({"directory":directory,
                    "project":{"id":"project_p95","directory":directory,"canonical":f.root}}))
            }),
        )
        .route("/api/session/active", get(|| async { Json(json!({"data":{"ses_pre_init":{"type":"running"}}})) }))
        .route(
            "/api/session/ses_pre_init",
            get({
                let fail = fail.clone();
                move |State(f): State<Arc<FakeNative>>| async move {
                    if fail.load(Ordering::SeqCst) {
                        return Status::INTERNAL_SERVER_ERROR.into_response();
                    }
                    Json(json!({"data":{"id":"ses_pre_init","projectID":"global","location":{"directory":f.root}}}))
                        .into_response()
                }
            }),
        )
        .route(
            "/api/session",
            get({
                let in_directory = in_directory.clone();
                move |State(f): State<Arc<FakeNative>>, Query(q): Query<HashMap<String, String>>| async move {
                    let root = q.get("directory").is_some_and(|d| d == f.root.to_str().unwrap());
                    let linked = q.get("directory").is_some_and(|d| d == f.linked.to_str().unwrap());
                    let project = q.get("project").map(String::as_str);
                    if !root && !linked && project != Some("project_p95") {
                        return Status::BAD_REQUEST.into_response();
                    }
                    let rows = if root && project.is_none() && in_directory.load(Ordering::SeqCst) {
                        json!([{"id":"ses_pre_init","projectID":"global","location":{"directory":f.root}}])
                    } else {
                        json!([])
                    };
                    Json(json!({"data":rows,"cursor":{"next":null}})).into_response()
                }
            }),
        );
    let paged = "/api/session/active?paginated=1";
    let strict = "/api/session/active";
    for linked in [false, true] {
        let h = harness_with_routes("activity-pre-init", routes.clone()).await;
        if linked {
            let mut inner = h.app.inner.lock().unwrap();
            inner.workspaces[0].path = h.native.linked.clone();
            inner.workspaces[0].location = json!({"directory":h.native.linked});
        }
        fail.store(false, Ordering::SeqCst);
        in_directory.store(true, Ordering::SeqCst);
        for path in [paged, strict] {
            let (status, page) = send_proxy(&h, Method::GET, path, None).await;
            assert_eq!(status, Status::OK);
            assert_eq!(page["data"]["ses_pre_init"]["type"], "running");
        }
        fail.store(true, Ordering::SeqCst);
        let page = send_proxy(&h, Method::GET, paged, None).await;
        let full = send_proxy(&h, Method::GET, strict, None).await;
        assert_eq!(page.0, Status::OK);
        assert_eq!(page.1["incomplete"], true);
        assert_eq!(full.0, Status::BAD_GATEWAY);

        in_directory.store(false, Ordering::SeqCst);
        for path in [paged, strict] {
            let (status, page) = send_proxy(&h, Method::GET, path, None).await;
            assert_eq!(status, Status::OK);
            assert_eq!(page["data"], json!({}));
            assert!(page.get("incomplete").is_none());
        }
    }
}

#[tokio::test]
async fn owned_subfolder_permission_can_be_answered_and_session_interrupted() {
    let permission = |sid: &str| json!({"id":"per_1","sessionID":sid,"action":"edit","resources":["file.txt"]});
    let routes = Router::new()
        .route(
            "/api/config",
            get(|State(f): State<Arc<FakeNative>>| async move { Json(json!([{"type":"directory","path":f.root}])) }),
        )
        .route(
            "/api/session/{sid}/permission",
            get(move |Param(sid): Param<String>| async move { Json(json!({"data":[permission(&sid)]})) }),
        )
        .route(
            "/api/session/{sid}/permission/per_1",
            get(move |Param(sid): Param<String>| async move { Json(json!({"data":permission(&sid)})) }),
        )
        .route("/api/session/{sid}/permission/per_1/reply", post(|| async { Status::NO_CONTENT }))
        .route("/api/session/{sid}/interrupt", post(|| async { Status::NO_CONTENT }))
        .route("/api/session/{sid}/form", get(|| async { Json(json!({"data":[]})) }))
        .route(
            "/api/session/{sid}/form/form_1",
            get(|| async {
                Json(json!({"data":{"id":"form_1","sessionID":"ses_p95_sub","state":{"status":"pending"}}}))
            })
            .delete(|| async { Status::NO_CONTENT }),
        );
    let h = harness_with_routes("subfolder-controls", routes).await;
    for sid in ["ses_p95_owned", "ses_p95_sub"] {
        let base = format!("/api/session/{sid}");
        let request = Request::builder()
            .uri(format!("/workspaces/{}/instance{base}/permission", h.ws_id))
            .extension(Principal(CancellationToken::new()))
            .header("x-codenomad-permission-diff", "summary-v1")
            .body(Body::empty())
            .unwrap();
        let response = proxy::relay(State(h.app.clone()), request).await.unwrap();
        assert_eq!(response.status(), Status::OK);
        let summary: Value =
            serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(summary["data"][0]["sessionID"], sid);
        let detail = send_proxy(&h, Method::GET, &format!("{base}/permission/per_1"), None).await;
        assert_eq!(detail.0, Status::OK);
        assert_eq!(detail.1["data"]["id"], "per_1");
        let reply =
            send_proxy(&h, Method::POST, &format!("{base}/permission/per_1/reply"), Some(json!({"decision":"reject"})))
                .await;
        let stop = send_proxy(&h, Method::POST, &format!("{base}/interrupt"), Some(json!({"resume":true}))).await;
        let forms = send_proxy(&h, Method::GET, &format!("{base}/form"), None).await;
        let cancel = send_proxy(&h, Method::DELETE, &format!("{base}/form/form_1"), None).await;
        assert_eq!(cancel.0, if sid == "ses_p95_sub" { Status::NO_CONTENT } else { Status::NOT_FOUND });
        assert_eq!(
            (reply.0, stop.0, forms.0),
            (Status::NO_CONTENT, Status::NO_CONTENT, Status::OK),
            "{sid}: summary/detail=200; reply={reply:?}; interrupt={stop:?}; forms={forms:?}"
        );
    }
}

#[tokio::test]
async fn closing_btw_cancels_the_native_request_and_releases_placement() {
    let started = CancellationToken::new();
    let ended = CancellationToken::new();
    let routes = Router::new()
        .route(
            "/api/session/ses_aside",
            get(|State(f): State<Arc<FakeNative>>| async move {
                Json(json!({"data":{"id":"ses_aside","projectID":"project_p95","location":{"directory":f.root}}}))
            }),
        )
        .route(
            "/api/session/ses_aside/generate",
            post({
                let started = started.clone();
                let ended = ended.clone();
                move |Json(_): Json<Value>| async move {
                    let _finished = ended.drop_guard();
                    started.cancel();
                    std::future::pending::<Status>().await
                }
            }),
        );
    let h = harness_with_routes("cancel-btw", routes).await;
    let keys = [fence::session("ses_aside")];
    {
        let ask = send_proxy(&h, Method::POST, "/api/session/ses_aside/generate", Some(json!({"prompt":"Why?"})));
        tokio::select! {
            result = ask => panic!("generation finished before close: {result:?}"),
            result = timeout(Duration::from_secs(10), started.cancelled()) => result.unwrap(),
        }
        assert!(fence::try_block(&keys).is_none());
    }
    let disconnected = timeout(Duration::from_secs(2), ended.cancelled()).await.is_ok();
    let movable = fence::try_block(&keys).is_some();
    assert!(disconnected && movable, "after close: native_disconnected={disconnected}, session_movable={movable}");
}

async fn shell_inventory(h: &Harness) -> Value {
    let dir = percent_encoding::utf8_percent_encode(h.root.to_str().unwrap(), percent_encoding::NON_ALPHANUMERIC);
    let response = proxy::shells::workspace_inventory(
        State(h.app.clone()),
        Param(h.ws_id.to_string()),
        RawQuery(Some(format!("directory={dir}"))),
        Extension(Principal(CancellationToken::new())),
    )
    .await;
    assert_eq!(response.status(), Status::OK);
    serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 4096).await.unwrap()).unwrap()
}

#[tokio::test]
async fn background_shell_display_and_actions_agree_on_job_ownership() {
    let shell = |f: &FakeNative| {
        json!({"id":"sh_session_tmp","command":"build","cwd":f.foreign,
        "status":"running","time":{"started":12},"metadata":{}})
    };
    let routes = Router::new()
        .route(
            "/api/experimental/job",
            get(|| async {
                Json(json!({"data":[
                    {"kind":"shell","shellID":"sh_session_tmp","sessionID":"ses_p95_owned"},
                    {"kind":"shell","shellID":"sh_owned","sessionID":"ses_p95_foreign"}
                ]}))
            }),
        )
        .route(
            "/api/shell",
            get(move |State(f): State<Arc<FakeNative>>| async move {
                Json(json!({"location":{"directory":f.root},"data":[shell(&f),{"id":"sh_owned","cwd":f.root}]}))
            }),
        )
        .route(
            "/api/shell/sh_session_tmp",
            get(move |State(f): State<Arc<FakeNative>>| async move { Json(json!({"data":shell(&f)})) })
                .delete(fake_native),
        );
    let h = harness_with_routes("job-shell", routes).await;
    let dir = percent_encoding::utf8_percent_encode(h.root.to_str().unwrap(), percent_encoding::NON_ALPHANUMERIC);
    let inventory = shell_inventory(&h).await;
    assert_eq!(inventory["data"].as_array().unwrap().len(), 1);
    assert_eq!(inventory["data"][0]["id"], "sh_session_tmp");
    assert_eq!(inventory["data"][0]["metadata"]["sessionID"], "ses_p95_owned");
    for (id, read, delete) in
        [("sh_session_tmp", Status::OK, Status::NO_CONTENT), ("sh_owned", Status::FORBIDDEN, Status::FORBIDDEN)]
    {
        let query = format!("location%5Bdirectory%5D={dir}");
        let output = send_proxy(&h, Method::GET, &format!("/api/shell/{id}/output?{query}&cursor=0"), None).await;
        let stop = send_proxy(&h, Method::DELETE, &format!("/api/shell/{id}?{query}"), None).await;
        assert_eq!((output.0, stop.0), (read, delete), "{id}");
    }
}

#[tokio::test]
async fn exited_job_still_proves_the_final_output_owner() {
    let exited = Arc::new(AtomicBool::new(false));
    let moved = Arc::new(AtomicBool::new(false));
    let shell = {
        let exited = exited.clone();
        move |f: &FakeNative| {
            let status = if exited.load(Ordering::SeqCst) { "exited" } else { "running" };
            json!({"id":"sh_session_tmp","command":"build","cwd":f.foreign,"status":status,"time":{"started":12}})
        }
    };
    let routes = Router::new()
        .route(
            "/api/session/ses_p95_owned",
            get({
                let moved = moved.clone();
                move |State(f): State<Arc<FakeNative>>| async move {
                    let dir = if moved.load(Ordering::SeqCst) { &f.foreign } else { &f.root };
                    Json(json!({"data":{"id":"ses_p95_owned","projectID":"project_p95","location":{"directory":dir}}}))
                }
            }),
        )
        .route(
            "/api/experimental/job",
            get({
                let exited = exited.clone();
                move |Query(q): Query<HashMap<String, String>>| async move {
                    let done = exited.load(Ordering::SeqCst);
                    let jobs = if done && q.get("status").is_some_and(|s| s == "running") {
                        json!([])
                    } else {
                        json!([{"kind":"shell","shellID":"sh_session_tmp","sessionID":"ses_p95_owned"}])
                    };
                    Json(json!({"data":jobs}))
                }
            }),
        )
        .route(
            "/api/shell",
            get({
                let shell = shell.clone();
                move |State(f): State<Arc<FakeNative>>| async move {
                    Json(json!({"location":{"directory":f.root},"data":[shell(&f)]}))
                }
            }),
        )
        .route(
            "/api/shell/sh_session_tmp",
            get(move |State(f): State<Arc<FakeNative>>| async move { Json(json!({"data":shell(&f)})) }),
        );
    let h = harness_with_routes("job-shell-exit", routes).await;
    let dir = percent_encoding::utf8_percent_encode(h.root.to_str().unwrap(), percent_encoding::NON_ALPHANUMERIC);
    let path = format!("/api/shell/sh_session_tmp/output?location%5Bdirectory%5D={dir}&cursor=0");
    for done in [false, true] {
        exited.store(done, Ordering::SeqCst);
        let inventory = shell_inventory(&h).await;
        assert_eq!(inventory["data"].as_array().unwrap().is_empty(), done);
        let (status, output) = send_proxy(&h, Method::GET, &path, None).await;
        assert_eq!(status, Status::OK);
        assert_eq!(output["data"]["output"], "server ready\n");
    }
    moved.store(true, Ordering::SeqCst);
    assert_eq!(send_proxy(&h, Method::GET, &path, None).await.0, Status::FORBIDDEN);
}
