use super::*;
use crate::memory;
use axum::middleware::{from_fn, from_fn_with_state};

#[test]
fn remote_memory_server_exception_requires_a_server_device_on_direct_https() {
    let authenticated_server_request = true;
    let direct = false;
    let ingress = true;
    let browser_device = false;
    let server_device = true;

    assert!(!server_memory_allowed(authenticated_server_request, browser_device, direct));
    assert!(server_memory_allowed(authenticated_server_request, server_device, direct));
    assert!(!server_memory_allowed(authenticated_server_request, server_device, ingress));
}

#[tokio::test]
async fn remote_memory_requires_multi_backend_for_browsers_and_preserves_local_and_direct_server_device() {
    let dir = TempDir(crate::shared::test_dir("remote-m2-memory-gate"));
    let direct_host = "192.168.1.41:9898";
    let direct_origin = format!("https://{direct_host}");
    let ingress_host = "remote.example.test";
    let ingress_origin = format!("https://{ingress_host}");

    let direct_devices = devices::open_for_test(&dir.0, direct_origin.clone(), vec![direct_origin.clone()]);
    let direct_app = build_app(&dir.0, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()), direct_devices);
    let ingress_dir = TempDir(crate::shared::test_dir("remote-m2-memory-ingress"));
    let ingress_devices = devices::open_ingress_for_test(&ingress_dir.0, ingress_origin.clone());
    let ingress_app =
        build_app(&ingress_dir.0, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()), ingress_devices);

    // Local router (no remote admit middleware): memory works without a multiBackend opt-in.
    let local_router = memory::routes()
        .layer(from_fn(|mut req: Request, next: Next| async move {
            req.extensions_mut().insert(Principal(CancellationToken::new()));
            next.run(req).await
        }))
        .with_state(direct_app.clone());
    let local_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local_base = format!("http://{}", local_listener.local_addr().unwrap());
    let local_task = tokio::spawn(async move { axum::serve(local_listener, local_router).await.unwrap() });

    // Direct HTTPS remote router.
    let direct_router = auth::remote_routes()
        .merge(memory::routes())
        .merge(settings::routes())
        .layer(from_fn_with_state((direct_app.clone(), None), admit))
        .layer(from_fn(per_request_channel(direct_origin.clone(), Arc::from(vec![direct_origin.clone()]), false)))
        .with_state(direct_app.clone());
    let direct_http = hyper_util::service::TowerToHyperService::new(direct_router.clone());
    let direct_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let direct_base = format!("http://{}", direct_listener.local_addr().unwrap());
    let direct_task = tokio::spawn(async move { axum::serve(direct_listener, direct_router).await.unwrap() });

    // Ingress remote router.
    let ingress_router = auth::remote_routes()
        .merge(memory::routes())
        .layer(from_fn_with_state((ingress_app.clone(), None), admit))
        .layer(from_fn(per_request_channel(ingress_origin.clone(), Arc::from(vec![ingress_origin.clone()]), true)))
        .with_state(ingress_app.clone());
    let ingress_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ingress_base = format!("http://{}", ingress_listener.local_addr().unwrap());
    let ingress_task = tokio::spawn(async move { axum::serve(ingress_listener, ingress_router).await.unwrap() });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let direct_browser = pair_browser(&client, &direct_app, &direct_base, direct_host, &direct_origin, false).await;
    let direct_server =
        pair_server_device(&client, &direct_app, &direct_base, direct_host, &direct_origin, false).await;
    let ingress_browser = pair_browser(&client, &ingress_app, &ingress_base, ingress_host, &ingress_origin, true).await;
    let ingress_server =
        pair_server_device(&client, &ingress_app, &ingress_base, ingress_host, &ingress_origin, true).await;

    // Exercise the HTTP middleware in process with fixture registry entries.
    {
        use hyper::service::Service;
        let request = axum::http::Request::builder()
            .uri("/api/memory/settings")
            .header(header::HOST, direct_host)
            .header(header::COOKIE, &direct_browser)
            .header("x-codenomad-server-request", "1")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(direct_http.call(request).await.unwrap().status(), Status::NOT_FOUND);
    }

    // 1. Local access works without a multiBackend opt-in.
    assert_eq!(client.get(format!("{local_base}/api/memory/settings")).send().await.unwrap().status(), Status::OK);
    assert_eq!(
        client
            .post(format!("{local_base}/api/memory"))
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::OK
    );

    // 2. Without a multiBackend opt-in, paired browsers get 404 on direct HTTPS and ingress.
    for (label, base, host, origin, cookie) in [
        ("direct-browser-off", &direct_base, direct_host, &direct_origin, &direct_browser),
        ("ingress-browser-off", &ingress_base, ingress_host, &ingress_origin, &ingress_browser),
    ] {
        for (method, path, body) in [
            (Method::GET, "/api/memory/settings", None),
            (Method::HEAD, "/api/memory/settings", None),
            (Method::PUT, "/api/memory/settings", Some(json!({"enabled": true}))),
            (Method::POST, "/api/memory", Some(json!({"operation": {"action": "list", "scope": "global"}}))),
            (Method::GET, "/api/memory/extra", None),
        ] {
            let mut req = client
                .request(method.clone(), format!("{base}{path}"))
                .header(header::HOST, host)
                .header(header::ORIGIN, origin)
                .header(header::COOKIE, cookie);
            if let Some(body) = body {
                req = req.json(&body);
            }
            assert_eq!(req.send().await.unwrap().status(), Status::NOT_FOUND, "{label} {method} {path}");
        }
    }

    // 2b. Refusal ordering parity (TS gate.ts):
    //     - Ingress browser POST /api/memory without Origin returns 403 even when multiBackend is off.
    //     - Ingress unauthenticated server-header POST /api/memory without Origin returns 403 (not 404).
    //     - Direct HTTPS unauthenticated server-device on an unlisted memory method returns 401 (paired gets 404).
    assert_eq!(
        client
            .post(format!("{ingress_base}/api/memory"))
            .header(header::HOST, ingress_host)
            .header(header::COOKIE, &ingress_browser)
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::FORBIDDEN
    );
    assert_eq!(
        client
            .post(format!("{ingress_base}/api/memory"))
            .header(header::HOST, ingress_host)
            .header("x-codenomad-server-request", "1")
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::FORBIDDEN
    );
    assert_eq!(
        client
            .delete(format!("{direct_base}/api/memory"))
            .header(header::HOST, direct_host)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap()
            .status(),
        Status::UNAUTHORIZED
    );
    assert_eq!(
        client
            .delete(format!("{direct_base}/api/memory"))
            .header(header::HOST, direct_host)
            .header(header::COOKIE, &direct_server)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );

    // 3. Server-device on direct HTTPS retains authenticated memory transport; ingress stays 404.
    let direct_server_request = |method, path: &str| {
        client
            .request(method, format!("{direct_base}{path}"))
            .header(header::HOST, direct_host)
            .header(header::COOKIE, &direct_server)
            .header("x-codenomad-server-request", "1")
    };
    for method in [Method::GET, Method::HEAD] {
        assert_eq!(direct_server_request(method, "/api/memory/settings").send().await.unwrap().status(), Status::OK);
    }
    let updated = direct_server_request(Method::PUT, "/api/memory/settings")
        .json(&json!({"enabled": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(updated.status(), Status::OK);
    assert_eq!(updated.json::<Value>().await.unwrap(), json!({"enabled": true}));

    let direct_browser_request = |method, path: &str| {
        client
            .request(method, format!("{direct_base}{path}"))
            .header(header::HOST, direct_host)
            .header(header::ORIGIN, &direct_origin)
            .header(header::COOKIE, &direct_browser)
    };
    // Keep the flag explicitly off while testing the other configuration surface.
    let direct_config = dir.0.join("config.yaml");
    let config = std::fs::read_to_string(&direct_config).unwrap();
    std::fs::write(&direct_config, format!("{config}\nui:\n  settings:\n    multiBackend: false\n")).unwrap();
    let server_owner = "/api/storage/config/server";
    let server_config = direct_server_request(Method::GET, server_owner).send().await.unwrap();
    assert_eq!(server_config.status(), Status::OK);
    assert_eq!(server_config.json::<Value>().await.unwrap()["memoryEnabled"], true);
    let updated =
        direct_server_request(Method::PATCH, server_owner).json(&json!({"memoryEnabled":false})).send().await.unwrap();
    assert_eq!(updated.status(), Status::OK);
    assert_eq!(updated.json::<Value>().await.unwrap()["memoryEnabled"], false);
    let host_only = direct_server_request(Method::PATCH, "/api/storage/config/ui")
        .json(&json!({"settings":{"multiBackend":true}}))
        .send()
        .await
        .unwrap();
    assert_eq!(host_only.status(), Status::FORBIDDEN);
    assert!(!crate::previews::backend::explicitly_enabled(&direct_app));
    for path in [server_owner, "/api/storage/config/server?authoritative=1"] {
        let response = direct_browser_request(Method::GET, path).send().await.unwrap();
        assert_eq!(response.status(), Status::OK);
        assert!(response.json::<Value>().await.unwrap().get("memoryEnabled").is_none());
    }
    for value in [Value::Null, json!(true), json!(false), json!("arbitrary")] {
        let updated = direct_browser_request(Method::PATCH, server_owner)
            .json(&json!({"memoryEnabled": value}))
            .send()
            .await
            .unwrap();
        assert_eq!(updated.status(), Status::FORBIDDEN);
    }
    for method in [Method::GET, Method::HEAD] {
        let denied = direct_browser_request(method, "/api/memory/settings").send().await.unwrap();
        assert_eq!(denied.status(), Status::NOT_FOUND);
    }
    assert_eq!(
        client
            .post(format!("{direct_base}/api/memory"))
            .header(header::HOST, direct_host)
            .header(header::COOKIE, &direct_server)
            .header("x-codenomad-server-request", "1")
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::OK
    );
    assert_eq!(
        client
            .get(format!("{ingress_base}/api/memory/settings"))
            .header(header::HOST, ingress_host)
            .header(header::COOKIE, &ingress_server)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );

    // 4. Enable multiBackend on both hosts: paired browsers are admitted on direct and ingress,
    //    unlisted methods/bogus server headers stay 404, and ingress server-device stays 404.
    for config_root in [&dir.0, &ingress_dir.0] {
        std::fs::write(
            config_root.join("config.yaml"),
            "ui:\n  settings:\n    multiBackend: true\nserver:\n  memoryEnabled: true\n",
        )
        .unwrap();
    }
    let host_only = direct_browser_request(Method::PATCH, "/api/storage/config/ui")
        .json(&json!({"settings": {"multiBackend": null}}))
        .send()
        .await
        .unwrap();
    assert_eq!(host_only.status(), Status::FORBIDDEN);
    let server_config = direct_browser_request(Method::GET, server_owner).send().await.unwrap();
    assert_eq!(server_config.json::<Value>().await.unwrap()["memoryEnabled"], true);
    let config_patch = direct_browser_request(Method::PATCH, server_owner)
        .json(&json!({"memoryEnabled": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(config_patch.status(), Status::OK);
    assert_eq!(config_patch.json::<Value>().await.unwrap()["memoryEnabled"], false);
    let enabled = direct_browser_request(Method::PUT, "/api/memory/settings")
        .json(&json!({"enabled": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(enabled.status(), Status::OK);
    assert_eq!(enabled.json::<Value>().await.unwrap(), json!({"enabled": true}));
    let head = direct_browser_request(Method::HEAD, "/api/memory/settings").send().await.unwrap();
    assert_eq!(head.status(), Status::OK);
    for (label, base, host, origin, cookie) in [
        ("direct-browser-on", &direct_base, direct_host, &direct_origin, &direct_browser),
        ("ingress-browser-on", &ingress_base, ingress_host, &ingress_origin, &ingress_browser),
    ] {
        let get_settings = client
            .get(format!("{base}/api/memory/settings"))
            .header(header::HOST, host)
            .header(header::ORIGIN, origin)
            .header(header::COOKIE, cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(get_settings.status(), Status::OK, "{label} GET /api/memory/settings");
        let list_op = client
            .post(format!("{base}/api/memory"))
            .header(header::HOST, host)
            .header(header::ORIGIN, origin)
            .header(header::COOKIE, cookie)
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap();
        assert_eq!(list_op.status(), Status::OK, "{label} POST /api/memory");
        let bad_method = client
            .delete(format!("{base}/api/memory"))
            .header(header::HOST, host)
            .header(header::ORIGIN, origin)
            .header(header::COOKIE, cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(bad_method.status(), Status::NOT_FOUND, "{label} DELETE /api/memory");
        let bogus_server_header = client
            .get(format!("{base}/api/memory/settings"))
            .header(header::HOST, host)
            .header(header::ORIGIN, origin)
            .header(header::COOKIE, cookie)
            .header("x-codenomad-server-request", "0")
            .send()
            .await
            .unwrap();
        assert_eq!(bogus_server_header.status(), Status::NOT_FOUND, "{label} bogus server header");
    }
    assert_eq!(
        client
            .post(format!("{ingress_base}/api/memory"))
            .header(header::HOST, ingress_host)
            .header(header::COOKIE, &ingress_server)
            .header("x-codenomad-server-request", "1")
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );
    // Unpaired ingress GET /api/memory/settings stays 404 (not 401) even when multiBackend is on.
    assert_eq!(
        client
            .get(format!("{ingress_base}/api/memory/settings"))
            .header(header::HOST, ingress_host)
            .header(header::ORIGIN, &ingress_origin)
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );
    // Paired ingress browser sending valid Origin + x-codenomad-server-request: 1 loses backend UI
    // admission and gets 404 (not 403), matching TS gate.ts:175-198.
    assert_eq!(
        client
            .get(format!("{ingress_base}/api/memory/settings"))
            .header(header::HOST, ingress_host)
            .header(header::ORIGIN, &ingress_origin)
            .header(header::COOKIE, &ingress_browser)
            .header("x-codenomad-server-request", "1")
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );
    assert_eq!(
        client
            .post(format!("{ingress_base}/api/memory"))
            .header(header::HOST, ingress_host)
            .header(header::ORIGIN, &ingress_origin)
            .header(header::COOKIE, &ingress_browser)
            .header("x-codenomad-server-request", "1")
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );
    // Paired ingress mutation with browser metadata (no Origin) + server header stays 403.
    assert_eq!(
        client
            .post(format!("{ingress_base}/api/memory"))
            .header(header::HOST, ingress_host)
            .header("sec-fetch-site", "same-origin")
            .header(header::COOKIE, &ingress_server)
            .header("x-codenomad-server-request", "1")
            .json(&json!({"operation": {"action": "list", "scope": "global"}}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::FORBIDDEN
    );

    local_task.abort();
    direct_task.abort();
    ingress_task.abort();
}
