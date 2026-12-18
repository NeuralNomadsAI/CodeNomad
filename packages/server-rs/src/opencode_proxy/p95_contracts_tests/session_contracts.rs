use super::*;

#[tokio::test]
async fn agents_catalog_and_switch_enforce_workspace_ownership() {
    let h = make_harness("p95-agents").await;
    let enc_root = percent_encoding::utf8_percent_encode(&h.root.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
        .to_string();
    let enc_foreign =
        percent_encoding::utf8_percent_encode(&h.foreign.to_string_lossy(), percent_encoding::NON_ALPHANUMERIC)
            .to_string();

    let (status, list) =
        send_proxy(&h, Method::GET, &format!("/api/agent?location%5Bdirectory%5D={enc_root}"), None).await;
    assert_eq!(status, Status::OK);
    assert_eq!(list["data"].as_array().unwrap().len(), 2);

    let (status, plan) =
        send_proxy(&h, Method::GET, &format!("/api/agent/plan?location%5Bdirectory%5D={enc_root}"), None).await;
    assert_eq!(status, Status::OK);
    assert_eq!(plan["data"]["id"], "plan");

    let (status, _) =
        send_proxy(&h, Method::GET, &format!("/api/agent?location%5Bdirectory%5D={enc_foreign}"), None).await;
    assert_eq!(status, Status::FORBIDDEN);

    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/agent", Some(json!({"agent": "plan"}))).await;
    assert_eq!(status, Status::NO_CONTENT);

    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_foreign/agent", Some(json!({"agent": "plan"}))).await;
    assert_eq!(status, Status::FORBIDDEN);

    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_carrier/agent", Some(json!({"agent": "plan"}))).await;
    assert_eq!(status, Status::FORBIDDEN);

    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/agent", Some(json!({"agent": "plan", "extra": true})))
            .await;
    assert_eq!(status, Status::NOT_IMPLEMENTED);

    let calls = h.native.calls.lock().unwrap();
    assert!(calls.iter().any(|c| c.method == "POST"
        && c.path == "/api/session/ses_p95_owned/agent"
        && c.query.is_none()
        && serde_json::from_slice::<Value>(&c.body).ok() == Some(json!({"agent": "plan"}))));
}

#[tokio::test]
async fn btw_generate_forwards_owned_without_env_mutation_and_respects_fences() {
    let h = make_harness("p95-btw").await;

    let (status, body) = send_proxy(
        &h,
        Method::POST,
        "/api/session/ses_p95_owned/generate",
        Some(json!({"prompt": "Explain the approach"})),
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["text"], "Answer for: Explain the approach");
    assert_eq!(*h.native.env_mutations.lock().unwrap(), 0, "side generation must not mutate session environment");

    // Foreign session and schedule carrier are rejected.
    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_foreign/generate", Some(json!({"prompt": "test"}))).await;
    assert_eq!(status, Status::FORBIDDEN);

    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_carrier/generate", Some(json!({"prompt": "test"}))).await;
    assert_eq!(status, Status::FORBIDDEN);

    // Generic experimental generate stays forbidden.
    let (status, _) = send_proxy(&h, Method::POST, "/api/experimental/generate", Some(json!({"prompt": "test"}))).await;
    assert_eq!(status, Status::FORBIDDEN);

    // Worktree deletion fence returns 409 Conflict.
    let key = fence::identity(&h.root);
    let _delete_guard = fence::block(std::slice::from_ref(&key)).await.unwrap();
    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/generate", Some(json!({"prompt": "test"}))).await;
    assert_eq!(status, Status::CONFLICT);
}

#[tokio::test]
async fn session_compact_and_experimental_wait_are_guarded_and_fenced() {
    let h = make_harness("p95-compact-wait").await;

    // /compact accepts `{}` (Rune `/compact` and Command Palette), optional `id`/`delivery`,
    // empty body (forwarded as `{}` since compact requestBody is required), and subfolder sessions;
    // OpenCode's 200 JSON payload passes through.
    let (status, body) = send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/compact", Some(json!({}))).await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["data"]["id"], "msg_compact");
    assert_eq!(body["data"]["sessionID"], "ses_p95_owned");

    let (status, body) = send_proxy(
        &h,
        Method::POST,
        "/api/session/ses_p95_owned/compact",
        Some(json!({"id": "msg_c1", "delivery": "queue"})),
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["data"]["sessionID"], "ses_p95_owned");

    let (status, body) = send_proxy(&h, Method::POST, "/api/session/ses_p95_linked/compact", None).await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["data"]["sessionID"], "ses_p95_linked");

    let (status, body) = send_proxy(&h, Method::POST, "/api/session/ses_p95_sub/compact", Some(json!({}))).await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["data"]["sessionID"], "ses_p95_sub");

    // /experimental/session/:id/wait accepts empty body (busy-session revert), `{}`, linked worktrees, and subfolders.
    let (status, _) = send_proxy(&h, Method::POST, "/api/experimental/session/ses_p95_owned/wait", None).await;
    assert_eq!(status, Status::NO_CONTENT);
    let (status, _) =
        send_proxy(&h, Method::POST, "/api/experimental/session/ses_p95_linked/wait", Some(json!({}))).await;
    assert_eq!(status, Status::NO_CONTENT);
    let (status, _) = send_proxy(&h, Method::POST, "/api/experimental/session/ses_p95_sub/wait", None).await;
    assert_eq!(status, Status::NO_CONTENT);

    let calls = h.native.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 7);
    assert_eq!(calls[0].path, "/api/session/ses_p95_owned/compact");
    assert_eq!(calls[0].body, b"{}");
    assert_eq!(calls[1].path, "/api/session/ses_p95_owned/compact");
    assert_eq!(serde_json::from_slice::<Value>(&calls[1].body).unwrap(), json!({"id": "msg_c1", "delivery": "queue"}));
    assert_eq!(calls[2].path, "/api/session/ses_p95_linked/compact");
    assert_eq!(calls[2].body, b"{}");
    assert_eq!(calls[3].path, "/api/session/ses_p95_sub/compact");
    assert_eq!(calls[3].body, b"{}");
    assert_eq!(calls[4].path, "/api/experimental/session/ses_p95_owned/wait");
    assert!(calls[4].body.is_empty());
    assert_eq!(calls[5].path, "/api/experimental/session/ses_p95_linked/wait");
    assert_eq!(calls[5].body, b"{}");
    assert_eq!(calls[6].path, "/api/experimental/session/ses_p95_sub/wait");
    assert!(calls[6].body.is_empty());

    let accepted_calls = calls.len();

    // Unexpected JSON fields are rejected with 501; invalid compact delivery/id returns 400.
    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/compact", Some(json!({"extra": 1}))).await;
    assert_eq!(status, Status::NOT_IMPLEMENTED);
    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/compact", Some(json!({"delivery": "bogus"}))).await;
    assert_eq!(status, Status::BAD_REQUEST);
    let (status, _) =
        send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/compact", Some(json!({"id": "  "}))).await;
    assert_eq!(status, Status::BAD_REQUEST);
    let (status, _) =
        send_proxy(&h, Method::POST, "/api/experimental/session/ses_p95_owned/wait", Some(json!({"extra": 1}))).await;
    assert_eq!(status, Status::NOT_IMPLEMENTED);
    let (status, _) = send_proxy(
        &h,
        Method::POST,
        "/api/experimental/session/ses_p95_owned/wait",
        Some(json!({"delivery": "queue"})),
    )
    .await;
    assert_eq!(status, Status::NOT_IMPLEMENTED);

    // Pseudo-session segments (`active` / `global`) are refused.
    for route in [
        "/api/session/active/compact",
        "/api/session/global/compact",
        "/api/experimental/session/active/wait",
        "/api/experimental/session/global/wait",
    ] {
        let (status, _) = send_proxy(&h, Method::POST, route, None).await;
        assert_eq!(status, Status::NOT_IMPLEMENTED, "expected 501 for pseudo-session route {route}");
    }

    // Foreign sessions and mission schedule carriers are rejected with 403.
    for route in [
        "/api/session/ses_p95_foreign/compact",
        "/api/session/ses_p95_carrier/compact",
        "/api/experimental/session/ses_p95_foreign/wait",
        "/api/experimental/session/ses_p95_carrier/wait",
    ] {
        let (status, _) = send_proxy(&h, Method::POST, route, None).await;
        assert_eq!(status, Status::FORBIDDEN, "expected 403 for {route}");
    }

    // Session cleanup fence returns 409 Conflict for both routes.
    {
        let _cleanup_guard = h.app.session_cleanup.enter_cleanup("ses_p95_owned").unwrap();
        let (status, _) = send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/compact", Some(json!({}))).await;
        assert_eq!(status, Status::CONFLICT);
        let (status, _) = send_proxy(&h, Method::POST, "/api/experimental/session/ses_p95_owned/wait", None).await;
        assert_eq!(status, Status::CONFLICT);
    }

    // Worktree deletion fence returns 409 Conflict for both routes.
    {
        let key = fence::identity(&h.root);
        let _delete_guard = fence::block(std::slice::from_ref(&key)).await.unwrap();
        let (status, _) = send_proxy(&h, Method::POST, "/api/session/ses_p95_owned/compact", Some(json!({}))).await;
        assert_eq!(status, Status::CONFLICT);
        let (status, _) = send_proxy(&h, Method::POST, "/api/experimental/session/ses_p95_owned/wait", None).await;
        assert_eq!(status, Status::CONFLICT);
    }

    // None of the rejected requests reached the upstream daemon.
    assert_eq!(
        h.native.calls.lock().unwrap().len(),
        accepted_calls,
        "rejected compact/wait requests must never reach upstream"
    );
}
