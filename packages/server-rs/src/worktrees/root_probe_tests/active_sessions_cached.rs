use super::Harness;
use crate::auth::Principal;
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::StatusCode as Status,
    response::IntoResponse,
    routing::any,
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

pub(super) async fn page(h: &Harness) -> Value {
    page_after(h, None).await
}

async fn page_after(h: &Harness, after: Option<&str>) -> Value {
    let response = tokio::time::timeout(Duration::from_millis(750), async {
        let query = after.map_or_else(String::new, |token| format!("&after={token}"));
        let mut req = Request::builder()
            .uri(format!("{}/api/session/active?paginated=1{query}", h.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(Principal(CancellationToken::new()));
        crate::opencode::proxy::relay(State(h.app.clone()), req).await.unwrap()
    })
    .await
    .expect("activity reads must not wait for background verification");
    assert_eq!(response.status(), Status::OK);
    serde_json::from_slice(&axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap()
}

#[tokio::test]
async fn active_pages_keep_verified_rows_with_a_slow_miss_and_revoke_placements_on_move() {
    let h = Harness::new("cached-activity", false, false).await;
    let started = Arc::new(Notify::new());
    let finish = Arc::new(Notify::new());
    let release_activity = Arc::new(Notify::new());
    let first_refresh = Arc::new(AtomicBool::new(true));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let endpoint = h.app.native.endpoint().unwrap();
    h.app.session_placement_stream(&endpoint, true);

    let directory = h.fixture.root.clone();
    let mut active = serde_json::Map::new();
    for i in 0..100 {
        let id = format!("ses_{i:03}");
        let event = json!({"type":"session.created","data":{"sessionID":id,"location":{"directory":directory}}});
        h.app.observe_session_location(&endpoint, &event);
        h.app.active_inventory.observe(&endpoint, &json!({"type":"session.execution.started","data":{"sessionID":id}}));
        active.insert(id, json!({"type":"running"}));
    }
    h.app
        .active_inventory
        .observe(&endpoint, &json!({"type":"session.execution.started","data":{"sessionID":"ses_slow"}}));
    active.insert("ses_slow".into(), json!({"type":"running"}));
    let router = Router::new().fallback(any({
        let (started, finish, release_activity) = (started.clone(), finish.clone(), release_activity.clone());
        move |req: Request<Body>| {
            let (active, started, finish, directory) =
                (active.clone(), started.clone(), finish.clone(), directory.clone());
            let (release_activity, first_refresh) = (release_activity.clone(), first_refresh.clone());
            async move {
                match req.uri().path() {
                    "/api/session/active" => {
                        if first_refresh.swap(false, Ordering::AcqRel) {
                            release_activity.notified().await;
                        }
                        Json(json!({"data":active})).into_response()
                    }
                    "/api/session/ses_slow" => {
                        started.notify_one();
                        finish.notified().await;
                        Json(json!({"data":{"id":"ses_slow","location":{"directory":directory}}})).into_response()
                    }
                    "/api/session" => Json(json!({"data":[],"cursor":{"next":null}})).into_response(),
                    path => panic!("unexpected native point lookup: {path}"),
                }
            }
        }
    }));
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    assert_eq!(page(&h).await["incomplete"], true);
    tokio::time::timeout(Duration::from_secs(3), started.notified()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let snapshot = page(&h).await;
            if snapshot["data"].as_object().unwrap().len() == 100 {
                assert_eq!(snapshot["incomplete"], true);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("verified sessions must be usable while the point lookup is blocked");

    for id in ["ses_000", "ses_slow"] {
        h.app.observe_session_location(
            &endpoint,
            &json!({
                "type":"session.moved",
                "location":{"directory":h.fixture.root},
                "data":{"sessionID":id,"location":{"directory":"/elsewhere","workspaceID":"ws_remote"}}
            }),
        );
    }
    finish.notify_one();
    release_activity.notify_one();
    let snapshot = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let snapshot = page(&h).await;
            if snapshot.get("incomplete").is_none() {
                break snapshot;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(snapshot["data"].as_object().unwrap().len(), 99);
    assert!(snapshot["data"].get("ses_000").is_none());
    assert!(snapshot["data"].get("ses_slow").is_none());
    assert_eq!(snapshot["incomplete"], Value::Null);

    let cursor = h.app.issue_active_cursor(h.ws.id, "ses_049".into(), h.app.session_placement_snapshot());
    h.app.observe_session_location(
        &endpoint,
        &json!({"type":"session.moved","data":{"sessionID":"ses_000","location":{"directory":h.fixture.root}}}),
    );
    let later = page_after(&h, Some(&cursor)).await;
    assert_eq!(later["data"].as_object().unwrap().len(), 50);
    assert_eq!(later["incomplete"], true, "an older prefix was invalidated despite a verified tail");

    h.app.observe_session_location(&endpoint, &json!({"type":"session.deleted","data":{"sessionID":"ses_001"}}));
    assert!(page(&h).await["data"].get("ses_001").is_none());
    h.app.session_placement_stream(&endpoint, false);
    let snapshot = page(&h).await;
    assert_eq!(snapshot["data"], json!({}));
    assert_eq!(snapshot["incomplete"], true);
    task.abort();
}

#[tokio::test]
async fn cached_checkout_is_revoked_when_its_git_marker_disappears() {
    let h = Harness::new("cached-checkout-revocation", true, true).await;
    let endpoint = h.app.native.endpoint().unwrap();
    h.app.session_placement_stream(&endpoint, true);
    let linked = h.linked.as_ref().unwrap();
    h.app.observe_session_location(
        &endpoint,
        &json!({
            "type":"session.created","data":{"sessionID":"ses_linked","location":{"directory":linked}}
        }),
    );

    tokio::time::timeout(Duration::from_secs(15), async {
        while page(&h).await["data"].get("ses_linked").is_none() {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("linked checkout proof did not settle");
    std::fs::remove_file(linked.join(".git")).unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while page(&h).await["data"].get("ses_linked").is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("watcher did not revoke the cached checkout proof");
}
