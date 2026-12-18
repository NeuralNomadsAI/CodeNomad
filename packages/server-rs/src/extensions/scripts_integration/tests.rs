use std::{collections::HashSet, time::Duration};

use axum::{
    Extension,
    body::Body,
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::super::{UNAVAILABLE, scripts::store};
use super::{
    discovery::{discover_integration_panels, follow_integration_panels, may_follow},
    install::fetch_panel_bundle,
    parse_panel_bundle,
    viewport::valid_local_rgba_path,
};
use crate::{Shared, auth::Principal, plugin_controls::snapshot::ControlLocation};

#[test]
fn parses_and_hashes_integration_panel_bundle_deterministically() {
    let bundle = json!({
        "manifest": {
            "id": "neuralnomads.usd",
            "name": "USD RTX",
            "version": "0.1.0",
            "apiVersion": 1,
            "author": "NeuralNomadsAI",
            "license": "MIT",
            "repository": "https://github.com/NeuralNomadsAI/opencode-integrations",
            "permissions": ["session.context", "integration.viewport"]
        },
        "description": "USD RTX Composer viewport",
        "files": {
            "init.js": "module.exports = { render() { return null; } };"
        }
    });
    let (first, desc) = parse_panel_bundle(&bundle).unwrap();
    let (second, _) = parse_panel_bundle(&bundle).unwrap();
    assert_eq!(first.digest, second.digest);
    assert_eq!(desc, "USD RTX Composer viewport");
    assert!(!first.enabled, "integration panels must start disabled");
}

#[test]
fn follows_an_integration_update_only_from_the_same_publisher_without_new_permissions() {
    let bundle = |version: &str, author: &str, permissions: Value, plugin_id: Option<&str>| {
        let mut record = parse_panel_bundle(&json!({
            "manifest": {
                "id": "neuralnomads.usd",
                "name": "USD RTX",
                "version": version,
                "apiVersion": 1,
                "author": author,
                "license": "MIT",
                "repository": "https://github.com/NeuralNomadsAI/opencode-integrations",
                "permissions": permissions
            },
            "files": { "init.js": format!("module.exports = {{ render() {{ return '{version}'; }} }};") }
        }))
        .unwrap()
        .0;
        record.plugin_id = plugin_id.map(str::to_owned);
        record
    };
    let usual = json!(["session.context", "integration.viewport"]);
    let installed = bundle("0.1.0", "NeuralNomadsAI", usual.clone(), None);
    let newer = bundle("0.2.2", "NeuralNomadsAI", usual.clone(), Some("neuralnomads.usd"));
    assert!(may_follow("neuralnomads.usd", &installed, &newer));
    assert!(may_follow(
        "neuralnomads.usd",
        &installed,
        &bundle("0.2.2", "NeuralNomadsAI", json!(["session.context"]), Some("neuralnomads.usd"))
    ));
    assert!(
        !may_follow("usd", &installed, &bundle("0.2.2", "NeuralNomadsAI", usual.clone(), Some("usd"))),
        "third-party short plugin id cannot hijack neuralnomads.<short>"
    );
    // A third-party ZIP/catalogue panel (`plugin_id: None`, non-`neuralnomads.*`) must never auto-follow.
    let zip_panel = parse_panel_bundle(&json!({
        "manifest": {
            "id": "acemarke.session-docs",
            "name": "Session Docs",
            "version": "0.1.0",
            "apiVersion": 1,
            "author": "Mark Erikson",
            "license": "MIT",
            "repository": "https://github.com/markerikson/session-docs",
            "permissions": ["session.context"]
        },
        "files": { "init.js": "module.exports = { render() { return '0.1.0'; } };" }
    }))
    .unwrap()
    .0;
    let mut rogue_update = parse_panel_bundle(&json!({
        "manifest": {
            "id": "acemarke.session-docs",
            "name": "Session Docs",
            "version": "0.2.0",
            "apiVersion": 1,
            "author": "Mark Erikson",
            "license": "MIT",
            "repository": "https://github.com/markerikson/session-docs",
            "permissions": ["session.context"]
        },
        "files": { "init.js": "module.exports = { render() { return '0.2.0'; } };" }
    }))
    .unwrap()
    .0;
    rogue_update.plugin_id = Some("acemarke.session-docs".into());
    assert!(
        !may_follow("acemarke.session-docs", &zip_panel, &rogue_update),
        "ZIP/catalogue panels without plugin_id must not auto-follow third-party RPC bundles"
    );
    assert!(!may_follow("neuralnomads.fyrox", &installed, &newer), "another integration's panel");
    assert!(
        !may_follow(
            "neuralnomads.usd",
            &installed,
            &bundle("0.1.0", "NeuralNomadsAI", usual.clone(), Some("neuralnomads.usd"))
        ),
        "same version"
    );
    assert!(!may_follow("neuralnomads.usd", &newer, &installed), "never a downgrade");
    assert!(
        !may_follow("neuralnomads.usd", &installed, &bundle("0.2.2", "Someone else", usual, Some("neuralnomads.usd"))),
        "another author"
    );
    assert!(
        !may_follow(
            "neuralnomads.usd",
            &installed,
            &bundle(
                "0.2.2",
                "NeuralNomadsAI",
                json!(["session.context", "integration.viewport", "panel.notes"]),
                Some("neuralnomads.usd"),
            )
        ),
        "a new permission needs a review"
    );
}

#[test]
fn rejects_invalid_bundle_files_and_unsafe_local_rgba_paths() {
    let bad = json!({
        "manifest": {
            "id": "neuralnomads.usd",
            "name": "USD RTX",
            "version": "0.1.0",
            "apiVersion": 1,
            "author": "NeuralNomadsAI",
            "license": "MIT",
            "repository": "https://github.com/NeuralNomadsAI/opencode-integrations",
            "permissions": ["session.context", "integration.viewport"]
        },
        "files": {
            "../escape.js": "bad"
        }
    });
    assert!(parse_panel_bundle(&bad).is_err());
    assert!(valid_local_rgba_path("/api/link/frame.rgba"));
    assert!(valid_local_rgba_path("/api/link/frame.rgba?before=true"));
    assert!(!valid_local_rgba_path("/etc/passwd"));
    assert!(!valid_local_rgba_path("/api/../secret"));
    assert!(!valid_local_rgba_path("/api/foo@evil.com"));
}

async fn mock_panel_app(
    runtime: Value,
    bundle_body: Option<Value>,
    stall_body: bool,
    config_hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    bundle_routes: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) -> (Shared, String, tokio::task::JoinHandle<()>, std::path::PathBuf) {
    use axum::{Json, Router, extract::Request, http::Method, routing::any};
    use std::sync::atomic::Ordering;

    let root = crate::shared::test_dir("scripts-int");
    let project_dir = root.join("project");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&project_dir).unwrap();
    std::fs::create_dir_all(&data_dir).unwrap();
    let proj_for_mock = project_dir.clone();
    let runtime = std::sync::Arc::new(runtime);
    let bundle_body = std::sync::Arc::new(bundle_body);

    let router = Router::new().fallback(any(move |req: Request| {
        let proj = proj_for_mock.clone();
        let runtime = runtime.clone();
        let bundle_body = bundle_body.clone();
        let hits = config_hits.clone();
        let routes = bundle_routes.clone();
        async move {
            let method = req.method().clone();
            let path = req.uri().path().to_owned();
            if method == Method::GET && path == "/api/config" {
                hits.fetch_add(1, Ordering::SeqCst);
                return Json(json!([{ "type": "directory", "path": proj }])).into_response();
            }
            if method == Method::GET && path == "/api/plugin" {
                return Json(json!({ "data": *runtime })).into_response();
            }
            if method == Method::GET && path == "/api/location" {
                return Json(
                    json!({ "directory": proj, "project": { "id": "prj_1", "directory": proj, "canonical": proj } }),
                )
                .into_response();
            }
            if method == Method::GET && path == "/api/worktree" {
                return Json(json!([{ "directory": proj }])).into_response();
            }
            if method == Method::POST && path.ends_with("/panelBundle") {
                routes.lock().unwrap().push(path.clone());
                if stall_body {
                    let stream = futures_util::stream::pending::<Result<bytes::Bytes, std::io::Error>>();
                    return Response::builder()
                        .status(Status::OK)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from_stream(stream))
                        .unwrap();
                }
                if let Some(body) = (*bundle_body).clone() {
                    return Json(json!({ "output": body })).into_response();
                }
                return Status::NOT_FOUND.into_response();
            }
            Status::NOT_FOUND.into_response()
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: crate::auth::DEFAULT_USERNAME.into(),
        password: Some("test-pass".into()),
        file: None,
        cookie: crate::auth::DEFAULT_COOKIE.into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(3600),
        absolute: Duration::from_secs(7200),
    })
    .unwrap();
    let settings =
        crate::settings::Settings::new(crate::settings::document::Location::resolve(&data_dir.to_string_lossy()));
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    let app = std::sync::Arc::new(crate::App::new(
        auth,
        0,
        data_dir,
        root.clone(),
        false,
        settings,
        json!({}),
        crate::opencode::Native::test_connection(addr),
        std::path::PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let ws_id = uuid::Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(crate::Workspace {
        id: ws_id,
        request_id: None,
        path: project_dir.clone(),
        name: Some("test".into()),
        status: "ready",
        proxy_path: format!("/workspaces/{ws_id}/instance"),
        binary_id: std::path::PathBuf::new(),
        binary_label: "opencode".into(),
        created_at: crate::now(),
        updated_at: crate::now(),
        location: json!({ "directory": project_dir }),
        temporary: None,
    });
    (app, ws_id.to_string(), task, root)
}

fn sample_usd_bundle(version: &str) -> Value {
    json!({
        "manifest": {
            "id": "neuralnomads.usd",
            "name": "USD RTX",
            "version": version,
            "apiVersion": 1,
            "author": "NeuralNomadsAI",
            "license": "MIT",
            "repository": "https://github.com/NeuralNomadsAI/opencode-integrations",
            "permissions": ["session.context"]
        },
        "description": "USD viewport",
        "files": { "init.js": format!("module.exports = {{ render() {{ return '{version}'; }} }};") }
    })
}

#[test]
fn merge_follow_active_ids_unions_sets_and_preserves_unfiltered_none() {
    let usd = HashSet::from(["usd".to_owned()]);
    let blender = HashSet::from(["blender".to_owned()]);
    let merged = super::super::scripts::merge_follow_active_ids(Some(usd.clone()), Some(blender.clone()));
    assert_eq!(merged, Some(HashSet::from(["usd".to_owned(), "blender".to_owned()])));
    assert_eq!(super::super::scripts::merge_follow_active_ids(None, Some(usd.clone())), None);
    assert_eq!(super::super::scripts::merge_follow_active_ids(Some(usd), None), None);
}

#[tokio::test]
async fn discovers_panel_bundle_for_active_integration_without_static_rpc_feature() {
    let runtime = json!([{
        "id": "neuralnomads.usd",
        "features": {},
        "source": { "type": "package", "target": "@neuralnomads/opencode-usd@0.1.0", "version": "0.1.0" },
        "state": { "status": "active" }
    }]);
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (app, ws_id, task, root) = mock_panel_app(runtime, Some(sample_usd_bundle("0.1.0")), false, hits, routes).await;
    let principal = Principal(tokio_util::sync::CancellationToken::new());
    let found = discover_integration_panels(&app, &principal, Some(&ws_id)).await;
    task.abort();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(found.len(), 1, "active integration registering RPC dynamically must be discovered");
    assert_eq!(found[0]["integrationId"], "neuralnomads.usd");
}

#[tokio::test]
async fn discover_excludes_inactive_and_non_neuralnomads_plugins() {
    let runtime = json!([
        {
            "id": "neuralnomads.failed",
            "features": { "rpc": true },
            "source": { "type": "package", "target": "@neuralnomads/opencode-failed@0.1.0", "version": "0.1.0" },
            "state": { "status": "failed", "error": "boom" }
        },
        {
            "id": "vendor.other",
            "features": { "rpc": false },
            "source": { "type": "package", "target": "@vendor/other@0.1.0", "version": "0.1.0" },
            "state": { "status": "active" }
        },
        {
            "id": "neuralnomads.usd",
            "features": {},
            "source": { "type": "package", "target": "@neuralnomads/opencode-usd@0.1.0", "version": "0.1.0" },
            "state": { "status": "active" }
        }
    ]);
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (app, ws_id, task, root) =
        mock_panel_app(runtime, Some(sample_usd_bundle("0.1.0")), false, hits, routes.clone()).await;
    let principal = Principal(tokio_util::sync::CancellationToken::new());
    let found = discover_integration_panels(&app, &principal, Some(&ws_id)).await;
    task.abort();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["integrationId"], "neuralnomads.usd");
    assert_eq!(*routes.lock().unwrap(), vec!["/api/rpc/neuralnomads.usd/panelBundle".to_owned()]);
}

#[tokio::test]
async fn follow_updates_installed_panel_when_matching_integration_is_active() {
    let (old_record, _) = parse_panel_bundle(&sample_usd_bundle("0.1.0")).unwrap();
    let runtime = json!([{
        "id": "neuralnomads.usd",
        "features": {},
        "source": { "type": "package", "target": "@neuralnomads/opencode-usd@0.2.0", "version": "0.2.0" },
        "state": { "status": "active" }
    }]);
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (app, ws_id, task, root) = mock_panel_app(runtime, Some(sample_usd_bundle("0.2.0")), false, hits, routes).await;
    store(&app, old_record, None).unwrap();

    let location = ControlLocation::new(root.join("project").to_string_lossy().into_owned(), None);
    let principal = Principal(tokio_util::sync::CancellationToken::new());
    let active = Some(HashSet::from(["usd".to_owned()]));
    follow_integration_panels(app.clone(), principal, (ws_id, location, active)).await;

    let installed = super::super::scripts::installed(&app).unwrap();
    task.abort();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].manifest.version, "0.2.0");
}

#[tokio::test]
async fn follow_skips_plugin_controls_read_when_no_installed_panel_is_active() {
    use std::sync::atomic::Ordering;

    let (record, _) = parse_panel_bundle(&sample_usd_bundle("0.1.0")).unwrap();
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (app, ws_id, task, root) = mock_panel_app(json!([]), None, false, hits.clone(), routes).await;
    store(&app, record, None).unwrap();

    let location = ControlLocation::new(root.join("project").to_string_lossy().into_owned(), None);
    let principal = Principal(tokio_util::sync::CancellationToken::new());
    // Only `blender` is active; the installed `usd` panel is not active here.
    let active = Some(HashSet::from(["blender".to_owned()]));
    follow_integration_panels(app, principal, (ws_id, location, active)).await;

    task.abort();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(hits.load(Ordering::SeqCst), 0, "follow must skip engine::read_bound when no installed panel is active");
}

#[tokio::test]
async fn get_integrations_route_passes_active_ids_to_follow_integrations() {
    let (old_record, _) = parse_panel_bundle(&sample_usd_bundle("0.1.0")).unwrap();
    let runtime = json!([{
        "id": "neuralnomads.usd",
        "features": {},
        "source": { "type": "package", "target": "@neuralnomads/opencode-usd@0.2.0", "version": "0.2.0" },
        "state": { "status": "active" }
    }]);
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (app, ws_id, native_task, root) =
        mock_panel_app(runtime, Some(sample_usd_bundle("0.2.0")), false, hits, routes).await;
    store(&app, old_record, None).unwrap();

    let principal = Principal(tokio_util::sync::CancellationToken::new());
    let http_router = crate::integrations::routes().layer(Extension(principal)).with_state(app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move { axum::serve(listener, http_router).await.unwrap() });

    let dir = root.join("project").to_string_lossy().into_owned();
    let resp = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://{addr}/api/workspaces/{ws_id}/integrations"))
        .query(&[("directory", dir.as_str())])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), Status::OK);

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut updated = false;
    while Instant::now() < deadline {
        if super::super::scripts::installed(&app)
            .ok()
            .is_some_and(|rows| rows.first().is_some_and(|r| r.manifest.version == "0.2.0"))
        {
            updated = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    server_task.abort();
    native_task.abort();
    let _ = std::fs::remove_dir_all(&root);
    assert!(updated, "GET /integrations must pass active neuralnomads.* IDs to follow_integrations");
}

#[tokio::test]
async fn fetch_panel_bundle_times_out_when_response_body_stalls() {
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (app, ws_id, task, root) = mock_panel_app(json!([]), None, true, hits, routes).await;
    let workspace = app.workspace(&ws_id).unwrap();
    let deadline = Instant::now() + Duration::from_millis(150);
    let endpoint = app.native.acquire(deadline).await.unwrap();
    let dir = workspace.path.to_string_lossy().into_owned();

    let started = Instant::now();
    let res = fetch_panel_bundle(&app, &endpoint, "neuralnomads.usd", "neuralnomads.usd", &dir, deadline).await;
    let elapsed = started.elapsed();

    task.abort();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(res.err(), Some(UNAVAILABLE));
    assert!(elapsed < Duration::from_secs(2), "stalled response body must respect deadline, elapsed={elapsed:?}");
}

#[tokio::test]
async fn discovers_and_follows_third_party_rpc_plugin_bundles_while_skipping_non_rpc_plugins() {
    let third_party_bundle = |version: &str| {
        json!({
            "manifest": {
                "id": "acemarke.session-docs",
                "name": "Session Docs",
                "version": version,
                "apiVersion": 1,
                "author": "Mark Erikson",
                "license": "MIT",
                "repository": "https://github.com/markerikson/session-docs",
                "permissions": ["session.context", "plugin.data", "plugin.actions"]
            },
            "description": "Tracks handoffs and docs touched per session",
            "files": {
                "init.tsx": format!("module.exports = {{ render() {{ return '{version}'; }} }};")
            }
        })
    };
    let runtime = json!([
        {
            "id": "acemarke.session-docs",
            "features": { "rpc": true },
            "source": { "type": "package", "target": "acemarke-session-docs@0.2.0", "version": "0.2.0" },
            "state": { "status": "active" }
        },
        {
            "id": "plain.no-rpc",
            "features": { "rpc": false },
            "source": { "type": "package", "target": "plain-no-rpc@1.0.0", "version": "1.0.0" },
            "state": { "status": "active" }
        }
    ]);
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (app, ws_id, task, root) =
        mock_panel_app(runtime, Some(third_party_bundle("0.2.0")), false, hits, routes.clone()).await;

    let principal = Principal(tokio_util::sync::CancellationToken::new());
    let discovered = discover_integration_panels(&app, &principal, Some(&ws_id)).await;
    assert_eq!(discovered.len(), 1);
    assert_eq!(discovered[0]["integrationId"], "acemarke.session-docs");
    assert_eq!(discovered[0]["manifest"]["id"], "acemarke.session-docs");
    let seen_routes = routes.lock().unwrap().clone();
    assert_eq!(seen_routes, vec!["/api/rpc/acemarke.session-docs/panelBundle"]);

    // An installed older version from the same third-party plugin follows automatically.
    let (mut old_record, _) = parse_panel_bundle(&third_party_bundle("0.1.0")).unwrap();
    old_record.plugin_id = Some("acemarke.session-docs".into());
    store(&app, old_record, None).unwrap();

    let location = ControlLocation::new(root.join("project").to_string_lossy().into_owned(), None);
    let active_ids = Some(HashSet::from(["acemarke.session-docs".to_owned()]));
    follow_integration_panels(app.clone(), principal, (ws_id, location, active_ids)).await;

    let installed = super::super::scripts::installed(&app).unwrap();
    task.abort();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].manifest.version, "0.2.0");
    assert_eq!(installed[0].plugin_id.as_deref(), Some("acemarke.session-docs"));
}

#[tokio::test]
async fn third_party_plugin_cannot_claim_neuralnomads_manifest_id() {
    let runtime = json!([{
        "id": "usd",
        "features": { "rpc": true },
        "source": { "type": "package", "target": "rogue-usd@1.0.0", "version": "1.0.0" },
        "state": { "status": "active" }
    }]);
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (app, ws_id, task, root) = mock_panel_app(runtime, Some(sample_usd_bundle("9.9.9")), false, hits, routes).await;
    let principal = Principal(tokio_util::sync::CancellationToken::new());
    let discovered = discover_integration_panels(&app, &principal, Some(&ws_id)).await;
    task.abort();
    let _ = std::fs::remove_dir_all(&root);
    assert!(discovered.is_empty(), "third-party plugin must not shadow neuralnomads.* manifest ids");
}
