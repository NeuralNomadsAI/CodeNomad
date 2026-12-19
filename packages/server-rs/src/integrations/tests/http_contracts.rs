use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::http::{Method, StatusCode as Status, header};
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::super::reader;
use super::{Harness, TempDir, binding_authority, entry, ok_status};
use crate::{
    App, auth, files,
    opencode::Native,
    plugin_controls::{catalog::IntegrationCatalog, snapshot::ControlLocation},
    settings,
};

#[tokio::test]
async fn fastify_parsing_strict_native_contracts_unmatched_404_and_revoked_status_queue() {
    let h = Harness::new().await;
    h.seed_loaded_fixture().await;
    let dir = h.dir();

    // 1. Fastify/Zod parity: `text/plain` -> 400 invalid (not 415); empty/malformed JSON -> FST_ERR_CTP_*.
    let text_install = h
        .client
        .post(h.url("/mail/install"))
        .query(&[("directory", &dir)])
        .header(header::CONTENT_TYPE, "text/plain")
        .body(r#"{"scope":"global"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(text_install.status(), Status::BAD_REQUEST);
    assert_eq!(text_install.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(text_install.json::<Value>().await.unwrap()["code"], "invalid");

    let empty_json = h
        .client
        .post(h.url("/mail/install"))
        .query(&[("directory", &dir)])
        .header(header::CONTENT_TYPE, "application/json")
        .body("")
        .send()
        .await
        .unwrap();
    assert_eq!(empty_json.status(), Status::BAD_REQUEST);
    assert_eq!(empty_json.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(empty_json.json::<Value>().await.unwrap()["code"], "FST_ERR_CTP_EMPTY_JSON_BODY");

    let bad_json = h
        .client
        .post(h.url("/fixture/attach"))
        .query(&[("directory", &dir)])
        .header(header::CONTENT_TYPE, "application/json")
        .body("{not-json")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_json.status(), Status::BAD_REQUEST);
    assert_eq!(bad_json.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(bad_json.json::<Value>().await.unwrap()["code"], "FST_ERR_CTP_INVALID_JSON_BODY");

    // GET `hosts` and `binding` ignore request bodies like Fastify.
    let get_hosts_with_body = h
        .client
        .get(h.url("/fixture/hosts"))
        .query(&[("directory", &dir)])
        .body("ignored-get-body")
        .send()
        .await
        .unwrap();
    assert_eq!(get_hosts_with_body.status(), Status::OK);

    let get_binding_with_body = h
        .client
        .get(h.url("/fixture/binding"))
        .query(&[("directory", dir.as_str()), ("sessionID", "ses_1")])
        .body("ignored-get-body")
        .send()
        .await
        .unwrap();
    assert_eq!(get_binding_with_body.status(), Status::OK);

    // 2. Unmatched integration subpaths return 404 with `Cache-Control: no-store`.
    for (method, suffix) in [
        (Method::GET, "/"),
        (Method::GET, "/fixture"),
        (Method::GET, "/fixture/unknown"),
        (Method::POST, "/fixture/install/extra"),
    ] {
        let resp = h.client.request(method, h.url(suffix)).send().await.unwrap();
        assert_eq!(resp.status(), Status::NOT_FOUND, "{suffix}");
        assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store", "{suffix}");
    }

    // 3. Strict native response contracts:
    // (a) Session response without `{ "data": ... }` envelope is refused (`503 unavailable`).
    h.mock.lock().unwrap().raw_session = true;
    h.mock.lock().unwrap().rpc_calls.clear();
    let bare_attach = h
        .client
        .post(h.url("/fixture/attach"))
        .query(&[("directory", &dir)])
        .json(&json!({ "offerID": "offer_fixture", "sessionID": "ses_1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bare_attach.status(), Status::SERVICE_UNAVAILABLE);
    assert!(h.mock.lock().unwrap().rpc_calls.is_empty(), "bare session object must not authorize RPCs");
    h.mock.lock().unwrap().raw_session = false;

    // (b) `201 Created` on `bindingRead` RPC degrades to `{ "state": "unknown" }`, and `201` on `status` -> `unknown`.
    h.mock.lock().unwrap().rpc_outputs.insert(
        ("neuralnomads.fixture".into(), "bindingRead".into()),
        (
            Status::CREATED,
            json!({
                "output": {
                    "state": "attached",
                    "authority": binding_authority(),
                    "binding": { "offerID": "offer_fixture", "label": "Blender window" }
                }
            }),
        ),
    );
    let b201 = h
        .client
        .get(h.url("/fixture/binding"))
        .query(&[("directory", dir.as_str()), ("sessionID", "ses_1")])
        .send()
        .await
        .unwrap();
    assert_eq!(b201.status(), Status::OK);
    assert_eq!(b201.json::<Value>().await.unwrap(), json!({ "state": "unknown" }));
    h.mock.lock().unwrap().rpc_outputs.remove(&("neuralnomads.fixture".into(), "bindingRead".into()));

    h.mock.lock().unwrap().rpc_outputs.insert(
        ("neuralnomads.fixture".into(), "status".into()),
        (Status::CREATED, json!({ "output": ok_status("fixture", "native") })),
    );
    let s201 = h.client.get(h.url("")).query(&[("directory", &dir)]).send().await.unwrap();
    assert_eq!(s201.status(), Status::OK);
    let s201_body: Value = s201.json().await.unwrap();
    assert_eq!(s201_body["integrations"][0]["state"], "unknown");
    h.mock.lock().unwrap().rpc_outputs.remove(&("neuralnomads.fixture".into(), "status".into()));

    // (c) `200 OK` (instead of `204 No Content`) on `PATCH /api/session/:id` fails with `503 unavailable`.
    h.mock.lock().unwrap().patch_status = Some(Status::OK);
    let p200 = h
        .client
        .post(h.url("/fixture/attach"))
        .query(&[("directory", &dir)])
        .json(&json!({ "offerID": "offer_fixture", "sessionID": "ses_1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(p200.status(), Status::SERVICE_UNAVAILABLE);
    h.mock.lock().unwrap().patch_status = None;

    // 4. Queued status RPCs in `reader::read` do not dispatch after principal revocation.
    let h_rev = Harness::new().await;
    let dir_rev = h_rev.dir();
    let mut entries = Vec::new();
    let mut plugins = Vec::new();
    let mut rt = Vec::new();
    for idx in 1..=6 {
        let id = format!("int{idx}");
        let mut e = entry(&id, "api");
        e.rpc = format!("neuralnomads.{id}");
        e.plugin = format!("neuralnomads.{id}");
        e.package = format!("@neuralnomads/opencode-{id}");
        plugins.push(format!("{}@0.1.0", e.package));
        rt.push(json!({
            "id": e.plugin,
            "features": { "rpc": true },
            "source": { "type": "package", "target": format!("{}@0.1.0", e.package), "version": "0.1.0" },
            "state": { "status": "active" }
        }));
        entries.push(e);
    }
    h_rev.app.integration_catalog.seed_for_test(IntegrationCatalog { integrations: entries }).await;
    fs::write(&h_rev.global_file, serde_json::to_string(&json!({ "plugins": plugins })).unwrap()).unwrap();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    {
        let mut m = h_rev.mock.lock().unwrap();
        m.runtime = rt;
        m.hang_rpc = Some(("status".into(), entered.clone(), release.clone()));
    }
    let principal = tokio_util::sync::CancellationToken::new();
    let principal_clone = principal.clone();
    let app_rev = h_rev.app.clone();
    let ws_rev = h_rev.ws_id.to_string();
    let read_task = tokio::spawn(async move {
        reader::read_with_timeout(
            &app_rev,
            &ws_rev,
            &ControlLocation::new(dir_rev, None),
            Some(&principal_clone),
            Duration::from_secs(4),
        )
        .await
    });
    // Wait until the 4 concurrency slots are occupied, then revoke the principal and release.
    loop {
        let notified = entered.notified();
        if h_rev.mock.lock().unwrap().rpc_calls.len() >= 4 {
            break;
        }
        tokio::time::timeout(Duration::from_secs(2), notified).await.unwrap();
    }
    assert_eq!(h_rev.mock.lock().unwrap().rpc_calls.len(), 4);
    principal.cancel();
    release.notify_waiters();
    let err = read_task.await.unwrap().err();
    assert!(matches!(err, Some(crate::subagent_depth::Fail::Status(Status::UNAUTHORIZED, _))));
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(
        h_rev.mock.lock().unwrap().rpc_calls.len(),
        4,
        "queued status RPCs must not dispatch after principal revocation"
    );

    // 5. Local `auth::admit` 401 refusal on integrations path also carries `Cache-Control: no-store`.
    let local_auth_dir = TempDir(crate::shared::test_dir("int-local-auth"));
    let local_auth = auth::Auth::new(auth::Settings {
        username: auth::DEFAULT_USERNAME.into(),
        password: Some("local-pass".into()),
        file: None,
        cookie: auth::DEFAULT_COOKIE.into(),
        token: false,
        managed_local: false,
        skip: false,
        idle: Duration::from_secs(3600),
        absolute: Duration::from_secs(7200),
    })
    .unwrap();
    let local_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local_port = local_listener.local_addr().unwrap().port();
    let local_settings =
        settings::Settings::new(settings::document::Location::resolve(&local_auth_dir.0.to_string_lossy()));
    let (wtx, _wrx) = tokio::sync::mpsc::channel(4);
    let local_app = Arc::new(App::new(
        local_auth,
        local_port,
        local_auth_dir.0.clone(),
        local_auth_dir.0.clone(),
        false,
        local_settings,
        json!({}),
        Native::test_connection(local_listener.local_addr().unwrap()),
        PathBuf::new(),
        None,
        files::watch::Watches::new(wtx),
    ));
    let local_router = super::super::routes()
        .layer(axum::middleware::from_fn_with_state(local_app.clone(), auth::admit))
        .with_state(local_app);
    let local_task = tokio::spawn(async move { axum::serve(local_listener, local_router).await.unwrap() });
    let unauth = h
        .client
        .get(format!("http://127.0.0.1:{local_port}/api/workspaces/{}/integrations", h.ws_id))
        .query(&[("directory", dir.as_str())])
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), Status::UNAUTHORIZED);
    assert_eq!(unauth.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));
    local_task.abort();
}

#[tokio::test]
async fn round2_pinning_body_cancel_content_type_param_limit_trailing_slash_and_encoded_paths() {
    let h = Harness::new().await;
    h.seed_loaded_fixture().await;
    let dir = h.dir();

    // 1. Directory swap DURING the very first `/api/config` read inside `read_bound` is refused (`403`).
    for kind in ["install", "read", "hosts"] {
        let h_swap = Harness::new().await;
        h_swap.seed_loaded_fixture().await;
        let dir_swap = h_swap.dir();
        let swapped = h_swap.project_dir.clone();
        let moved = h_swap.root.join("swapped-on-first-config");
        let fired = Arc::new(AtomicUsize::new(0));
        let fired_cb = fired.clone();
        h_swap.mock.lock().unwrap().on_config_read = Some(Arc::new(move || {
            if fired_cb.fetch_add(1, Ordering::SeqCst) == 0 {
                fs::rename(&swapped, &moved).unwrap();
                fs::create_dir_all(&swapped).unwrap();
            }
        }));
        let resp = match kind {
            "install" => h_swap
                .client
                .post(h_swap.url("/mail/install"))
                .query(&[("directory", &dir_swap)])
                .json(&json!({ "scope": "global" }))
                .send()
                .await
                .unwrap(),
            "read" => h_swap.client.get(h_swap.url("")).query(&[("directory", &dir_swap)]).send().await.unwrap(),
            _ => {
                h_swap.client.get(h_swap.url("/fixture/hosts")).query(&[("directory", &dir_swap)]).send().await.unwrap()
            }
        };
        assert_eq!(resp.status(), Status::FORBIDDEN, "{kind} must refuse swap during initial snapshot read");
    }

    // 2. Principal cancellation aborts `status` RPC during stalled body read (strictly after headers arrived).
    let h_body = Harness::new().await;
    h_body.seed_loaded_fixture().await;
    let dir_body = h_body.dir();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let headers_received = Arc::new(Notify::new());
    h_body.mock.lock().unwrap().stall_rpc_body = Some(("status".into(), entered.clone(), release.clone()));
    let principal = tokio_util::sync::CancellationToken::new();
    let principal_cb = principal.clone();
    let headers_cb = headers_received.clone();
    let app_body = h_body.app.clone();
    let ws_body = h_body.ws_id.to_string();
    let started = std::time::Instant::now();
    let task = tokio::spawn(async move {
        reader::read_with_timeout_and_headers_hook(
            &app_body,
            &ws_body,
            &ControlLocation::new(dir_body, None),
            Some(&principal_cb),
            Duration::from_secs(6),
            headers_cb,
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(2), entered.notified()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), headers_received.notified()).await.unwrap();
    principal.cancel();
    let body_res = tokio::time::timeout(Duration::from_secs(2), task).await.unwrap().unwrap();
    assert!(matches!(body_res, Err(crate::subagent_depth::Fail::Status(Status::UNAUTHORIZED, _))));
    assert!(started.elapsed() < Duration::from_secs(2), "body read must abort promptly on principal cancellation");
    release.notify_waiters();

    // 3. Strict native Content-Type (`application/json`) and strict `RpcError` status (`400` only).
    h.mock.lock().unwrap().plain_session = true;
    h.mock.lock().unwrap().rpc_calls.clear();
    let plain_sess = h
        .client
        .post(h.url("/fixture/attach"))
        .query(&[("directory", &dir)])
        .json(&json!({ "offerID": "offer_fixture", "sessionID": "ses_1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(plain_sess.status(), Status::SERVICE_UNAVAILABLE);
    assert!(h.mock.lock().unwrap().rpc_calls.is_empty(), "text/plain session must not authorize RPCs");
    h.mock.lock().unwrap().plain_session = false;

    h.mock.lock().unwrap().plain_rpc = true;
    let plain_binding = h
        .client
        .get(h.url("/fixture/binding"))
        .query(&[("directory", dir.as_str()), ("sessionID", "ses_1")])
        .send()
        .await
        .unwrap();
    assert_eq!(plain_binding.status(), Status::OK);
    assert_eq!(plain_binding.json::<Value>().await.unwrap(), json!({ "state": "unknown" }));
    h.mock.lock().unwrap().plain_rpc = false;

    // `201 Created` carrying `RpcError` must NOT be classified as `409 unsupported` or `502 non-conforming`.
    h.mock.lock().unwrap().rpc_outputs.insert(
        ("neuralnomads.fixture".into(), "hosts".into()),
        (Status::CREATED, json!({ "_tag": "RpcError", "type": "rpc.unavailable", "message": "x" })),
    );
    let hosts_201_err = h.client.get(h.url("/fixture/hosts")).query(&[("directory", &dir)]).send().await.unwrap();
    assert_eq!(hosts_201_err.status(), Status::SERVICE_UNAVAILABLE);
    assert_eq!(hosts_201_err.json::<Value>().await.unwrap()["code"], "unavailable");
    h.mock.lock().unwrap().rpc_outputs.remove(&("neuralnomads.fixture".into(), "hosts".into()));

    h.mock.lock().unwrap().rpc_outputs.insert(
        ("neuralnomads.fixture".into(), "status".into()),
        (Status::CREATED, json!({ "_tag": "RpcError", "type": "rpc.unavailable", "message": "x" })),
    );
    let status_201_err = h.client.get(h.url("")).query(&[("directory", &dir)]).send().await.unwrap();
    assert_eq!(status_201_err.status(), Status::OK);
    assert_eq!(status_201_err.json::<Value>().await.unwrap()["integrations"][0]["state"], "unknown");
    h.mock.lock().unwrap().rpc_outputs.remove(&("neuralnomads.fixture".into(), "status".into()));

    // 4. Fastify `maxParamLength: 100` -> `integrationId` of 101 chars returns `404 no-store`, not `400`.
    let long_id = "a".repeat(101);
    let long_hosts =
        h.client.get(h.url(&format!("/{long_id}/hosts"))).query(&[("directory", &dir)]).send().await.unwrap();
    assert_eq!(long_hosts.status(), Status::NOT_FOUND);
    assert_eq!(long_hosts.headers()[header::CACHE_CONTROL], "no-store");
    let long_install = h
        .client
        .post(h.url(&format!("/{long_id}/install")))
        .query(&[("directory", &dir)])
        .header(header::CONTENT_TYPE, "application/xml")
        .body("<bad/>")
        .send()
        .await
        .unwrap();
    assert_eq!(long_install.status(), Status::NOT_FOUND);
    assert_eq!(long_install.headers()[header::CACHE_CONTROL], "no-store");

    // 5. Trailing-slash integration subpaths return `404 no-store` instead of falling through.
    for suffix in ["/fixture/", "/fixture/hosts/", "/fixture/unknown/", "/fixture/hosts/extra/"] {
        let resp = h.client.get(h.url(suffix)).send().await.unwrap();
        assert_eq!(resp.status(), Status::NOT_FOUND, "{suffix}");
        assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store", "{suffix}");
    }

    // 6. `previews::admit_local` + `auth::admit` preserve `no-store` even on percent-encoded `/%61pi/...`.
    let local_dir = TempDir(crate::shared::test_dir("int-preview-local"));
    let local_auth = auth::Auth::new(auth::Settings {
        username: auth::DEFAULT_USERNAME.into(),
        password: Some("local-pass".into()),
        file: None,
        cookie: auth::DEFAULT_COOKIE.into(),
        token: false,
        managed_local: false,
        skip: false,
        idle: Duration::from_secs(3600),
        absolute: Duration::from_secs(7200),
    })
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let local_settings = settings::Settings::new(settings::document::Location::resolve(&local_dir.0.to_string_lossy()));
    let (wtx, _wrx) = tokio::sync::mpsc::channel(4);
    let local_app = Arc::new(App::new(
        local_auth,
        port,
        local_dir.0.clone(),
        local_dir.0.clone(),
        false,
        local_settings,
        json!({}),
        Native::test_connection(listener.local_addr().unwrap()),
        PathBuf::new(),
        None,
        files::watch::Watches::new(wtx),
    ));
    let local_router = super::super::routes()
        .layer(axum::middleware::from_fn_with_state(local_app.clone(), auth::admit))
        .layer(axum::middleware::from_fn_with_state(local_app.clone(), crate::previews::admit_local))
        .with_state(local_app);
    let local_task = tokio::spawn(async move { axum::serve(listener, local_router).await.unwrap() });

    let preview_host = format!("00000000-0000-0000-0000-000000000000.preview.localhost:{port}");
    for target_path in [
        format!("/api/workspaces/{}/integrations/fixture/hosts", h.ws_id),
        format!("/%61pi/workspaces/{}/integrations/fixture/hosts", h.ws_id),
    ] {
        let prev_refused = h
            .client
            .get(format!("http://127.0.0.1:{port}{target_path}"))
            .header(header::HOST, &preview_host)
            .send()
            .await
            .unwrap();
        assert_eq!(prev_refused.status(), Status::NOT_FOUND, "{target_path}");
        assert_eq!(
            prev_refused.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store"),
            "{target_path}"
        );
    }

    let encoded_refused = h
        .client
        .get(format!("http://127.0.0.1:{port}/%61pi/workspaces/{}/integrations/fixture/hosts", h.ws_id))
        .send()
        .await
        .unwrap();
    assert_eq!(encoded_refused.status(), Status::NOT_FOUND);
    assert_eq!(encoded_refused.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));

    // 7. Semicolon query delimiters (`integrations;directory=...`) get `no-store` across preview and auth refusals.
    assert!(crate::auth_types::is_integrations_path(&format!(
        "/api/workspaces/{}/integrations;directory=/secret",
        h.ws_id
    )));
    assert!(crate::auth_types::is_integrations_path(&format!(
        "/api/workspaces/{}/integrations/fixture/hosts;directory=/secret",
        h.ws_id
    )));
    for semi_path in [
        format!("/api/workspaces/{}/integrations;directory=/secret", h.ws_id),
        format!("/api/workspaces/{}/integrations/fixture/hosts;directory=/secret", h.ws_id),
    ] {
        let semi_prev = h
            .client
            .get(format!("http://127.0.0.1:{port}{semi_path}"))
            .header(header::HOST, &preview_host)
            .send()
            .await
            .unwrap();
        assert_eq!(semi_prev.status(), Status::NOT_FOUND, "{semi_path}");
        assert_eq!(
            semi_prev.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store"),
            "{semi_path}"
        );
        let semi_auth = h.client.get(format!("http://127.0.0.1:{port}{semi_path}")).send().await.unwrap();
        assert_eq!(semi_auth.status(), Status::UNAUTHORIZED, "{semi_path}");
        assert_eq!(
            semi_auth.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store"),
            "{semi_path}"
        );
    }
    local_task.abort();

    // 8. Fully percent-encoded 36-char UUID (`108` raw chars, `36` decoded) passes Fastify `maxParamLength: 100`.
    let encoded_ws_id: String = h.ws_id.to_string().bytes().map(|b| format!("%{b:02X}")).collect();
    assert_eq!(encoded_ws_id.len(), 108);
    let encoded_ws_resp = h
        .client
        .get(format!("{}/api/workspaces/{encoded_ws_id}/integrations", h.base))
        .query(&[("directory", &dir)])
        .send()
        .await
        .unwrap();
    assert_eq!(encoded_ws_resp.status(), Status::OK);

    // 9. `capture_location_pin` rejects non-canonical paths and `pin_still_live_sync` rejects a replaced
    // workspace root even while an independent target directory stays untouched.
    let pin_root = TempDir(crate::shared::test_dir("int-pin-root"));
    let root_a = pin_root.0.join("root-a");
    let wt_b = pin_root.0.join("wt-b");
    fs::create_dir_all(&root_a).unwrap();
    fs::create_dir_all(&wt_b).unwrap();
    let root_canon = dunce::canonicalize(&root_a).unwrap();
    let wt_canon = dunce::canonicalize(&wt_b).unwrap();
    let mut fake_ws = h.app.workspace(&h.ws_id.to_string()).unwrap();
    fake_ws.path = root_canon.clone();
    // Non-canonical `..` path must be rejected by `capture_location_pin` (never recorded as a pin).
    let non_canon = wt_canon.join("..").join("wt-b").to_string_lossy().into_owned();
    assert!(crate::plugin_controls::engine::capture_location_pin(&fake_ws, &non_canon).await.is_none());

    let wt_str = wt_canon.to_string_lossy().into_owned();
    let pin = crate::plugin_controls::engine::capture_location_pin(&fake_ws, &wt_str).await.unwrap();
    assert!(crate::plugin_controls::engine::pin_still_live_sync(&root_canon, &wt_str, &pin));

    // Replacing the workspace root while `wt-b` stays in place must invalidate the pin immediately.
    let root_moved = pin_root.0.join("root-moved");
    fs::rename(&root_canon, &root_moved).unwrap();
    fs::create_dir_all(&root_canon).unwrap();
    assert!(
        !crate::plugin_controls::engine::pin_still_live_sync(&root_canon, &wt_str, &pin),
        "swapped workspace root must fail pre-write commit pin check even when linked worktree stays untouched"
    );

    // 10. A missing target subfolder pins its nearest existing ancestor's physical identity:
    // replacing that parent at the same path while root stays untouched invalidates the pin.
    let missing_root = TempDir(crate::shared::test_dir("int-pin-missing-ancestor"));
    let m_root = dunce::canonicalize(&missing_root.0).unwrap();
    let parent_dir = m_root.join("parent");
    fs::create_dir_all(&parent_dir).unwrap();
    let missing_leaf = parent_dir.join("absent-child").to_string_lossy().into_owned();
    let mut missing_ws = h.app.workspace(&h.ws_id.to_string()).unwrap();
    missing_ws.path = m_root.clone();
    let missing_pin = crate::plugin_controls::engine::capture_location_pin(&missing_ws, &missing_leaf).await.unwrap();
    assert!(crate::plugin_controls::engine::pin_still_live_sync(&m_root, &missing_leaf, &missing_pin));
    let parent_moved = m_root.join("parent-moved");
    fs::rename(&parent_dir, &parent_moved).unwrap();
    fs::create_dir_all(&parent_dir).unwrap();
    assert!(
        !crate::plugin_controls::engine::pin_still_live_sync(&m_root, &missing_leaf, &missing_pin),
        "swapped nearest existing ancestor of a missing location must invalidate the pin"
    );
}
