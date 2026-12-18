use super::*;

#[tokio::test]
async fn codex_usage_shares_one_provider_read_between_owned_sessions_with_the_same_credential() {
    let _git = crate::git::test_git_serial().await;
    let account_a = codex_entry("one", true, "default");
    let h = setup_harness("openai", "openai", vec![account_a.clone()]).await;
    {
        let mut s = h.state.lock().unwrap();
        s.quota_delay = Duration::from_millis(730);
        s.quota_responses.insert("acct-one".into(), (200, codex_usage_payload(12.0, 3_600_000)));
        s.quota_responses.insert("acct-two".into(), (200, codex_usage_payload(81.0, 3_600_000)));
    }
    let read = |session| {
        let uri = format!("/api/usage/openai?instanceId={}&sessionId={session}&modelId=model-1", h.workspace_id);
        let app = h.app.clone();
        let principal = h.principal.clone();
        async move { send_route(app, principal, Method::GET, &uri, None).await }
    };
    let start = std::time::Instant::now();
    let (first, second) = tokio::join!(read("ses_one"), read("ses_two"));
    let concurrent = start.elapsed();
    let start = std::time::Instant::now();
    let third = read("ses_three").await;
    eprintln!("Codex concurrent cold pair: {concurrent:?}; next owned conversation: {:?}", start.elapsed());
    for (status, cache, body) in [first, second, third] {
        assert_eq!(status, Status::OK);
        assert_eq!(cache, "no-store");
        assert_eq!(body["windows"]["5h"]["usedPercent"], 12.0);
    }
    assert_eq!(h.state.lock().unwrap().quota_calls, ["acct-one"]);

    {
        let mut s = h.state.lock().unwrap();
        s.quota_delay = Duration::ZERO;
        s.order = vec!["two".into()];
        s.entries = vec![codex_entry("two", true, "default")];
    }
    let (status, _, body) = read("ses_one").await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["windows"]["5h"]["usedPercent"], 81.0);
    assert_eq!(h.state.lock().unwrap().quota_calls, ["acct-one", "acct-two"]);

    {
        let mut s = h.state.lock().unwrap();
        s.order = vec!["one".into()];
        s.entries = vec![account_a];
        s.quota_responses.insert("acct-one".into(), (200, codex_usage_payload(25.0, 3_600_000)));
    }
    let (status, _, body) = read("ses_one").await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["windows"]["5h"]["usedPercent"], 25.0);
    assert_eq!(h.state.lock().unwrap().quota_calls, ["acct-one", "acct-two", "acct-one"]);
}

#[tokio::test]
async fn codex_cold_read_cannot_publish_across_an_observed_revocation() {
    let _git = crate::git::test_git_serial().await;
    let h = setup_harness("openai", "openai", vec![codex_entry("one", true, "default")]).await;
    let captured = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    {
        let mut s = h.state.lock().unwrap();
        s.credential_hold = Some((2, captured.clone(), release.clone()));
        s.quota_responses.insert("acct-one".into(), (200, codex_usage_payload(12.0, 3_600_000)));
    }
    let read = |session| {
        let uri = format!("/api/usage/openai?instanceId={}&sessionId={session}", h.workspace_id);
        let app = h.app.clone();
        let principal = h.principal.clone();
        async move { send_route(app, principal, Method::GET, &uri, None).await }
    };
    let first = tokio::spawn(read("ses_one"));
    tokio::time::timeout(Duration::from_secs(5), captured.notified()).await.unwrap();
    h.state.lock().unwrap().integration = "other".into();
    let (_, _, revoked) = read("ses_two").await;
    assert_eq!(revoked["ok"], false);
    release.notify_one();
    let (_, _, obsolete) = first.await.unwrap();
    assert_eq!(obsolete["ok"], false);
    assert_eq!(obsolete["windows"], json!({}));
}

#[tokio::test]
async fn antigravity_plugin_usage_relays_the_owned_location_and_projects_the_snapshot() {
    let _git = crate::git::test_git_serial().await;
    let h = setup_harness("agy-agent", "agy-agent", vec![]).await;
    h.state.lock().unwrap().plugin_response = Some((
        Status::OK,
        json!({"output":{
            "providerName":" Antigravity Agent ", "configured":true, "ok":true, "fetchedAt":1795478400000_u64,
            "windows":{
                "5h":{"usedPercent":1.005,"windowSeconds":18000,"resetAt":1795496400000_u64},
                "weekly":{"remainingPercent":97.65,"windowSeconds":604800}
            }
        }}),
    ));
    let uri = format!("/api/usage/agy-agent?instanceId={}&sessionId=session&modelId=gemini-neon", h.workspace_id);
    let (status, cache, body) = send_route(h.app.clone(), h.principal.clone(), Method::GET, &uri, None).await;
    assert_eq!(status, Status::OK, "{body}");
    assert_eq!(cache, "no-store");
    assert_eq!(
        body,
        json!({
            "requestedProviderId":"agy-agent", "providerId":"agy-agent", "providerName":"Antigravity Agent",
            "modelId":"gemini-neon", "supported":true, "configured":true, "ok":true, "fetchedAt":1795478400000_u64,
            "windows":{
                "5h":{"usedPercent":1.01,"remainingPercent":98.99,"windowSeconds":18000,"resetAt":1795496400000_u64},
                "weekly":{"usedPercent":2.35,"remainingPercent":97.65,"windowSeconds":604800,"resetAt":null}
            }
        })
    );
    let s = h.state.lock().unwrap();
    assert_eq!(s.calls.iter().filter(|call| call.starts_with("POST /api/rpc/")).count(), 1);
    assert!(!s.calls.iter().any(|call| call.contains("/api/credential") || call.contains("/api/provider/")));
}

#[tokio::test]
async fn absence_returns_unsupported_and_builtin_providers_never_dispatch_the_plugin_rpc() {
    let _git = crate::git::test_git_serial().await;
    let h = setup_harness("agy-agent", "agy-agent", vec![]).await;
    let uri = |id| format!("/api/usage/{id}?instanceId={}&sessionId=session&modelId=gemini-neon", h.workspace_id);
    for missing in [
        None,
        Some((
            Status::BAD_REQUEST,
            json!({
                "_tag":"RpcError", "type":"rpc.method_not_found", "message":"not installed"
            }),
        )),
    ] {
        h.state.lock().unwrap().plugin_response = missing;
        let (status, _, body) =
            send_route(h.app.clone(), h.principal.clone(), Method::GET, &uri("agy-agent"), None).await;
        assert_eq!(status, Status::OK, "{body}");
        assert_eq!(body["supported"], false);
        assert_eq!(body["ok"], false);
        assert_eq!(body["windows"], json!({}));
    }
    h.state.lock().unwrap().calls.clear();
    let (status, _, body) = send_route(h.app.clone(), h.principal.clone(), Method::GET, &uri("openrouter"), None).await;
    assert_eq!(status, Status::OK, "{body}");
    assert_eq!(body["supported"], true);
    assert_eq!(body["providerId"], "openrouter");
    let calls = &h.state.lock().unwrap().calls;
    assert!(!calls.iter().any(|call| call.starts_with("POST /api/rpc/")));
    assert!(calls.iter().any(|call| call == "GET /api/credential"));
}
