use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, StatusCode as Status, header},
    middleware::{Next, from_fn, from_fn_with_state},
    routing::any,
};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::super::{
    attachments::{self, AttachmentError, HostPolicy},
    contract::INTEGRATION_ATTACHMENT_METADATA_KEY,
};
use super::{Harness, SECRET, SessionMock, TempDir, entry};
use crate::{
    App,
    auth::{self, devices, remote, tls},
    files,
    opencode::Native,
    plugin_controls::catalog::IntegrationCatalog,
    settings,
};

#[tokio::test]
async fn hosts_binding_install_host_attach_and_detach_enforce_security_and_serialization() {
    let h = Harness::new().await;
    let dir = h.dir();
    h.seed_loaded_fixture().await;

    // 1. `GET /hosts` strips secret fields and sets `no-store`.
    let hosts_resp = h.client.get(h.url("/fixture/hosts")).query(&[("directory", &dir)]).send().await.unwrap();
    assert_eq!(hosts_resp.status(), Status::OK);
    assert_eq!(hosts_resp.headers()[header::CACHE_CONTROL], "no-store");
    let hosts_text = hosts_resp.text().await.unwrap();
    assert!(!hosts_text.contains(SECRET));
    let hosts_val: Value = serde_json::from_str(&hosts_text).unwrap();
    assert_eq!(
        hosts_val,
        json!({ "offers": [{ "offerID": "offer_fixture", "label": "Blender window", "document": "Scene.blend", "appVersion": "5.2.0", "protocol": "ok" }] })
    );

    // 2. `GET /binding` returns projected attached label, isolates Locations (403), degrades errors to `unknown`.
    let bind_ok = h
        .client
        .get(h.url("/fixture/binding"))
        .query(&[("directory", dir.as_str()), ("sessionID", "ses_1")])
        .send()
        .await
        .unwrap();
    assert_eq!(bind_ok.status(), Status::OK);
    assert_eq!(bind_ok.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(bind_ok.json::<Value>().await.unwrap(), json!({ "state": "attached", "label": "Blender window" }));

    // Bad sessionID prefix -> 400 invalid.
    let bad_sid = h
        .client
        .get(h.url("/fixture/binding"))
        .query(&[("directory", dir.as_str()), ("sessionID", "bad_1")])
        .send()
        .await
        .unwrap();
    assert_eq!(bad_sid.status(), Status::BAD_REQUEST);
    assert_eq!(bad_sid.json::<Value>().await.unwrap()["code"], "invalid");

    // Session moved to another Location -> 403 forbidden without calling `bindingRead`.
    h.mock.lock().unwrap().sessions.insert(
        "ses_moved".into(),
        SessionMock {
            id: "ses_moved".into(),
            directory: "/elsewhere".into(),
            workspace_id: None,
            metadata: json!({}),
            missing: false,
        },
    );
    let moved = h
        .client
        .get(h.url("/fixture/binding"))
        .query(&[("directory", dir.as_str()), ("sessionID", "ses_moved")])
        .send()
        .await
        .unwrap();
    assert_eq!(moved.status(), Status::FORBIDDEN);

    // Missing session -> degrades to `{ state: "unknown" }`.
    let missing = h
        .client
        .get(h.url("/fixture/binding"))
        .query(&[("directory", dir.as_str()), ("sessionID", "ses_absent")])
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), Status::OK);
    assert_eq!(missing.json::<Value>().await.unwrap(), json!({ "state": "unknown" }));

    // 3. `POST /install-host`: rejects missing body or `{"target":"default"}`, strips `detail`, returns `{ outcome }`.
    let missing_body =
        h.client.post(h.url("/fixture/install-host")).query(&[("directory", &dir)]).send().await.unwrap();
    assert_eq!(missing_body.status(), Status::BAD_REQUEST);
    let extra_body = h
        .client
        .post(h.url("/fixture/install-host"))
        .query(&[("directory", &dir)])
        .json(&json!({ "target": "default" }))
        .send()
        .await
        .unwrap();
    assert_eq!(extra_body.status(), Status::BAD_REQUEST);
    let ih_ok = h
        .client
        .post(h.url("/fixture/install-host"))
        .query(&[("directory", &dir)])
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(ih_ok.status(), Status::OK);
    assert_eq!(ih_ok.json::<Value>().await.unwrap(), json!({ "outcome": "installed" }));

    // Path-like detail -> 502 non-conforming.
    h.mock.lock().unwrap().rpc_outputs.insert(
        ("neuralnomads.fixture".into(), "installHost".into()),
        (Status::OK, json!({ "output": { "outcome": "failed", "detail": "in /private/path" } })),
    );
    let ih_bad = h
        .client
        .post(h.url("/fixture/install-host"))
        .query(&[("directory", &dir)])
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(ih_bad.status(), Status::BAD_GATEWAY);
    h.mock.lock().unwrap().rpc_outputs.remove(&("neuralnomads.fixture".into(), "installHost".into()));

    // WSL policies refuse BEFORE catalog refresh or RPC calls.
    let catalog_hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = catalog_hits.clone();
    let cat_router = Router::new().fallback(any(move || {
        let hits = hits_clone.clone();
        async move {
            hits.fetch_add(1, Ordering::SeqCst);
            Json(json!([]))
        }
    }));
    let cat_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cat_addr = cat_listener.local_addr().unwrap();
    let cat_task = tokio::spawn(async move { axum::serve(cat_listener, cat_router).await.unwrap() });
    h.app.integration_catalog.set_releases_url(Some(format!("http://{cat_addr}/releases"))).await;
    h.mock.lock().unwrap().rpc_calls.clear();

    for policy in [
        HostPolicy { is_linux: true, wsl_env_set: true, kernel_version: None },
        HostPolicy {
            is_linux: true,
            wsl_env_set: false,
            kernel_version: Some(Ok("Linux version 6.6.0-microsoft-standard-WSL2".into())),
        },
    ] {
        let err = attachments::install_host_with(
            &h.app,
            &h.ws_id.to_string(),
            "fixture",
            &dir,
            None,
            Duration::from_secs(2),
            &policy,
        )
        .await
        .err();
        assert_eq!(err, Some(AttachmentError::Unsupported));
    }
    let kernel_err = attachments::install_host_with(
        &h.app,
        &h.ws_id.to_string(),
        "fixture",
        &dir,
        None,
        Duration::from_secs(2),
        &HostPolicy { is_linux: true, wsl_env_set: false, kernel_version: Some(Err(())) },
    )
    .await
    .err();
    assert_eq!(kernel_err, Some(AttachmentError::Unavailable));
    assert_eq!(catalog_hits.load(Ordering::SeqCst), 0, "WSL check must refuse before catalog refresh");
    assert!(h.mock.lock().unwrap().rpc_calls.is_empty(), "WSL check must refuse before RPCs");

    // Non-WSL `install_host` still uses read-only catalog (`refresh: false`) -> zero catalog hits!
    let ok_ro = attachments::install_host_with(
        &h.app,
        &h.ws_id.to_string(),
        "fixture",
        &dir,
        None,
        attachments::INTEGRATION_ATTACHMENT_TIMEOUT,
        &HostPolicy { is_linux: false, wsl_env_set: false, kernel_version: None },
    )
    .await
    .unwrap();
    assert_eq!(ok_ro.outcome, "installed");
    assert_eq!(catalog_hits.load(Ordering::SeqCst), 0, "install-host must not refresh catalog");
    cat_task.abort();
    h.app.integration_catalog.set_releases_url(None).await;

    // 4. `POST /attach` writes hint preserving unrelated metadata; `POST /detach` removes hint preserving unrelated.
    let attach_resp = h
        .client
        .post(h.url("/fixture/attach"))
        .query(&[("directory", &dir)])
        .json(&json!({ "offerID": "offer_fixture", "sessionID": "ses_1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(attach_resp.status(), Status::OK);
    assert_eq!(attach_resp.json::<Value>().await.unwrap(), json!({ "outcome": "attached" }));
    {
        let m = h.mock.lock().unwrap();
        let meta = &m.sessions["ses_1"].metadata;
        assert_eq!(meta["codenomad.other"], "keep");
        assert_eq!(meta[INTEGRATION_ATTACHMENT_METADATA_KEY]["integration"], "fixture");
        assert_eq!(meta[INTEGRATION_ATTACHMENT_METADATA_KEY]["label"], "Blender window");
    }

    let detach_resp = h
        .client
        .post(h.url("/fixture/detach"))
        .query(&[("directory", &dir)])
        .json(&json!({ "sessionID": "ses_1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(detach_resp.status(), Status::OK);
    assert_eq!(detach_resp.json::<Value>().await.unwrap(), json!({ "outcome": "detached" }));
    {
        let m = h.mock.lock().unwrap();
        let meta = &m.sessions["ses_1"].metadata;
        assert_eq!(meta["codenomad.other"], "keep");
        assert!(meta.get(INTEGRATION_ATTACHMENT_METADATA_KEY).is_none());
    }

    // 5. Missing offer -> `gone`; incompatible offer -> `refused` without calling `attachHost`.
    h.mock.lock().unwrap().rpc_calls.clear();
    let gone = h
        .client
        .post(h.url("/fixture/attach"))
        .query(&[("directory", &dir)])
        .json(&json!({ "offerID": "offer_missing", "sessionID": "ses_1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(gone.status(), Status::OK);
    assert_eq!(gone.json::<Value>().await.unwrap(), json!({ "outcome": "gone" }));
    assert!(!h.mock.lock().unwrap().rpc_calls.iter().any(|(_, m, _)| m == "attachHost"));

    // 6. Timed-out attach releases the session lock and fences the cancelled RPC before metadata write.
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    {
        let mut m = h.mock.lock().unwrap();
        m.metadata_writes.clear();
        m.sessions.get_mut("ses_1").unwrap().metadata[INTEGRATION_ATTACHMENT_METADATA_KEY] =
            json!({"integration": "fixture", "label": "Previous", "attachedAt": 123});
        m.hang_rpc = Some(("attachHost".into(), entered.clone(), release.clone()));
    }
    let timed_out = attachments::attach_with_timeout(
        &h.app,
        &h.ws_id.to_string(),
        "fixture",
        &dir,
        "offer_fixture",
        "ses_1",
        None,
        Duration::from_millis(500),
    )
    .await;
    assert_eq!(timed_out.err(), Some(AttachmentError::Unavailable));
    assert!(
        h.mock.lock().unwrap().rpc_calls.iter().any(|(_, m, _)| m == "attachHost"),
        "attachHost must have been entered before timing out"
    );
    {
        let mut m = h.mock.lock().unwrap();
        m.hang_rpc = None;
    }
    let detach_after = attachments::detach_with_timeout(
        &h.app,
        &h.ws_id.to_string(),
        "fixture",
        &dir,
        "ses_1",
        None,
        attachments::INTEGRATION_ATTACHMENT_TIMEOUT,
    )
    .await
    .unwrap();
    assert_eq!(detach_after.outcome, "detached");
    release.notify_waiters();
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(h.mock.lock().unwrap().metadata_writes.len(), 1, "timed-out attach must not write metadata");

    // 7. Non-native integration refused with 409 unsupported.
    let api_refused = h.client.get(h.url("/mail/hosts")).query(&[("directory", &dir)]).send().await.unwrap();
    assert_eq!(api_refused.status(), Status::CONFLICT);
    assert_eq!(api_refused.json::<Value>().await.unwrap()["code"], "unsupported");

    // 8. RPC errors sanitize upstream errors and map to 409 / 502 / 503.
    for (rpc_type, expected_status) in [
        ("rpc.unavailable", Status::CONFLICT),
        ("rpc.method_not_found", Status::CONFLICT),
        ("rpc.invalid_output", Status::BAD_GATEWAY),
        ("rpc.internal", Status::SERVICE_UNAVAILABLE),
    ] {
        h.mock.lock().unwrap().rpc_outputs.insert(
            ("neuralnomads.fixture".into(), "hosts".into()),
            (Status::BAD_REQUEST, json!({ "_tag": "RpcError", "type": rpc_type, "message": SECRET })),
        );
        let r = h.client.get(h.url("/fixture/hosts")).query(&[("directory", &dir)]).send().await.unwrap();
        assert_eq!(r.status(), expected_status, "{rpc_type}");
        assert!(!r.text().await.unwrap().contains(SECRET));
    }
    h.mock.lock().unwrap().rpc_outputs.remove(&("neuralnomads.fixture".into(), "hosts".into()));
}

#[tokio::test]
async fn remote_control_admits_all_seven_integration_routes_for_direct_and_ingress() {
    for ingress in [false, true] {
        let h = Harness::new().await;
        h.seed_loaded_fixture().await;
        let dir = h.dir();
        let host = if ingress { "remote.example.test" } else { "192.168.1.44:9898" };
        let origin = format!("https://{host}");
        let dev_dir =
            TempDir(crate::shared::test_dir(if ingress { "int-remote-ingress" } else { "int-remote-direct" }));
        let devs = if ingress {
            devices::open_ingress_for_test(&dev_dir.0, origin.clone())
        } else {
            devices::open_for_test(&dev_dir.0, origin.clone(), vec![origin.clone()])
        };

        let auth = auth::Auth::new(auth::Settings {
            username: auth::DEFAULT_USERNAME.into(),
            password: Some("test-pass".into()),
            file: None,
            cookie: auth::DEFAULT_COOKIE.into(),
            token: false,
            managed_local: false,
            skip: false,
            idle: Duration::from_secs(3600),
            absolute: Duration::from_secs(7200),
        })
        .unwrap();
        let settings = settings::Settings::new(settings::document::Location::resolve(&h.app.data.to_string_lossy()));
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        let native_url = h.app.native.endpoint().unwrap().url.clone();
        let native_addr = SocketAddr::new(native_url.host_str().unwrap().parse().unwrap(), native_url.port().unwrap());
        let app = Arc::new(App::new(
            auth,
            0,
            h.app.data.clone(),
            h.root.clone(),
            false,
            settings,
            json!({}),
            Native::test_connection(native_addr),
            PathBuf::new(),
            Some(devs),
            files::watch::Watches::new(tx),
        ));
        app.inner.lock().unwrap().workspaces.push(h.app.workspace(&h.ws_id.to_string()).unwrap());
        app.integration_catalog
            .seed_for_test(IntegrationCatalog { integrations: vec![entry("fixture", "native"), entry("mail", "api")] })
            .await;

        let origins: Arc<[String]> = Arc::from([origin.clone()]);
        let origin_for_mw = origin.clone();
        let router = super::super::routes()
            .merge(auth::remote_routes())
            .layer(from_fn_with_state((app.clone(), None), remote::admit))
            .layer(from_fn(move |mut req: Request, next: Next| {
                let channel = tls::Channel {
                    origin: origin_for_mw.clone(),
                    origins: origins.clone(),
                    ingress,
                    socket: CancellationToken::new(),
                    principal: Arc::new(Mutex::new(None)),
                };
                req.extensions_mut().insert(channel);
                async move { next.run(req).await }
            }))
            .with_state(app.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let server_base = format!("http://{addr}");
        let base = format!("{server_base}/api/workspaces/{}/integrations", h.ws_id);

        // Pair a browser device via the real pairing endpoints.
        let issue_payload = if ingress {
            axum::body::Bytes::new()
        } else {
            axum::body::Bytes::from(format!(r#"{{"origin":"{origin}"}}"#))
        };
        let issued = devices::issue(State(app.clone()), issue_payload).await;
        assert_eq!(issued.status(), Status::OK);
        let issued_body = axum::body::to_bytes(issued.into_body(), 4096).await.unwrap();
        let link: Value = serde_json::from_slice(&issued_body).unwrap();
        let code = link["url"].as_str().unwrap().strip_prefix(&format!("{origin}/remote-pair#")).unwrap().to_owned();
        let paired = h
            .client
            .post(format!("{server_base}/api/remote-control/pair"))
            .header(header::HOST, host)
            .header(header::ORIGIN, &origin)
            .json(&json!({ "code": code }))
            .send()
            .await
            .unwrap();
        assert_eq!(paired.status(), Status::OK);
        let cookie = paired.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();

        // Unpaired request -> 401 with Cache-Control: no-store.
        let unpaired =
            h.client.get(&base).query(&[("directory", dir.as_str())]).header(header::HOST, host).send().await.unwrap();
        assert_eq!(unpaired.status(), Status::UNAUTHORIZED);
        assert_eq!(unpaired.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));

        // Cross-origin POST -> 403 with Cache-Control: no-store.
        let cross = h
            .client
            .post(format!("{base}/fixture/detach"))
            .query(&[("directory", dir.as_str())])
            .header(header::HOST, host)
            .header(header::COOKIE, &cookie)
            .header(header::ORIGIN, "https://evil.invalid")
            .json(&json!({ "sessionID": "ses_1" }))
            .send()
            .await
            .unwrap();
        assert_eq!(cross.status(), Status::FORBIDDEN);
        assert_eq!(cross.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));

        // Unmatched remote integration subpath -> 404 with Cache-Control: no-store.
        let unmatched_remote = h
            .client
            .get(format!("{base}/fixture/unknown"))
            .query(&[("directory", dir.as_str())])
            .header(header::HOST, host)
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(unmatched_remote.status(), Status::NOT_FOUND);
        assert_eq!(
            unmatched_remote.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        // Paired browser device accesses all 7 routes.
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, host.parse().unwrap());
        headers.insert(header::COOKIE, cookie.parse().unwrap());
        headers.insert(header::ORIGIN, origin.parse().unwrap());

        assert_eq!(
            h.client
                .get(&base)
                .query(&[("directory", dir.as_str())])
                .headers(headers.clone())
                .send()
                .await
                .unwrap()
                .status(),
            Status::OK
        );
        assert_eq!(
            h.client
                .get(format!("{base}/fixture/hosts"))
                .query(&[("directory", dir.as_str())])
                .headers(headers.clone())
                .send()
                .await
                .unwrap()
                .status(),
            Status::OK
        );
        assert_eq!(
            h.client
                .get(format!("{base}/fixture/binding"))
                .query(&[("directory", dir.as_str()), ("sessionID", "ses_1")])
                .headers(headers.clone())
                .send()
                .await
                .unwrap()
                .status(),
            Status::OK
        );
        assert_eq!(
            h.client
                .post(format!("{base}/mail/install"))
                .query(&[("directory", &dir)])
                .headers(headers.clone())
                .json(&json!({ "scope": "project" }))
                .send()
                .await
                .unwrap()
                .status(),
            Status::OK
        );
        assert_eq!(
            h.client
                .post(format!("{base}/fixture/install-host"))
                .query(&[("directory", &dir)])
                .headers(headers.clone())
                .json(&json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            Status::OK
        );
        assert_eq!(
            h.client
                .post(format!("{base}/fixture/attach"))
                .query(&[("directory", &dir)])
                .headers(headers.clone())
                .json(&json!({ "offerID": "offer_fixture", "sessionID": "ses_1" }))
                .send()
                .await
                .unwrap()
                .status(),
            Status::OK
        );
        assert_eq!(
            h.client
                .post(format!("{base}/fixture/detach"))
                .query(&[("directory", &dir)])
                .headers(headers.clone())
                .json(&json!({ "sessionID": "ses_1" }))
                .send()
                .await
                .unwrap()
                .status(),
            Status::OK
        );

        task.abort();
    }
}

#[tokio::test]
async fn session_moved_or_deleted_mid_flow_aborts_before_next_pre_verified_rpc_or_patch() {
    let ws_cases = [
        ("status", false, AttachmentError::Forbidden, vec!["status"]),
        ("hosts", false, AttachmentError::Forbidden, vec!["status", "hosts"]),
        ("attachHost", true, AttachmentError::NotFound, vec!["status", "hosts", "attachHost"]),
    ];

    for (trigger_rpc, delete_session, expected_err, expected_rpcs) in ws_cases {
        let h = Harness::new().await;
        let dir = h.dir();
        h.seed_loaded_fixture().await;
        let ws = h.ws_id.to_string();

        let mock_ref = h.mock.clone();
        h.mock.lock().unwrap().on_rpc = Some(Arc::new(move |_rpc_id, method| {
            if method == trigger_rpc
                && let Some(sess) = mock_ref.lock().unwrap().sessions.get_mut("ses_1")
            {
                if delete_session {
                    sess.missing = true;
                } else {
                    sess.directory = "/elsewhere".into();
                }
            }
        }));

        let err = attachments::attach(&h.app, &ws, "fixture", &dir, "offer_fixture", "ses_1", None).await.unwrap_err();
        assert_eq!(err, expected_err, "mid-flow mutation during {trigger_rpc}");

        let m = h.mock.lock().unwrap();
        let called: Vec<&str> = m.rpc_calls.iter().map(|(_, method, _)| method.as_str()).collect();
        assert_eq!(called, expected_rpcs, "must abort before subsequent pre_verified RPCs after {trigger_rpc}");
        assert!(m.metadata_writes.is_empty(), "must abort before PATCH after {trigger_rpc}");
    }

    // Session moved or deleted during `detachHost` must abort before metadata `PATCH`.
    for (delete_session, expected_err) in [(false, AttachmentError::Forbidden), (true, AttachmentError::NotFound)] {
        let h = Harness::new().await;
        let dir = h.dir();
        h.seed_loaded_fixture().await;
        let ws = h.ws_id.to_string();
        let mock_ref = h.mock.clone();
        h.mock.lock().unwrap().on_rpc = Some(Arc::new(move |_rpc_id, method| {
            if method == "detachHost"
                && let Some(sess) = mock_ref.lock().unwrap().sessions.get_mut("ses_1")
            {
                if delete_session {
                    sess.missing = true;
                } else {
                    sess.directory = "/elsewhere".into();
                }
            }
        }));

        let err = attachments::detach(&h.app, &ws, "fixture", &dir, "ses_1", None).await.unwrap_err();
        assert_eq!(err, expected_err);
        let m = h.mock.lock().unwrap();
        let called: Vec<&str> = m.rpc_calls.iter().map(|(_, method, _)| method.as_str()).collect();
        assert_eq!(called, vec!["detachHost"]);
        assert!(m.metadata_writes.is_empty(), "detach must abort before PATCH when session moved or deleted");
    }
}

#[tokio::test]
async fn audit_prefs_detach_preserves_another_integrations_hint() {
    let h = Harness::new().await;
    h.seed_loaded_fixture().await;
    let hint = json!({"integration": "other", "label": "Other document", "attachedAt": 123});
    h.mock.lock().unwrap().sessions.get_mut("ses_1").unwrap().metadata[INTEGRATION_ATTACHMENT_METADATA_KEY] =
        hint.clone();
    for outcome in ["none", "detached"] {
        h.mock.lock().unwrap().rpc_outputs.insert(
            ("neuralnomads.fixture".into(), "detachHost".into()),
            (Status::OK, json!({"output": {"outcome": outcome}})),
        );
        let reply =
            attachments::detach(&h.app, &h.ws_id.to_string(), "fixture", &h.dir(), "ses_1", None).await.unwrap();
        assert_eq!(reply.outcome, outcome);
        let mock = h.mock.lock().unwrap();
        assert_eq!(mock.sessions["ses_1"].metadata[INTEGRATION_ATTACHMENT_METADATA_KEY], hint);
        assert!(mock.metadata_writes.is_empty());
    }
}

#[tokio::test]
async fn attach_and_detach_avoid_redundant_back_to_back_session_reads() {
    let h = Harness::new().await;
    let dir = h.dir();
    h.seed_loaded_fixture().await;
    let ws = h.ws_id.to_string();

    h.mock.lock().unwrap().session_gets.clear();
    let attached = attachments::attach(&h.app, &ws, "fixture", &dir, "offer_fixture", "ses_1", None).await.unwrap();
    assert_eq!(attached.outcome, "attached");
    {
        let m = h.mock.lock().unwrap();
        // Pre-status, post-status (reused for hosts), post-hosts (reused for attachHost),
        // post-attachHost (reused for metadata PATCH), and post-PATCH verification = 5 reads.
        assert_eq!(m.session_gets.len(), 5, "unexpected GET /api/session/:id count on attach: {:?}", m.session_gets);
        assert_eq!(m.sessions["ses_1"].metadata["codenomad.other"], "keep");
        assert_eq!(m.sessions["ses_1"].metadata[INTEGRATION_ATTACHMENT_METADATA_KEY]["integration"], "fixture");
    }

    h.mock.lock().unwrap().session_gets.clear();
    let detached = attachments::detach(&h.app, &ws, "fixture", &dir, "ses_1", None).await.unwrap();
    assert_eq!(detached.outcome, "detached");
    {
        let m = h.mock.lock().unwrap();
        // Pre-detachHost, post-detachHost (reused for metadata PATCH), and post-PATCH verification = 3 reads.
        assert_eq!(m.session_gets.len(), 3, "unexpected GET /api/session/:id count on detach: {:?}", m.session_gets);
        assert_eq!(m.sessions["ses_1"].metadata["codenomad.other"], "keep");
        assert!(m.sessions["ses_1"].metadata.get(INTEGRATION_ATTACHMENT_METADATA_KEY).is_none());
    }
}
