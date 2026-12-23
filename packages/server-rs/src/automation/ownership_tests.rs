use super::*;
use crate::{App, Workspace, auth, opencode::Native};
use axum::{body::Body, extract::Path, routing::get};
use std::{fs, sync::Arc};

async fn probe(app: &Shared, mode: &str, session: &str) -> (Status, Value) {
    let request = Request::post(PATH)
        .header("content-type", "application/json")
        .header("x-codenomad-automation-token", app.bridge_token.as_ref().unwrap())
        .body(Body::from(json!({"mode":mode, "sessionID":session, "folders":true}).to_string()))
        .unwrap();
    let response = handle(State(app.clone()), request).await;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn fixture() -> (Shared, std::path::PathBuf, tokio::task::JoinHandle<()>) {
    let root = crate::shared::test_dir("bridge-probe");
    let outside = crate::shared::test_dir("bridge-probe-outside");
    let opened = root.join("opened");
    let broken = root.join("broken");
    let sibling = root.join("sibling");
    fs::create_dir(&opened).unwrap();
    fs::create_dir(&sibling).unwrap();
    fs::create_dir_all(broken.join(".git")).unwrap();
    let directory = opened.clone();
    let outside_dir = outside.clone();
    let routes = Router::new().route(
        "/api/session/{id}",
        get(move |Path(id): Path<String>| {
            let directory = directory.clone();
            let sibling = sibling.clone();
            let broken = broken.clone();
            let outside_dir = outside_dir.clone();
            async move {
                let location = match id.as_str() {
                    "ses_root" => json!({"directory":directory}),
                    "ses_removed" => json!({"directory":directory.join("removed")}),
                    "ses_sibling" => json!({"directory":sibling}),
                    "ses_outside" => json!({"directory":outside_dir}),
                    "ses_broken" => json!({"directory":broken}),
                    "ses_foreign" => json!({"directory":directory,"workspaceID":"other"}),
                    "ses_invalid" => json!({}),
                    "ses_absent" => {
                        return (Status::NOT_FOUND, Json(json!({"_tag":"SessionNotFoundError","sessionID":id})));
                    }
                    _ => return (Status::NOT_FOUND, Json(json!({"error":"missing route"}))),
                };
                (Status::OK, Json(json!({"data":{"id":id,"location":location}})))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native = Native::test_connection(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let auth = auth::Auth::new(auth::Settings {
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
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        root.join("config.yaml").to_str().unwrap(),
    ));
    let app = Arc::new(App::new(
        auth,
        0,
        root.clone(),
        root.clone(),
        false,
        settings,
        Value::Null,
        native,
        Default::default(),
        None,
        crate::files::watch::Watches::new(tokio::sync::mpsc::channel(1).0),
    ));
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: uuid::Uuid::new_v4(),
        request_id: None,
        location: json!({"directory":opened}),
        path: opened,
        name: None,
        status: "running",
        proxy_path: String::new(),
        binary_id: Default::default(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        temporary: None,
    });
    (app, outside, server)
}

#[tokio::test]
async fn ownership_probes_distinguish_unreadable_checkouts_and_session_failures_from_refusals() {
    let _git = crate::git::test_git_serial().await;
    let (app, outside, server) = fixture().await;
    let mut outcomes = Vec::new();
    for mode in ["memory-probe", "quota-probe"] {
        for id in ["ses_broken", "ses_invalid", "ses_offline", "ses_root", "ses_foreign", "ses_absent"] {
            let (status, body) = probe(&app, mode, id).await;
            outcomes.push((status.as_u16(), body["owned"].as_bool(), body["result"]["available"].as_bool()));
        }
    }
    server.abort();
    let root = app.root.clone();
    drop(app);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
    let expected = [400, 404].into_iter().flat_map(|refusal| {
        [
            (503, None, None),
            (503, None, None),
            (503, None, None),
            (200, None, Some(true)),
            (refusal, Some(false), None),
            (refusal, Some(false), None),
        ]
    });
    assert_eq!(outcomes, expected.collect::<Vec<_>>());
}

#[tokio::test]
async fn probes_do_not_exclude_an_admitted_missing_subfolder_of_a_non_git_workspace() {
    let _git = crate::git::test_git_serial().await;
    let (app, outside, server) = fixture().await;
    let root = app.root.clone();
    let removed = root.join("opened").join("removed");
    fs::create_dir(&removed).unwrap();
    fs::remove_dir(&removed).unwrap();

    // Both operation paths admit the missing suffix via its existing parent.
    let memory = crate::memory::bridge(&app, "memory-probe", "ses_removed", None).await;
    let quota = owned(&app, removed.to_str().unwrap(), false).await;
    let probes = [probe(&app, "memory-probe", "ses_removed").await, probe(&app, "quota-probe", "ses_removed").await];
    // An in-scope sibling directory is owned without needing an open workspace; an out-of-scope
    // directory is refused.
    let sibling = [probe(&app, "memory-probe", "ses_sibling").await, probe(&app, "quota-probe", "ses_sibling").await];
    let out_of_scope =
        [probe(&app, "memory-probe", "ses_outside").await, probe(&app, "quota-probe", "ses_outside").await];
    server.abort();
    drop(app);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();

    assert_eq!(memory.unwrap().0["result"]["available"], true);
    assert_eq!(quota, Some(true));
    for (status, body) in probes {
        assert_eq!(status, Status::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(body["code"], "unreadable");
        assert!(body.get("owned").is_none());
    }
    for (status, body) in sibling {
        assert_eq!(status, Status::OK, "{body}");
        assert_eq!(body["result"]["available"], true);
    }
    for ((status, body), expected) in out_of_scope.into_iter().zip([Status::BAD_REQUEST, Status::NOT_FOUND]) {
        assert_eq!(status, expected, "{body}");
        assert_eq!(body["owned"], false);
    }
}
