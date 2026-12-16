use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    extract::State,
    http::{StatusCode as Status, header},
    middleware,
    routing::get,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{Harness, encode_q};
use crate::{auth, meta};

#[tokio::test]
async fn remote_control_local_auth_and_meta_capabilities_cover_plugin_controls() {
    let h = Harness::new(true).await;
    fs::write(&h.global_file, "{}").unwrap();
    let project = h.project_str();

    // 1. Local unauthenticated GET -> 401.
    let unauth =
        h.client.get(format!("{}?directory={}", h.url("/plugin-controls"), encode_q(&project))).send().await.unwrap();
    assert_eq!(unauth.status(), Status::UNAUTHORIZED);

    // 2. Pair a browser device over direct HTTPS and exercise `auth::remote::admit`.
    let origin = "https://192.168.1.30:4443";
    let host = "192.168.1.30:4443";
    let issued =
        auth::devices::issue(State(h.app.clone()), axum::body::Bytes::from(format!(r#"{{"origin":"{origin}"}}"#)))
            .await;
    assert_eq!(issued.status(), Status::OK);
    let body_bytes = axum::body::to_bytes(issued.into_body(), 16 * 1024).await.unwrap();
    let link = serde_json::from_slice::<Value>(&body_bytes).unwrap();
    let code = link["url"].as_str().unwrap().strip_prefix(&format!("{origin}/remote-pair#")).unwrap().to_owned();

    let channel = auth::tls::Channel {
        origin: origin.to_owned(),
        origins: Arc::from(vec![origin.to_owned()]),
        ingress: false,
        socket: CancellationToken::new(),
        principal: Arc::new(Mutex::new(None)),
    };
    let remote_router = super::super::routes()
        .merge(auth::remote_routes())
        .layer(middleware::from_fn_with_state((h.app.clone(), None), auth::remote::admit))
        .layer(Extension(channel))
        .with_state(h.app.clone());
    let remote_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote_base = format!("http://{}", remote_listener.local_addr().unwrap());
    let remote_task = tokio::spawn(async move {
        axum::serve(remote_listener, remote_router).await.unwrap();
    });

    let paired = h
        .client
        .post(format!("{remote_base}/api/remote-control/pair"))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .json(&json!({ "code": code }))
        .send()
        .await
        .unwrap();
    assert_eq!(paired.status(), Status::OK);
    let cookie = paired.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();
    let remote_url = |suffix: &str| format!("{remote_base}/api/workspaces/{}{suffix}", h.workspace_id);

    let get_ok = h
        .client
        .get(format!("{}?directory={}", remote_url("/plugin-controls"), encode_q(&project)))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(get_ok.status(), Status::OK);

    // Cross-origin CSRF on PATCH without Origin refused with 403.
    let csrf_patch = h
        .client
        .patch(remote_url("/plugin-controls"))
        .header(header::HOST, host)
        .header(header::COOKIE, &cookie)
        .json(&json!({ "location": { "directory": project }, "pluginId": "x", "scope": "global", "enabled": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(csrf_patch.status(), Status::FORBIDDEN);

    let post_ok = h
        .client
        .post(remote_url("/plugin-sources"))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .json(&json!({ "location": { "directory": project }, "scope": "global", "spec": "remote-pkg@1.0.0" }))
        .send()
        .await
        .unwrap();
    assert_eq!(post_ok.status(), Status::OK);

    // Unsupported methods on Remote Control catalog return 404.
    let get_sources = h
        .client
        .get(remote_url("/plugin-sources"))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(get_sources.status(), Status::NOT_FOUND);
    let put_controls = h
        .client
        .put(remote_url("/plugin-controls"))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(put_controls.status(), Status::NOT_FOUND);
    remote_task.abort();

    // 3. `/api/meta` advertises `"plugin-controls"`.
    let doc = meta::document(Some(Uuid::new_v4()), 9898, Path::new("."), None, json!({}), false).unwrap();
    let caps = doc["capabilities"].as_array().unwrap();
    assert!(caps.iter().any(|c| c == "plugin-controls"), "missing plugin-controls capability: {caps:?}");
}

#[tokio::test]
async fn integration_catalog_rules_lone_surrogate_and_malformed_raw_doc_match_fastify() {
    let h = Harness::new(false).await;
    fs::write(&h.global_file, "{}\n").unwrap();
    let project = h.project_str();

    // 1. Lone surrogate `\uD800` in `spec` reaches business validation (`422 invalid-spec`), not `400`.
    let surrogate = h
        .client
        .post(h.url("/plugin-sources"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(format!(
            r#"{{"location":{{"directory":{}}},"scope":"global","spec":"\uD800"}}"#,
            serde_json::to_string(&project).unwrap()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(surrogate.status(), Status::UNPROCESSABLE_ENTITY);
    assert_ne!(surrogate.headers().get(header::CONNECTION).and_then(|v| v.to_str().ok()), Some("close"));
    assert_eq!(
        surrogate.json::<Value>().await.unwrap(),
        json!({ "error": "Plugin source update refused", "code": "invalid-spec" })
    );

    // Broken JSON containing `\uD800` still fails parsing with `400` + `Connection: close`.
    let bad_json = h
        .client
        .post(h.url("/plugin-sources"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(r#"{"spec":"\uD800""#)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_json.status(), Status::BAD_REQUEST);
    assert_eq!(bad_json.headers().get(header::CONNECTION).and_then(|v| v.to_str().ok()), Some("close"));

    // Lone surrogate in PATCH `pluginId` (`id\uD800`) must NEVER substitute to `id\u{FFFD}` and touch another plugin.
    h.mock.lock().unwrap().runtime = vec![json!({
        "id": "id\u{FFFD}",
        "source": { "type": "package", "target": "replacement-pkg@1.0.0" },
        "state": { "status": "active" }
    })];
    let surrogate_patch = h
        .client
        .patch(h.url("/plugin-controls"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(format!(
            r#"{{"location":{{"directory":{}}},"pluginId":"id\uD800","scope":"global","enabled":false}}"#,
            serde_json::to_string(&project).unwrap()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(surrogate_patch.status(), Status::FORBIDDEN);
    assert_eq!(fs::read_to_string(&h.global_file).unwrap(), "{}\n");

    // Duplicate key where a later UTF-8 value shadows an earlier lone surrogate takes the normal path.
    let shadowed_patch = h
        .client
        .patch(h.url("/plugin-controls"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(format!(
            r#"{{"location":{{"directory":{}}},"pluginId":"\uD800","pluginId":"id\uFFFD","scope":"global","enabled":false}}"#,
            serde_json::to_string(&project).unwrap()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(shadowed_patch.status(), Status::OK);
    fs::write(&h.global_file, "{}\n").unwrap();

    // DELETE with unrepresentable `target` on a foreign directory still checks ownership first (`403`, not `409`).
    let foreign_dir = h.app.root.join("foreign-dir");
    fs::create_dir_all(&foreign_dir).unwrap();
    let foreign_del = h
        .client
        .delete(h.url("/plugin-sources"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(format!(
            r#"{{"location":{{"directory":{}}},"scope":"global","target":"\uD800","entryIndex":0,"expectedRevision":"{}"}}"#,
            serde_json::to_string(foreign_dir.to_str().unwrap()).unwrap(),
            "a".repeat(64)
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(foreign_del.status(), Status::FORBIDDEN);

    // Lone surrogate in `workspaceID` still checks daemon availability (`503`) before ownership (`403`),
    // including for a `pluginId` containing an internal space.
    h.app.inner.lock().unwrap().workspaces[0].status = "starting";
    let unavail_patch = h
        .client
        .patch(h.url("/plugin-controls"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(format!(
            r#"{{"location":{{"directory":{},"workspaceID":"\uD800"}},"pluginId":"acme plugin","scope":"global","enabled":false}}"#,
            serde_json::to_string(&project).unwrap()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(unavail_patch.status(), Status::SERVICE_UNAVAILABLE);
    let unavail_del = h
        .client
        .delete(h.url("/plugin-sources"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(format!(
            r#"{{"location":{{"directory":{},"workspaceID":"\uD800"}},"scope":"global","target":"acme@1.0.0","entryIndex":0,"expectedRevision":"{}"}}"#,
            serde_json::to_string(&project).unwrap(),
            "a".repeat(64)
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(unavail_del.status(), Status::SERVICE_UNAVAILABLE);
    let unavail_post = h
        .client
        .post(h.url("/plugin-sources"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(format!(
            r#"{{"location":{{"directory":{},"workspaceID":"\uD800"}},"scope":"global","spec":"acme@1.0.0"}}"#,
            serde_json::to_string(&project).unwrap()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(unavail_post.status(), Status::SERVICE_UNAVAILABLE);
    h.app.inner.lock().unwrap().workspaces[0].status = "ready";
    let ready_ws_patch = h
        .client
        .patch(h.url("/plugin-controls"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(format!(
            r#"{{"location":{{"directory":{},"workspaceID":"\uD800"}},"pluginId":"acme plugin","scope":"global","enabled":false}}"#,
            serde_json::to_string(&project).unwrap()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(ready_ws_patch.status(), Status::FORBIDDEN);
    let ready_ws_del = h
        .client
        .delete(h.url("/plugin-sources"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(format!(
            r#"{{"location":{{"directory":{},"workspaceID":"\uD800"}},"scope":"global","target":"acme@1.0.0","entryIndex":0,"expectedRevision":"{}"}}"#,
            serde_json::to_string(&project).unwrap(),
            "a".repeat(64)
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(ready_ws_del.status(), Status::FORBIDDEN);
    h.mock.lock().unwrap().runtime.clear();

    // 2. Seed reviewed integration catalog (native `fixture` with Git prefix + api `mail`).
    let git_prefix = "github:NeuralNomadsAI/opencode-integrations#";
    h.app
        .integration_catalog
        .seed_for_test(super::super::catalog::IntegrationCatalog {
            integrations: vec![
                super::super::catalog::IntegrationCatalogEntry {
                    id: "fixture".into(),
                    family: "native".into(),
                    package: "@neuralnomads/opencode-fixture".into(),
                    range: "^0.1".into(),
                    display_name: "OpenCode for Fixture".into(),
                    plugin: "neuralnomads.fixture".into(),
                    rpc: "neuralnomads.fixture".into(),
                    summary: [("en".into(), "Fixture integration".into())].into_iter().collect(),
                    app: super::super::catalog::IntegrationCatalogApp { name: "Fixture".into(), versions: None },
                    docs: "https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/fixture"
                        .into(),
                    status: "preview".into(),
                    sources: Some(super::super::catalog::IntegrationCatalogSources { git: vec![git_prefix.into()] }),
                },
                super::super::catalog::IntegrationCatalogEntry {
                    id: "mail".into(),
                    family: "api".into(),
                    package: "@neuralnomads/opencode-mail".into(),
                    range: "^0.1".into(),
                    display_name: "OpenCode for Mail".into(),
                    plugin: "neuralnomads.mail".into(),
                    rpc: "neuralnomads.mail".into(),
                    summary: [("en".into(), "Mail integration".into())].into_iter().collect(),
                    app: super::super::catalog::IntegrationCatalogApp { name: "Mail".into(), versions: None },
                    docs: "https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/mail".into(),
                    status: "stable".into(),
                    sources: None,
                },
            ],
        })
        .await;

    // Native integration in Project scope refused with `422 global-only` (registry, alias, Git).
    for spec in [
        "@neuralnomads/opencode-fixture@^0.1",
        "fx@NPM:@neuralnomads/opencode-fixture",
        &format!("{git_prefix}path:/integrations/fixture"),
    ] {
        let resp = h
            .client
            .post(h.url("/plugin-sources"))
            .json(&json!({ "location": { "directory": project }, "scope": "project", "spec": spec }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), Status::UNPROCESSABLE_ENTITY, "spec {spec}");
        assert_eq!(resp.json::<Value>().await.unwrap()["code"], "global-only");
    }
    assert!(!h.project_file.exists(), "refused native project add writes nothing");

    // Non-native (`api`) integration succeeds in Project scope.
    let api_ok = h
        .client
        .post(h.url("/plugin-sources"))
        .json(
            &json!({ "location": { "directory": project }, "scope": "project", "spec": "@neuralnomads/opencode-mail" }),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(api_ok.status(), Status::OK);

    // Git build and registry spec of the same integration collide with `409 duplicate`.
    let git_ok = h
        .client
        .post(h.url("/plugin-sources"))
        .json(&json!({
            "location": { "directory": project },
            "scope": "global",
            "spec": format!("{git_prefix}fixture-v0.1.0::path:/integrations/fixture")
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(git_ok.status(), Status::OK);
    let reg_dup = h
        .client
        .post(h.url("/plugin-sources"))
        .json(&json!({ "location": { "directory": project }, "scope": "global", "spec": "@neuralnomads/opencode-fixture" }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg_dup.status(), Status::CONFLICT);
    assert_eq!(reg_dup.json::<Value>().await.unwrap()["code"], "duplicate");

    // Runtime-loaded plugin ID of an integration collides even if config is empty.
    fs::write(&h.global_file, "{}\n").unwrap();
    h.mock.lock().unwrap().runtime = vec![json!({
        "id": "neuralnomads.fixture",
        "source": { "type": "local", "path": "/builds/fixture/index.js" },
        "state": { "status": "active" }
    })];
    let rt_dup = h
        .client
        .post(h.url("/plugin-sources"))
        .json(&json!({ "location": { "directory": project }, "scope": "global", "spec": "@neuralnomads/opencode-fixture" }))
        .send()
        .await
        .unwrap();
    assert_eq!(rt_dup.status(), Status::CONFLICT);
    assert_eq!(rt_dup.json::<Value>().await.unwrap()["code"], "duplicate");

    // 3. Malformed raw document on disk while daemon responds -> `500 {"error":"Plugin source update failed"}`.
    h.mock.lock().unwrap().runtime.clear();
    fs::write(&h.global_file, "{ not valid jsonc").unwrap();
    let malformed = h
        .client
        .post(h.url("/plugin-sources"))
        .json(&json!({ "location": { "directory": project }, "scope": "global", "spec": "fresh-pkg@1.0.0" }))
        .send()
        .await
        .unwrap();
    assert_eq!(malformed.status(), Status::INTERNAL_SERVER_ERROR);
    assert_eq!(malformed.json::<Value>().await.unwrap(), json!({ "error": "Plugin source update failed" }));

    // 4. Live catalog refresh over loopback HTTP + full-document persistence & reload.
    let cat_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cat_base = format!("http://{}", cat_listener.local_addr().unwrap());
    let cat_asset_url = format!("{cat_base}/assets/catalog.json");
    let cat_router = Router::new()
        .route(
            "/releases",
            get(move || {
                let asset = cat_asset_url.clone();
                async move {
                    Json(json!([{
                        "tag_name": "catalog-v2",
                        "draft": false,
                        "prerelease": false,
                        "assets": [{ "name": "catalog.json", "url": asset, "size": 1024, "id": 42, "updated_at": "2026-01-01T00:00:00Z" }]
                    }]))
                }
            }),
        )
        .route(
            "/assets/catalog.json",
            get(|| async {
                // Prefix with UTF-8 BOM to verify `TextDecoder`-compatible BOM stripping on download.
                let body = format!(
                    "\u{feff}{}",
                    json!({
                        "schemaVersion": 1,
                        "integrations": [{
                            "id": "blender",
                            "package": "@neuralnomads/opencode-blender",
                            "range": "^0.1.0",
                            "displayName": "OpenCode for Blender",
                            "family": "native",
                            "plugin": "neuralnomads.blender",
                            "rpc": "neuralnomads.blender",
                            "summary": { "en": "Control Blender from OpenCode" },
                            "app": { "name": "Blender", "versions": ">=4.0.0" },
                            "host": { "protocol": 1, "range": "^0.1.0" },
                            "docs": "https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/blender",
                            "status": "preview"
                        }]
                    })
                );
                ([(header::CONTENT_TYPE, "application/octet-stream")], body)
            }),
        );
    let cat_task = tokio::spawn(async move { axum::serve(cat_listener, cat_router).await.unwrap() });
    let catalogue_events = h.app.events.subscribe();
    h.app.integration_catalog.set_releases_url(Some(format!("{cat_base}/releases"))).await;
    let refreshed = h.app.integration_catalog.read().await;
    assert_eq!(refreshed.integrations.len(), 1);
    assert_eq!(refreshed.integrations[0].id, "blender");
    let mut changed = 0;
    while let crate::events::Next::Frame(frame) = h.app.events.pop(&catalogue_events) {
        if serde_json::from_str::<Value>(&frame).unwrap()["type"] == "integrations.catalogChanged" {
            changed += 1;
        }
    }
    assert_eq!(changed, 1);
    h.app.events.unsubscribe(&catalogue_events);
    cat_task.abort();

    // Reloading persisted `integrations-catalog.json` offline must still retain the native entry (including `host`).
    let persisted_file = h.app.data.join("integrations-catalog.json");
    let offline_reloaded =
        super::super::catalog::CatalogSource::new(Some(persisted_file), Default::default()).read().await;
    assert_eq!(offline_reloaded.integrations.len(), 1);
    assert_eq!(offline_reloaded.integrations[0].id, "blender");
    assert_eq!(offline_reloaded.integrations[0].family, "native");

    // 5. Slow catalog must not delay or mask an immediate `404` on an unknown workspace.
    let slow_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let slow_base = format!("http://{}", slow_listener.local_addr().unwrap());
    let slow_router = Router::new().route(
        "/releases",
        get(|| async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Json(json!([]))
        }),
    );
    let slow_task = tokio::spawn(async move { axum::serve(slow_listener, slow_router).await.unwrap() });
    h.app.integration_catalog.set_releases_url(Some(format!("{slow_base}/releases"))).await;
    let fast_404 = super::super::sources::add_with_timeouts(
        &h.app,
        &Uuid::new_v4().to_string(),
        super::super::sources::SourceAddRequest {
            location: super::super::snapshot::ControlLocation::new(project.clone(), None),
            scope: crate::opencode_settings::Scope::Global,
            spec: "fresh-pkg@1.0.0".into(),
        },
        None,
        Duration::from_millis(200),
        Duration::from_millis(50),
    )
    .await;
    assert!(matches!(
        fast_404,
        Err(super::super::sources::SourceError::Refused { status: Status::NOT_FOUND, code: None })
    ));
    slow_task.abort();
}
