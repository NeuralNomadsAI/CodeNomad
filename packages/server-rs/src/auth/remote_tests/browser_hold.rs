use super::*;
use axum::middleware::{from_fn, from_fn_with_state};
use uuid::Uuid;

/// No hold admitted over HTTPS counts as a local view's.
async fn never_local(req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    assert!(req.extensions().get::<auth::BrowserHoldCaller>().is_none_or(|caller| !caller.local));
    next.run(req).await
}

#[tokio::test]
async fn a_paired_device_or_server_holds_a_browser_session_through_its_window() {
    let dir = TempDir(crate::shared::test_dir("remote-browser-hold"));
    let native = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = "192.168.1.40:9898";
    let origin = format!("https://{host}");
    let origins = vec![origin.clone()];
    let devices = devices::open_for_test(&dir.0, origin.clone(), origins.clone());
    let app = build_app(&dir.0, opencode::Native::test_connection(native.local_addr().unwrap()), devices);
    let router = auth::remote_routes()
        .merge(crate::native_browser::routes())
        .layer(from_fn(never_local))
        .layer(from_fn_with_state((app.clone(), None), admit))
        .layer(from_fn(per_request_channel(origin.clone(), Arc::from(origins), false)))
        .with_state(app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server_task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let browser = pair_browser(&client, &app, &base, host, &origin, false).await;
    let server = pair_server_device(&client, &app, &base, host, &origin, false).await;

    let target = json!({"workspaceId":"workspace","sessionId":"session"});
    let hold = format!("{base}{}{}", crate::native_browser::PREFIX, Uuid::new_v4());
    let unpaired = client.put(&hold).header(header::HOST, host).header(header::ORIGIN, &origin).json(&target);
    assert_eq!(unpaired.send().await.unwrap().status(), Status::UNAUTHORIZED);
    // A phone's requests are a paired browser's: its device cookie and the server's origin.
    for (label, cookie, is_server) in [("device", &browser, false), ("server-device", &server, true)] {
        let request = |method: Method, url: &str| {
            let req = client.request(method, url).header(header::HOST, host).header(header::COOKIE, cookie);
            if is_server { req.header("x-codenomad-server-request", "1") } else { req.header(header::ORIGIN, &origin) }
        };
        // A hold is a window's: it brings its channel.
        let borrowed = request(Method::PUT, &hold).json(&target).send().await.unwrap();
        assert_eq!(borrowed.status(), Status::CONFLICT, "{label} hold without a channel");
        let held = request(Method::PUT, &hold).header("x-codenomad-preview-channel", "1").json(&target);
        assert_eq!(held.send().await.unwrap().status(), Status::NO_CONTENT, "{label} hold");
        let stray = json!({"id": Uuid::new_v4(), "reply": {"type":"ok","value":null}});
        let answered = request(Method::POST, &format!("{hold}/channel")).json(&stray).send().await.unwrap();
        assert_eq!(answered.status(), Status::NOT_FOUND, "{label} answer without a request");
        assert!(answered.bytes().await.unwrap().is_empty(), "{label} reached its held window");
        let released = request(Method::DELETE, &hold).send().await.unwrap();
        assert_eq!(released.status(), Status::NO_CONTENT, "{label} release");
    }
    server_task.abort();
}
