use super::{
    bridge, delivery,
    tests::{call_route, fixture},
};
use crate::{auth::Principal, worktrees::fence};
use axum::http::{Method, StatusCode as Status};
use serde_json::json;
use std::{sync::atomic::Ordering, time::Duration};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn reply_idempotency_rejects_conflicting_payload_for_reused_client_message_id() {
    let (app, fake, _opened, server) = fixture().await;
    let principal = Principal(CancellationToken::new());

    // Publish Q1 then Q2 on the same Direct thread.
    let q1 = bridge(
        &app,
        "direct-publish",
        "ses_orion_guard_idem",
        Some(json!({
            "title": "Orion",
            "kind": "question",
            "text": "Proceed with step 1?",
            "sourceRef": { "kind": "visa", "id": "Q1", "version": "v1" },
        })),
    )
    .await
    .unwrap()
    .0;
    let tid = q1["result"]["thread"]["id"].as_str().unwrap().to_owned();
    let q1_id = q1["result"]["message"]["id"].as_str().unwrap().to_owned();

    let q2 = bridge(
        &app,
        "direct-publish",
        "ses_orion_guard_idem",
        Some(json!({
            "threadId": tid,
            "kind": "question",
            "text": "Proceed with step 2?",
            "sourceRef": { "kind": "visa", "id": "Q2", "version": "v1" },
        })),
    )
    .await
    .unwrap()
    .0;
    let q2_id = q2["result"]["message"]["id"].as_str().unwrap().to_owned();

    // 1. Reply "OK" to Q1.
    let q1_body = json!({
        "clientMessageId": "cid-shared-q1",
        "text": "OK",
        "inReplyTo": q1_id,
        "sourceRef": { "kind": "visa", "id": "Q1", "version": "v1" },
    });
    let (status, resp1) = call_route(
        &app,
        Method::POST,
        &format!("/api/direct/threads/{tid}/replies"),
        principal.clone(),
        None,
        Some(q1_body.clone()),
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(resp1["deduplicated"], false);
    assert_eq!(fake.prompts.lock().unwrap().len(), 1);

    // 2. Genuine retry of Q1 (identical text, inReplyTo, sourceRef) deduplicates cleanly.
    let (status_retry, resp_retry) = call_route(
        &app,
        Method::POST,
        &format!("/api/direct/threads/{tid}/replies"),
        principal.clone(),
        None,
        Some(q1_body),
    )
    .await;
    assert_eq!(status_retry, Status::OK);
    assert_eq!(resp_retry["deduplicated"], true);
    assert_eq!(resp_retry["message"]["id"], resp1["message"]["id"]);
    assert_eq!(fake.prompts.lock().unwrap().len(), 1);

    // 3. Reusing Q1's clientMessageId with identical text "OK" for Q2 (different inReplyTo/sourceRef)
    //    must return 409 Conflict instead of silently returning Q1's stored reply.
    let (status_q2_conflict, conflict_body) = call_route(
        &app,
        Method::POST,
        &format!("/api/direct/threads/{tid}/replies"),
        principal.clone(),
        None,
        Some(json!({
            "clientMessageId": "cid-shared-q1",
            "text": "OK",
            "inReplyTo": q2_id,
            "sourceRef": { "kind": "visa", "id": "Q2", "version": "v1" },
        })),
    )
    .await;
    assert_eq!(status_q2_conflict, Status::CONFLICT);
    assert!(conflict_body["error"].as_str().is_some_and(|e| e.contains("clientMessageId")));
    assert_eq!(fake.prompts.lock().unwrap().len(), 1);

    // 4. Reusing Q1's clientMessageId with different text also returns 409 Conflict.
    let (status_text_conflict, _) = call_route(
        &app,
        Method::POST,
        &format!("/api/direct/threads/{tid}/replies"),
        principal.clone(),
        None,
        Some(json!({
            "clientMessageId": "cid-shared-q1",
            "text": "Different text",
            "inReplyTo": q1_id,
            "sourceRef": { "kind": "visa", "id": "Q1", "version": "v1" },
        })),
    )
    .await;
    assert_eq!(status_text_conflict, Status::CONFLICT);

    // 5. Answering Q2 with a fresh clientMessageId succeeds and delivers a second prompt.
    let (status_q2_ok, resp_q2) = call_route(
        &app,
        Method::POST,
        &format!("/api/direct/threads/{tid}/replies"),
        principal,
        None,
        Some(json!({
            "clientMessageId": "cid-fresh-q2",
            "text": "OK",
            "inReplyTo": q2_id,
            "sourceRef": { "kind": "visa", "id": "Q2", "version": "v1" },
        })),
    )
    .await;
    assert_eq!(status_q2_ok, Status::OK);
    assert_eq!(resp_q2["deduplicated"], false);
    assert_eq!(fake.prompts.lock().unwrap().len(), 2);

    server.abort();
}

#[tokio::test]
async fn delivery_acquires_cleanup_and_worktree_guards_and_blocks_concurrent_deletions() {
    let (app, fake, opened, server) = fixture().await;
    let principal = Principal(CancellationToken::new());
    let checkout_key = fence::identity(&fence::checkout_root(&app.scope, &opened));

    let published = bridge(
        &app,
        "direct-publish",
        "ses_orion_guard_fence",
        Some(json!({ "title": "Guards", "kind": "question", "text": "Ready?" })),
    )
    .await
    .unwrap()
    .0;
    let tid = published["result"]["thread"]["id"].as_str().unwrap().to_owned();

    // 1. Pre-held blank-session cleanup guard blocks delivery before PUT /environment or POST /prompt.
    {
        let _cleanup = app.session_cleanup.enter_cleanup("ses_orion_guard_fence").unwrap();
        let (status, resp) = call_route(
            &app,
            Method::POST,
            &format!("/api/direct/threads/{tid}/replies"),
            principal.clone(),
            None,
            Some(json!({ "clientMessageId": "cid-blocked-cleanup", "text": "Blocked by cleanup" })),
        )
        .await;
        assert_eq!(status, Status::OK);
        assert_eq!(resp["message"]["delivery"]["status"], "failed");
        assert!(fake.env_puts.lock().unwrap().is_empty());
        assert!(fake.prompts.lock().unwrap().is_empty());
    }

    // 2. Pre-held worktree deletion fence and reserved deletion root block delivery before PUT /environment or POST /prompt.
    {
        let _wt_block = fence::block(std::slice::from_ref(&checkout_key)).await.unwrap();
        let (status, resp) = call_route(
            &app,
            Method::POST,
            &format!("/api/direct/threads/{tid}/replies"),
            principal.clone(),
            None,
            Some(json!({ "clientMessageId": "cid-blocked-wt", "text": "Blocked by worktree delete" })),
        )
        .await;
        assert_eq!(status, Status::OK);
        assert_eq!(resp["message"]["delivery"]["status"], "failed");
        assert!(fake.env_puts.lock().unwrap().is_empty());
        assert!(fake.prompts.lock().unwrap().is_empty());
    }
    {
        let _deleting_root = fence::reserve_deletion_root(&checkout_key).unwrap();
        let (status, resp) = call_route(
            &app,
            Method::POST,
            &format!("/api/direct/threads/{tid}/replies"),
            principal.clone(),
            None,
            Some(json!({ "clientMessageId": "cid-blocked-root", "text": "Blocked by deletion root" })),
        )
        .await;
        assert_eq!(status, Status::OK);
        assert_eq!(resp["message"]["delivery"]["status"], "failed");
        assert!(fake.env_puts.lock().unwrap().is_empty());
        assert!(fake.prompts.lock().unwrap().is_empty());
    }

    // 3. Pre-held session move reservation blocks delivery before PUT /environment or POST /prompt.
    {
        let _move_block = fence::try_block(&[fence::session("ses_orion_guard_fence")]).unwrap();
        let (status, resp) = call_route(
            &app,
            Method::POST,
            &format!("/api/direct/threads/{tid}/replies"),
            principal.clone(),
            None,
            Some(json!({ "clientMessageId": "cid-blocked-move", "text": "Blocked by session move" })),
        )
        .await;
        assert_eq!(status, Status::OK);
        assert_eq!(resp["message"]["delivery"]["status"], "failed");
        assert!(fake.env_puts.lock().unwrap().is_empty());
        assert!(fake.prompts.lock().unwrap().is_empty());
    }

    // 4. Mid-flight delivery holds both session_cleanup and worktree/session fences across
    //    PUT /environment AND POST /prompt, forcing concurrent deletion to wait and rejecting
    //    concurrent blank-session cleanup or session moves.
    let (env_entered_tx, env_entered_rx) = tokio::sync::oneshot::channel();
    let (env_release_tx, env_release_rx) = tokio::sync::oneshot::channel();
    *fake.env_put_gate.lock().unwrap() = Some((env_entered_tx, env_release_rx));

    let (prompt_entered_tx, prompt_entered_rx) = tokio::sync::oneshot::channel();
    let (prompt_release_tx, prompt_release_rx) = tokio::sync::oneshot::channel();
    *fake.prompt_gate.lock().unwrap() = Some((prompt_entered_tx, prompt_release_rx));

    let app_delivery = app.clone();
    let principal_delivery = principal.clone();
    let tid_delivery = tid.clone();
    let delivery_task = tokio::spawn(async move {
        call_route(
            &app_delivery,
            Method::POST,
            &format!("/api/direct/threads/{tid_delivery}/replies"),
            principal_delivery,
            None,
            Some(json!({ "clientMessageId": "cid-midflight-guards", "text": "Hold fences" })),
        )
        .await
    });

    // Wait deterministically until deliver_reply is inside PUT /environment.
    tokio::time::timeout(Duration::from_secs(5), env_entered_rx).await.unwrap().unwrap();
    assert!(
        app.session_cleanup.enter_cleanup("ses_orion_guard_fence").is_none(),
        "blank-session cleanup must be blocked while deliver_reply is inside PUT /environment"
    );
    assert!(
        fence::try_block(&[fence::session("ses_orion_guard_fence")]).is_none(),
        "session move/evacuation must be blocked while deliver_reply is inside PUT /environment"
    );

    // Start a concurrent worktree deletion drain while deliver_reply is in flight.
    let drain_key = checkout_key.clone();
    let deletion_task = tokio::spawn(async move { fence::block(&[drain_key]).await.unwrap() });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !fence::is_blocked(&checkout_key) {
        assert!(tokio::time::Instant::now() < deadline, "worktree deletion must register blocked root");
        tokio::task::yield_now().await;
    }
    assert!(
        !deletion_task.is_finished(),
        "worktree deletion must wait while deliver_reply holds the mutation fence in PUT /environment"
    );

    // Advance deliver_reply from PUT /environment into POST /prompt; guards must remain held.
    env_release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), prompt_entered_rx).await.unwrap().unwrap();
    assert!(
        app.session_cleanup.enter_cleanup("ses_orion_guard_fence").is_none(),
        "blank-session cleanup must remain blocked during POST /prompt"
    );
    assert!(
        fence::try_block(&[fence::session("ses_orion_guard_fence")]).is_none(),
        "session move must remain blocked during POST /prompt"
    );
    assert!(!deletion_task.is_finished(), "worktree deletion must keep waiting during POST /prompt");

    // Release POST /prompt; delivery finishes and releases both guards so deletion can proceed.
    prompt_release_tx.send(()).unwrap();
    let (status_ok, resp_ok) = tokio::time::timeout(Duration::from_secs(5), delivery_task).await.unwrap().unwrap();
    assert_eq!(status_ok, Status::OK);
    assert_eq!(resp_ok["message"]["delivery"]["status"], "delivered");

    let held_deletion = tokio::time::timeout(Duration::from_secs(5), deletion_task).await.unwrap().unwrap();
    drop(held_deletion);
    assert!(
        app.session_cleanup.enter_cleanup("ses_orion_guard_fence").is_some(),
        "cleanup guard must be released after delivery completes"
    );

    server.abort();
}

#[tokio::test]
async fn delivery_fails_closed_when_session_target_changes_mid_flight() {
    let (app, fake, _opened, server) = fixture().await;
    let principal = Principal(CancellationToken::new());

    let published = bridge(
        &app,
        "direct-publish",
        "ses_orion_guard_drift",
        Some(json!({ "title": "Target drift", "kind": "question", "text": "Confirm?" })),
    )
    .await
    .unwrap()
    .0;
    let tid = published["result"]["thread"]["id"].as_str().unwrap().to_owned();

    // Simulate a replaced session (`time.created` changes after PUT /environment).
    *fake.change_created_at_after_env_put.lock().unwrap() = Some(1_700_000_009_999);

    let (status, resp) = call_route(
        &app,
        Method::POST,
        &format!("/api/direct/threads/{tid}/replies"),
        principal,
        None,
        Some(json!({ "clientMessageId": "cid-target-drift", "text": "Must not deliver" })),
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(resp["message"]["delivery"]["status"], "failed");
    assert_eq!(fake.env_puts.lock().unwrap().len(), 1);
    assert!(fake.prompts.lock().unwrap().is_empty(), "target session identity drift must abort before POST /prompt");

    server.abort();
}

#[tokio::test]
async fn delivery_refuses_deleted_nested_worktree_directory() {
    let (app, fake, opened, server) = fixture().await;
    let principal = Principal(CancellationToken::new());

    let published = bridge(
        &app,
        "direct-publish",
        "ses_orion_guard_deleted",
        Some(json!({ "title": "Deleted worktree", "kind": "question", "text": "Still here?" })),
    )
    .await
    .unwrap()
    .0;
    let tid = published["result"]["thread"]["id"].as_str().unwrap().to_owned();

    // Point the session at a deleted nested worktree path under the opened workspace root.
    let deleted_nested = opened.join(".codenomad").join("worktrees").join("deleted-slug");
    assert!(!deleted_nested.exists());
    *fake.override_session_dir.lock().unwrap() = Some(deleted_nested.to_string_lossy().into_owned());

    let (status, resp) = call_route(
        &app,
        Method::POST,
        &format!("/api/direct/threads/{tid}/replies"),
        principal,
        None,
        Some(json!({ "clientMessageId": "cid-deleted-nested", "text": "Must refuse deleted path" })),
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(resp["message"]["delivery"]["status"], "failed");
    assert!(
        fake.env_puts.lock().unwrap().is_empty(),
        "deleted nested worktree path must be refused before PUT /environment"
    );
    assert!(
        fake.prompts.lock().unwrap().is_empty(),
        "deleted nested worktree path must be refused before POST /prompt"
    );

    server.abort();
}

#[tokio::test]
async fn direct_priority_spoken_framing_and_background_isolation() {
    let (app, fake, _opened, server) = fixture().await;
    let published = bridge(&app, "direct-publish", "ses_orion_a", Some(json!({ "text": "Question" }))).await.unwrap().0;
    let tid = published["result"]["thread"]["id"].as_str().unwrap().to_owned();
    let principal = Principal(CancellationToken::new());
    let path = format!("/api/direct/threads/{tid}/replies?spoken=true");

    for (cid, bg_status) in [("spoken-409", 409u16), ("spoken-500", 500u16)] {
        fake.background_status.store(bg_status, Ordering::SeqCst);
        let (st, body) = call_route(
            &app,
            Method::POST,
            &path,
            principal.clone(),
            None,
            Some(json!({ "clientMessageId": cid, "text": "Status?" })),
        )
        .await;
        assert_eq!(st, Status::OK);
        assert_eq!(body["message"]["delivery"]["status"], "delivered", "background {bg_status} must not fail delivery");
    }
    let prompt_text = fake.prompts.lock().unwrap()[0].body["text"].as_str().unwrap().to_owned();
    assert!(
        prompt_text.starts_with(&format!(
            "[Direct {tid} · reply in Direct first, before continuing · read aloud: a few plain sentences]\n\nStatus?"
        )),
        "unexpected spoken prompt framing: {prompt_text}"
    );
    assert_eq!(fake.backgrounds.lock().unwrap().len(), 2);

    // Non-Direct `send_guarded` callers (e.g. voice conversation / forms / missions) never trigger `/background`.
    let endpoint = app.native.endpoint().unwrap();
    delivery::send_guarded(
        &app,
        &endpoint,
        &principal,
        "ses_orion_a",
        Method::POST,
        "prompt",
        &json!({ "id": "msg_000000000001nonDirect001", "text": "Plain send" }),
        || Ok(()),
    )
    .await
    .unwrap();
    assert_eq!(fake.prompts.lock().unwrap().len(), 3);
    assert_eq!(fake.backgrounds.lock().unwrap().len(), 2);

    server.abort();
}
