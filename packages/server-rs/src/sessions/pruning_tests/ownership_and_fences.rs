use std::process::Command;

use crate::worktrees::fence;

use super::*;

#[tokio::test]
async fn ownership_carrier_guard_fences_plugin_readiness_and_session_move() {
    let h = Harness::new(true).await;
    let rev_a = rev('a');
    let prune_payload = json!({ "sessionID": "ses_guard", "messageID": "m", "revision": rev_a, "indexes": [0] });
    let preview_payload = json!({ "sessionID": "ses_guard", "messageID": "m" });

    // 1. Unknown workspace returns blocked/unavailable (matching TS).
    let missing_ws = h
        .client
        .post(format!("{}/api/workspaces/unknown/session-pruning/preview", h.base))
        .json(&preview_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(missing_ws.status(), Status::OK);
    assert_eq!(missing_ws.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));

    // 2. Unowned session directory -> 403 before plugin readiness or RPC.
    let foreign_dir = h.dir.0.join("foreign");
    fs::create_dir_all(&foreign_dir).unwrap();
    h.mock.lock().unwrap().session_dir = foreign_dir.to_string_lossy().into_owned();
    let r = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(r.status(), Status::FORBIDDEN);
    assert_eq!(r.json::<Value>().await.unwrap(), json!({ "error": "Session does not belong to workspace" }));
    assert_eq!(h.mock.lock().unwrap().plugin_polls, 0);
    assert!(h.mock.lock().unwrap().calls.is_empty());

    // 3. Per-route workspaceID classification:
    //    preview/prune: valid foreign workspaceID -> 403; null or NUL workspaceID -> 200 blocked.
    {
        let mut g = h.mock.lock().unwrap();
        g.session_dir = h.workspace_dir.to_string_lossy().into_owned();
        g.session_workspace_id = Some(json!("foreign-ws"));
    }
    let r = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(r.status(), Status::FORBIDDEN);

    for malformed_ws in [Value::Null, json!("bad\0id"), json!("   ")] {
        h.mock.lock().unwrap().session_workspace_id = Some(malformed_ws);
        let r = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
        assert_eq!(r.status(), Status::OK);
        assert_eq!(r.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
    }
    h.mock.lock().unwrap().session_workspace_id = None;

    // 4. Static schedule carrier markers (metadata, model provider, title) block prune
    //    (0 pruning RPC calls) while read-only preview stays available.
    {
        let mut g = h.mock.lock().unwrap();
        g.session_metadata = json!({ "codenomad.schedule-carrier": true });
        g.rpc_output = Some(json!({ "status": "preview", "revision": rev_a, "liveMutation": false, "parts": [] }));
    }
    let blocked_prune = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(blocked_prune.status(), Status::OK);
    assert_eq!(blocked_prune.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
    assert!(h.mock.lock().unwrap().calls.is_empty());

    let ok_preview = h.client.post(h.url("/session-pruning/preview")).json(&preview_payload).send().await.unwrap();
    assert_eq!(ok_preview.status(), Status::OK);
    assert_eq!(ok_preview.json::<Value>().await.unwrap()["status"], "preview");
    assert_eq!(h.mock.lock().unwrap().calls.len(), 1);

    {
        let mut g = h.mock.lock().unwrap();
        g.calls.clear();
        g.session_metadata = json!({});
        g.session_model = json!({ "providerID": "codenomad-missions-local", "id": "schedule-noop" });
        g.rpc_output = Some(json!({ "status": "pruned", "messageID": "m", "revision": rev_a, "removedCount": 1 }));
    }
    let blocked_model = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(blocked_model.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
    assert!(h.mock.lock().unwrap().calls.is_empty());

    {
        let mut g = h.mock.lock().unwrap();
        g.calls.clear();
        g.session_model = json!({ "providerID": "openai", "id": "gpt" });
        g.session_title = "Mission schedule carrier".into();
    }
    let blocked_title = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(blocked_title.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
    assert!(h.mock.lock().unwrap().calls.is_empty());

    h.mock.lock().unwrap().session_title = "Ordinary".into();
    let ok_prune = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(ok_prune.json::<Value>().await.unwrap()["status"], "pruned");
    h.mock.lock().unwrap().calls.clear();

    // 5. Failed plugin readiness refuses RPC; inactive lifecycle or foreign-endpoint lease also fails closed.
    h.mock.lock().unwrap().plugin_status = "failed".into();
    let failed_plugin = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(failed_plugin.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
    assert!(h.mock.lock().unwrap().calls.is_empty());
    h.mock.lock().unwrap().plugin_status = "active".into();

    // Drop the active lease -> inactive lifecycle must fail closed even though `/api/plugin` is active.
    let mut h = h;
    h._readiness = None;
    let no_lease = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(no_lease.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
    assert!(h.mock.lock().unwrap().calls.is_empty());

    // Lease bound to a different endpoint must fail closed.
    let other_ep = Native::test_connection(h.server_addr).endpoint().unwrap();
    let wrong_ep_guard = bundled_plugins::lifecycle::install_test_readiness_lease(other_ep, h.lease_path.clone());
    let wrong_ep = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(wrong_ep.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
    assert!(h.mock.lock().unwrap().calls.is_empty());
    drop(wrong_ep_guard);

    // Restore valid lease bound to this endpoint; silence follower -> challenge times out (0 RPCs).
    h._readiness = Some(bundled_plugins::lifecycle::install_test_readiness_lease(
        h.app.native.endpoint().unwrap(),
        h.lease_path.clone(),
    ));
    h.follower_enabled.store(false, Relaxed);
    let no_ack = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(no_ack.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
    assert!(h.mock.lock().unwrap().calls.is_empty());
    h.follower_enabled.store(true, Relaxed);

    // 6. Active worktree deletion fence (base AND linked worktree checkout) + session reservation return 409.
    let ws_fence = fence::identity(&h.workspace_dir);
    let _blocked = fence::block(&[ws_fence]).await.unwrap();
    for (suffix, body) in [("/session-pruning/preview", &preview_payload), ("/session-pruning/prune", &prune_payload)] {
        let r = h.client.post(h.url(suffix)).json(body).send().await.unwrap();
        assert_eq!(r.status(), Status::CONFLICT);
        assert_eq!(r.json::<Value>().await.unwrap(), json!({ "error": "Worktree deletion is in progress" }));
    }
    assert!(h.mock.lock().unwrap().calls.is_empty());
    drop(_blocked);

    // Session move reservation (`fence::session`) blocks mutating prune with 409 before RPC.
    let _moving = fence::try_block(&[fence::session("ses_guard")]).unwrap();
    let moving_res = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(moving_res.status(), Status::CONFLICT);
    assert!(h.mock.lock().unwrap().calls.is_empty());
    drop(_moving);

    // Linked worktree checkout blocked while base workspace stays unblocked -> 409 (not 200 blocked).
    let git_ok = Command::new("git").args(["init", "-q"]).current_dir(&h.workspace_dir).status().unwrap().success();
    assert!(git_ok);
    assert!(
        Command::new("git")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=t@e",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "init"
            ])
            .current_dir(&h.workspace_dir)
            .status()
            .unwrap()
            .success()
    );
    let linked_raw = h.dir.0.join("linked-wt");
    assert!(
        Command::new("git")
            .args(["worktree", "add", "-q", "-b", "linked", linked_raw.to_str().unwrap()])
            .current_dir(&h.workspace_dir)
            .status()
            .unwrap()
            .success()
    );
    let linked_dir = dunce::canonicalize(&linked_raw).unwrap();
    {
        let mut g = h.mock.lock().unwrap();
        g.linked_dir = Some(linked_dir.to_string_lossy().into_owned());
        g.session_dir = linked_dir.to_string_lossy().into_owned();
    }
    let linked_fence = fence::identity(&linked_dir);
    let _linked_blocked = fence::block(&[linked_fence]).await.unwrap();
    for (suffix, body) in [
        ("/session-pruning/preview", &preview_payload),
        ("/session-pruning/prune", &prune_payload),
        (
            "/session-history/prune",
            &json!({ "sessionID": "ses_guard", "candidates": [{ "messageID": "m", "revision": rev_a, "toolCount": 1, "reasoningCount": 0 }] }),
        ),
    ] {
        let r = h.client.post(h.url(suffix)).json(body).send().await.unwrap();
        assert_eq!(r.status(), Status::CONFLICT, "blocked linked checkout on {suffix} must return 409");
        assert_eq!(r.json::<Value>().await.unwrap(), json!({ "error": "Worktree deletion is in progress" }));
    }
    assert!(h.mock.lock().unwrap().calls.is_empty());
    drop(_linked_blocked);
    h.mock.lock().unwrap().session_dir = h.workspace_dir.to_string_lossy().into_owned();

    // 7. Session moving during carrier guard (3rd GET, BEFORE RPC) refuses without calling RPC,
    //    and moving after RPC (4th GET) never reports success.
    {
        let mut g = h.mock.lock().unwrap();
        g.calls.clear();
        g.session_gets = 0;
        g.move_on_get = Some((3, foreign_dir.to_string_lossy().into_owned()));
        g.rpc_output = Some(json!({ "status": "pruned", "messageID": "m", "revision": rev_a, "removedCount": 1 }));
    }
    let moved_before_rpc = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(
        moved_before_rpc.json::<Value>().await.unwrap(),
        json!({ "status": "blocked", "reason": "unavailable" })
    );
    assert!(h.mock.lock().unwrap().calls.is_empty(), "must not dispatch RPC if session moved during carrier guard");

    {
        let mut g = h.mock.lock().unwrap();
        g.session_dir = h.workspace_dir.to_string_lossy().into_owned();
        g.session_gets = 0;
        g.move_on_get = Some((4, foreign_dir.to_string_lossy().into_owned()));
    }
    let moved_after_rpc = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(moved_after_rpc.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
    assert_eq!(h.mock.lock().unwrap().calls.len(), 1);

    // 8. Dispatched prune RPC holds both checkout deletion fence and session fence until the native
    //    RPC finishes, both after client disconnect AND after the route deadline expires mid-RPC.
    {
        let mut g = h.mock.lock().unwrap();
        g.session_dir = h.workspace_dir.to_string_lossy().into_owned();
        g.move_on_get = None;
        g.pause_rpc = true;
    }
    let started = h.mock.lock().unwrap().rpc_started.clone();
    let release = h.mock.lock().unwrap().rpc_release.clone();
    let in_flight = tokio::spawn({
        let client = h.client.clone();
        let url = h.url("/session-pruning/prune");
        let body = prune_payload.clone();
        async move { client.post(url).json(&body).send().await }
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified()).await.unwrap();
    assert!(fence::try_block(&[fence::session("ses_guard")]).is_none(), "in-flight prune must hold fence::session");
    in_flight.abort();
    let _ = in_flight.await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let ws_fence_keys = [fence::identity(&h.workspace_dir)];
    let deletion = fence::block(&ws_fence_keys);
    tokio::pin!(deletion);
    assert!(futures_util::poll!(&mut deletion).is_pending(), "deletion fence must wait for dispatched RPC");
    release.notify_one();
    assert!(tokio::time::timeout(Duration::from_secs(2), deletion).await.unwrap().is_ok());

    // Route deadline expiration while a dispatched RPC is suspended must still keep the fence held
    // until the native RPC completes (matching `opencode::proxy_write::forward`).
    let ws = h.app.workspace(&h.workspace_id).unwrap();
    let ep = h.app.native.endpoint().unwrap();
    let parsed_direct = super::super::contract::ParsedInput {
        session_id: "ses_guard".into(),
        rpc_input: prune_payload.clone(),
        kind: super::super::contract::ParsedKind::Prune { message_id: "m".into(), expected_removed: 1 },
    };
    let short_deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
    let principal_direct = auth::Principal(CancellationToken::new());
    let (rpc_hit, timed_out_err) = {
        let timed_out_exec = tokio::time::timeout_at(
            short_deadline,
            super::super::execute(
                &h.app,
                &principal_direct,
                &ws,
                &ep,
                &parsed_direct,
                super::super::contract::Action::Prune,
                Vec::new(),
                short_deadline,
            ),
        );
        tokio::pin!(timed_out_exec);
        let wait_started = started.notified();
        tokio::pin!(wait_started);
        let mut hit = false;
        let res = loop {
            tokio::select! {
                _ = &mut wait_started, if !hit => { hit = true; }
                res = &mut timed_out_exec => break res,
            }
        };
        (hit, res.is_err())
    };
    assert!(rpc_hit, "prune RPC must have been dispatched before deadline fired");
    assert!(timed_out_err, "caller must time out at route deadline");
    let deletion_after_timeout = fence::block(&ws_fence_keys);
    tokio::pin!(deletion_after_timeout);
    assert!(
        futures_util::poll!(&mut deletion_after_timeout).is_pending(),
        "deletion fence must stay held past route deadline until suspended RPC finishes"
    );
    release.notify_one();
    assert!(tokio::time::timeout(Duration::from_secs(2), deletion_after_timeout).await.unwrap().is_ok());

    // Read-only preview must NOT hold the worktree deletion fence past client disconnect.
    let preview_in_flight = tokio::spawn({
        let client = h.client.clone();
        let url = h.url("/session-pruning/preview");
        let body = preview_payload.clone();
        async move { client.post(url).json(&body).send().await }
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified()).await.unwrap();
    preview_in_flight.abort();
    let _ = preview_in_flight.await;
    assert!(
        tokio::time::timeout(Duration::from_secs(2), fence::block(&ws_fence_keys)).await.unwrap().is_ok(),
        "aborted read-only preview must release deletion fence immediately while mock RPC is still paused"
    );
    release.notify_one();
}
