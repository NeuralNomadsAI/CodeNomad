use axum::Extension;

use super::*;

#[tokio::test]
async fn remote_control_origin_csrf_method_and_local_auth_guards() {
    let h = Harness::new(false).await;
    let rev_a = rev('a');

    // Local unauthenticated POST -> 401.
    let unauth = h
        .client
        .post(h.url("/session-pruning/preview"))
        .json(&json!({ "sessionID": "ses_remote", "messageID": "m" }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), Status::UNAUTHORIZED);

    // Pair a browser device on a direct HTTPS origin and exercise `auth::remote::admit`.
    let origin = "https://192.168.1.20:4443";
    let host = "192.168.1.20:4443";
    let issued =
        auth::devices::issue(State(h.app.clone()), axum::body::Bytes::from(format!(r#"{{"origin":"{origin}"}}"#)))
            .await;
    assert_eq!(issued.status(), Status::OK);
    let link: Value = serde_json::from_slice(&axum::body::to_bytes(issued.into_body(), 4096).await.unwrap()).unwrap();
    let code = link["url"].as_str().unwrap().strip_prefix(&format!("{origin}/remote-pair#")).unwrap().to_owned();

    let channel = auth::tls::Channel {
        origin: origin.to_owned(),
        origins: Arc::from(vec![origin.to_owned()]),
        ingress: false,
        socket: CancellationToken::new(),
        principal: Arc::new(Mutex::new(None)),
    };
    let remote_router = sessions::routes(CancellationToken::new())
        .merge(auth::remote_routes())
        .layer(from_fn_with_state((h.app.clone(), None), auth::remote::admit))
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

    // Admitted paired browser POST with matching Origin on all 3 pruning routes: verify receipts & RPC count.
    h.mock.lock().unwrap().calls.clear();
    h.mock.lock().unwrap().rpc_output =
        Some(json!({ "status": "preview", "revision": rev_a, "liveMutation": false, "parts": [] }));
    let r = h
        .client
        .post(remote_url("/session-pruning/preview"))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .json(&json!({ "sessionID": "ses_remote", "messageID": "m" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), Status::OK);
    assert_eq!(r.json::<Value>().await.unwrap()["status"], "preview");

    h.mock.lock().unwrap().rpc_output =
        Some(json!({ "status": "pruned", "messageID": "m", "revision": rev_a, "removedCount": 1 }));
    let r = h
        .client
        .post(remote_url("/session-pruning/prune"))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .json(&json!({ "sessionID": "ses_remote", "messageID": "m", "revision": rev_a, "indexes": [0] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), Status::OK);
    assert_eq!(r.json::<Value>().await.unwrap()["status"], "pruned");

    h.mock.lock().unwrap().rpc_output = Some(json!({
        "results": [{ "messageID": "m", "result": { "status": "pruned", "messageID": "m", "revision": rev_a, "removedCount": 1 } }]
    }));
    let r = h
        .client
        .post(remote_url("/session-history/prune"))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .json(&json!({ "sessionID": "ses_remote", "candidates": [{ "messageID": "m", "revision": rev_a, "toolCount": 1, "reasoningCount": 0 }] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), Status::OK);
    assert_eq!(r.json::<Value>().await.unwrap()["results"][0]["result"]["status"], "pruned");
    assert_eq!(h.mock.lock().unwrap().calls.len(), 3);

    // Missing or foreign Origin -> 403 CSRF rejection.
    for bad_origin in [None, Some("https://evil.example")] {
        let mut req = h
            .client
            .post(remote_url("/session-pruning/prune"))
            .header(header::HOST, host)
            .header(header::COOKIE, &cookie)
            .json(&json!({ "sessionID": "ses_remote", "messageID": "m", "revision": rev_a, "indexes": [0] }));
        if let Some(o) = bad_origin {
            req = req.header(header::ORIGIN, o);
        }
        let r = req.send().await.unwrap();
        assert_eq!(r.status(), Status::FORBIDDEN);
    }

    // Wrong HTTP method (GET) -> 404 from remote catalog.
    for suffix in ["/session-pruning/preview", "/session-pruning/prune", "/session-history/prune"] {
        let r = h
            .client
            .get(remote_url(suffix))
            .header(header::HOST, host)
            .header(header::ORIGIN, origin)
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), Status::NOT_FOUND);
    }

    // Unpaired remote device -> 401.
    let r = h
        .client
        .post(remote_url("/session-pruning/preview"))
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .json(&json!({ "sessionID": "ses_remote", "messageID": "m" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), Status::UNAUTHORIZED);

    remote_task.abort();
}
