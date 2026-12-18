use std::time::Instant;

use super::*;

#[tokio::test]
async fn background_shells_filter_list_and_guard_output_and_delete() {
    let h = make_harness("p95-shells").await;
    let enc_root = percent_encoding::utf8_percent_encode(&h.root.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
        .to_string();
    let enc_foreign =
        percent_encoding::utf8_percent_encode(&h.foreign.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
            .to_string();

    // List filters out foreign shells while retaining root & linked worktree shells.
    let (status, list) =
        send_proxy(&h, Method::GET, &format!("/api/shell?location%5Bdirectory%5D={enc_root}"), None).await;
    assert_eq!(status, Status::OK);
    let ids: Vec<&str> = list["data"].as_array().unwrap().iter().filter_map(|s| s["id"].as_str()).collect();
    assert_eq!(ids, vec!["sh_owned", "sh_linked", "sh_foreign_session_in_root", "sh_foreign_ws_session"]);

    // Session-owned shell running in a foreign/temp cwd is authorized via metadata.sessionID.
    let (status, out) = send_proxy(
        &h,
        Method::GET,
        &format!("/api/shell/sh_session_tmp/output?location%5Bdirectory%5D={enc_root}&cursor=0"),
        None,
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(out["data"]["output"], "server ready\n");

    // Foreign-session shell whose cwd happens to be inside this workspace is forbidden (prevents cross-workspace leak).
    let (status, _) = send_proxy(
        &h,
        Method::GET,
        &format!("/api/shell/sh_foreign_session_in_root/output?location%5Bdirectory%5D={enc_root}"),
        None,
    )
    .await;
    assert_eq!(status, Status::FORBIDDEN);
    let (status, _) = send_proxy(
        &h,
        Method::DELETE,
        &format!("/api/shell/sh_foreign_session_in_root?location%5Bdirectory%5D={enc_root}"),
        None,
    )
    .await;
    assert_eq!(status, Status::FORBIDDEN);

    // Foreign location query is forbidden.
    let (status, _) =
        send_proxy(&h, Method::GET, &format!("/api/shell?location%5Bdirectory%5D={enc_foreign}"), None).await;
    assert_eq!(status, Status::FORBIDDEN);

    // Owned shell output forwards cursor and limit.
    let (status, out) = send_proxy(
        &h,
        Method::GET,
        &format!("/api/shell/sh_owned/output?location%5Bdirectory%5D={enc_root}&cursor=0&limit=1048576"),
        None,
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(out["data"]["output"], "server ready\n");
    assert_eq!(out["data"]["cursor"], 13);

    // Foreign shell output & delete are forbidden; missing shell returns 404.
    let (status, _) =
        send_proxy(&h, Method::GET, &format!("/api/shell/sh_foreign/output?location%5Bdirectory%5D={enc_root}"), None)
            .await;
    assert_eq!(status, Status::FORBIDDEN);

    let (status, _) =
        send_proxy(&h, Method::DELETE, &format!("/api/shell/sh_foreign?location%5Bdirectory%5D={enc_root}"), None)
            .await;
    assert_eq!(status, Status::FORBIDDEN);

    let (status, _) =
        send_proxy(&h, Method::GET, &format!("/api/shell/sh_missing/output?location%5Bdirectory%5D={enc_root}"), None)
            .await;
    assert_eq!(status, Status::NOT_FOUND);

    // Non-ShellNotFoundError 404 from upstream maps to 502 Bad Gateway (matches TS isShellNotFoundError).
    let (status, _) = send_proxy(
        &h,
        Method::GET,
        &format!("/api/shell/sh_untagged_404/output?location%5Bdirectory%5D={enc_root}"),
        None,
    )
    .await;
    assert_eq!(status, Status::BAD_GATEWAY);

    // Owned shell delete succeeds when not fenced, and returns 409 under worktree deletion fence.
    let (status, _) =
        send_proxy(&h, Method::DELETE, &format!("/api/shell/sh_owned?location%5Bdirectory%5D={enc_root}"), None).await;
    assert_eq!(status, Status::NO_CONTENT);

    let key = fence::identity(&h.root);
    let _delete_guard = fence::block(std::slice::from_ref(&key)).await.unwrap();
    let (status, _) =
        send_proxy(&h, Method::DELETE, &format!("/api/shell/sh_owned?location%5Bdirectory%5D={enc_root}"), None).await;
    assert_eq!(status, Status::CONFLICT);
    // Session-owned shell in foreign cwd is still fenced by its session's owner worktree.
    let (status, _) =
        send_proxy(&h, Method::DELETE, &format!("/api/shell/sh_session_tmp?location%5Bdirectory%5D={enc_root}"), None)
            .await;
    assert_eq!(status, Status::CONFLICT);
}

#[tokio::test]
async fn workspace_background_shells_inventory_intersects_jobs_and_authorizes_sessions() {
    let h = make_harness("p95-bg-inventory").await;
    let enc_root = percent_encoding::utf8_percent_encode(&h.root.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
        .to_string();
    let enc_foreign =
        percent_encoding::utf8_percent_encode(&h.foreign.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
            .to_string();

    let router = crate::opencode_proxy::routes()
        .layer(axum::Extension(Principal(CancellationToken::new())))
        .with_state(h.app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let send_inv = |path: String| {
        let client = client.clone();
        async move {
            let resp = client.get(format!("http://{addr}{path}")).send().await.unwrap();
            let status = resp.status();
            let cache_control =
                resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()).map(str::to_owned);
            let bytes = resp.bytes().await.unwrap();
            let body = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
            (status, cache_control, body)
        }
    };

    // Valid inventory returns only running background shells owned by workspace (direct cwd or session owner),
    // excluding foreground shells (sh_linked) and foreign-session shells whose cwd is in root.
    let (status, cc, body) =
        send_inv(format!("/api/workspaces/{}/background-shells?directory={enc_root}", h.ws_id)).await;
    assert_eq!(status, Status::OK);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(body["location"]["directory"], h.root.to_string_lossy().as_ref());
    let ids: Vec<&str> = body["data"].as_array().unwrap().iter().filter_map(|s| s["id"].as_str()).collect();
    assert_eq!(ids, vec!["sh_owned", "sh_session_tmp"]);
    assert_eq!(body["data"][0]["metadata"]["sessionID"], "ses_p95_owned");
    assert_eq!(body["data"][1]["metadata"]["sessionID"], "ses_p95_owned");

    // Missing or extra query parameters fail with 400.
    let (status, cc, _) = send_inv(format!("/api/workspaces/{}/background-shells", h.ws_id)).await;
    assert_eq!(status, Status::BAD_REQUEST);
    assert_eq!(cc.as_deref(), Some("no-store"));
    let (status, _, _) =
        send_inv(format!("/api/workspaces/{}/background-shells?directory={enc_root}&extra=1", h.ws_id)).await;
    assert_eq!(status, Status::BAD_REQUEST);

    // Foreign directory is rejected with 403 before touching native endpoints.
    let before = h.native.calls.lock().unwrap().len();
    let (status, cc, _) =
        send_inv(format!("/api/workspaces/{}/background-shells?directory={enc_foreign}", h.ws_id)).await;
    assert_eq!(status, Status::FORBIDDEN);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(h.native.calls.lock().unwrap().len(), before);

    // Missing job capability fails closed with 502 (never falls back to foreground shells).
    h.native.fail_jobs.store(true, Ordering::SeqCst);
    let (status, cc, _) = send_inv(format!("/api/workspaces/{}/background-shells?directory={enc_root}", h.ws_id)).await;
    assert_eq!(status, Status::BAD_GATEWAY);
    assert_eq!(cc.as_deref(), Some("no-store"));

    server.abort();
}

#[tokio::test]
async fn workspace_background_shells_inventory_deduplicates_session_lookups() {
    let h = make_harness("p95-bg-inventory-dedup").await;
    h.native.extra_owned_shells.store(18, Ordering::SeqCst);
    h.native.session_delay_ms.store(5, Ordering::SeqCst);
    let enc_root = percent_encoding::utf8_percent_encode(&h.root.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
        .to_string();

    let router = crate::opencode_proxy::routes()
        .layer(axum::Extension(Principal(CancellationToken::new())))
        .with_state(h.app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Run two consecutive inventory requests: each deduplicates within its own request
    // (1 lookup per distinct session: owned, repeated foreign, repeated missing-directory)
    // and never caches session or worktree ownership across requests.
    for round in 1..=2 {
        h.native.session_lookups.lock().unwrap().clear();
        let started = Instant::now();
        let resp = client
            .get(format!("http://{addr}/api/workspaces/{}/background-shells?directory={enc_root}", h.ws_id))
            .send()
            .await
            .unwrap();
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(resp.status(), Status::OK);
        let body: Value = resp.json().await.unwrap();
        let ids: Vec<&str> = body["data"].as_array().unwrap().iter().filter_map(|s| s["id"].as_str()).collect();
        assert_eq!(ids.len(), 20);
        for excluded in [
            "sh_foreign",
            "sh_foreign_session_in_root",
            "sh_foreign_session_dup",
            "sh_no_dir_a",
            "sh_no_dir_b",
            "sh_linked",
        ] {
            assert!(!ids.contains(&excluded), "round {round}: excluded shell {excluded} leaked into inventory");
        }
        let lookups = h.native.session_lookups.lock().unwrap().clone();
        let owned_lookups = lookups.iter().filter(|id| id.as_str() == "ses_p95_owned").count();
        let foreign_lookups = lookups.iter().filter(|id| id.as_str() == "ses_p95_foreign").count();
        let no_dir_lookups = lookups.iter().filter(|id| id.as_str() == "ses_p95_no_dir").count();
        eprintln!(
            "bg-shells inventory round {round} (20 owned + 2 foreign + 2 no-dir shells, 5ms/session): elapsed={elapsed_ms:.1}ms, owned={owned_lookups}, foreign={foreign_lookups}, no_dir={no_dir_lookups}"
        );
        assert_eq!(owned_lookups, 1, "round {round}: expected 1 lookup for ses_p95_owned, got {owned_lookups}");
        assert_eq!(foreign_lookups, 1, "round {round}: expected 1 lookup for ses_p95_foreign, got {foreign_lookups}");
        assert_eq!(no_dir_lookups, 1, "round {round}: expected 1 lookup for ses_p95_no_dir, got {no_dir_lookups}");
    }

    // Direct GET /api/shell proxy deduplicates repeated cwd checks while excluding foreign cwds.
    let (shell_status, shell_body) =
        send_proxy(&h, Method::GET, &format!("/api/shell?location%5Bdirectory%5D={enc_root}"), None).await;
    assert_eq!(shell_status, Status::OK);
    let shell_ids: Vec<&str> = shell_body["data"].as_array().unwrap().iter().filter_map(|s| s["id"].as_str()).collect();
    assert!(shell_ids.contains(&"sh_owned"));
    assert!(shell_ids.contains(&"sh_linked"));
    assert!(shell_ids.contains(&"sh_extra_0"));
    assert!(shell_ids.contains(&"sh_extra_17"));
    assert!(!shell_ids.contains(&"sh_foreign"), "foreign cwd shell must be filtered out of GET /api/shell");
    assert!(!shell_ids.contains(&"sh_session_tmp"), "foreign cwd shell must be filtered out of GET /api/shell");

    server.abort();
}
