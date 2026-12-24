use std::process::Command;

use crate::worktrees::fence;

use super::*;

#[tokio::test]
async fn ownership_carrier_guard_fences_and_session_move() {
    let h = Harness::new(true).await;
    let rev_a = rev('a');
    h.seed("ses_guard", &["m"]);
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

    // 2. Unowned session directory -> 403 before anything is read or written.
    let foreign_dir = h.dir.0.join("foreign");
    fs::create_dir_all(&foreign_dir).unwrap();
    h.mock.lock().unwrap().session_dir = foreign_dir.to_string_lossy().into_owned();
    let r = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(r.status(), Status::FORBIDDEN);
    assert_eq!(r.json::<Value>().await.unwrap(), json!({ "error": "Session does not belong to workspace" }));
    assert!(h.mock.lock().unwrap().proofs() == 0);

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
    //    (nothing written) while read-only preview stays available.
    {
        let mut g = h.mock.lock().unwrap();
        g.session_metadata = json!({ "codenomad.schedule-carrier": true });
    }
    let before = h.stored();
    let blocked_prune = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(blocked_prune.status(), Status::OK);
    assert_eq!(blocked_prune.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
    assert_eq!(h.stored(), before);

    let revision = h.revision("ses_guard", "m").await;
    let prune_payload = json!({ "sessionID": "ses_guard", "messageID": "m", "revision": revision, "indexes": [0] });

    {
        let mut g = h.mock.lock().unwrap();
        g.session_metadata = json!({});
        g.session_model = json!({ "providerID": "codenomad-missions-local", "id": "schedule-noop" });
    }
    let blocked_model = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(blocked_model.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
    assert_eq!(h.stored(), before);

    {
        let mut g = h.mock.lock().unwrap();
        g.session_model = json!({ "providerID": "openai", "id": "gpt" });
        g.session_title = "Mission schedule carrier".into();
    }
    let blocked_title = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(blocked_title.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
    assert_eq!(h.stored(), before);

    h.mock.lock().unwrap().session_title = "Ordinary".into();
    let ok_prune = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(ok_prune.json::<Value>().await.unwrap()["status"], "pruned");
    h.mock.lock().unwrap().writes.clear();

    // 6. Active worktree deletion fence (base AND linked worktree checkout) + session reservation return 409.
    let ws_fence = fence::identity(&h.workspace_dir);
    let _blocked = fence::block(&[ws_fence]).await.unwrap();
    for (suffix, body) in [("/session-pruning/preview", &preview_payload), ("/session-pruning/prune", &prune_payload)] {
        let r = h.client.post(h.url(suffix)).json(body).send().await.unwrap();
        assert_eq!(r.status(), Status::CONFLICT);
        assert_eq!(r.json::<Value>().await.unwrap(), json!({ "error": "Worktree deletion is in progress" }));
    }
    assert!(h.mock.lock().unwrap().proofs() == 0);
    drop(_blocked);

    // Session move reservation (`fence::session`) blocks mutating prune with 409 before anything is written.
    let _moving = fence::try_block(&[fence::session("ses_guard")]).unwrap();
    let moving_res = h.client.post(h.url("/session-pruning/prune")).json(&prune_payload).send().await.unwrap();
    assert_eq!(moving_res.status(), Status::CONFLICT);
    assert!(h.mock.lock().unwrap().proofs() == 0);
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
    assert!(h.mock.lock().unwrap().proofs() == 0);
    drop(_linked_blocked);
    h.mock.lock().unwrap().session_dir = h.workspace_dir.to_string_lossy().into_owned();

    // 7. A session that moves before the write, on the 3rd GET, is refused with nothing written; one
    //    that moves during a preview is not answered.
    for (request, at) in [("prune", 3), ("preview", 3)] {
        {
            let mut g = h.mock.lock().unwrap();
            g.session_dir = h.workspace_dir.to_string_lossy().into_owned();
            g.session_gets = 0;
            g.writes.clear();
            g.move_on_get = Some((at, foreign_dir.to_string_lossy().into_owned()));
        }
        let body = if request == "prune" { &prune_payload } else { &preview_payload };
        let moved = h.client.post(h.url(&format!("/session-pruning/{request}"))).json(body).send().await.unwrap();
        assert_eq!(moved.json::<Value>().await.unwrap(), json!({ "status": "blocked", "reason": "unavailable" }));
        if request == "prune" {
            assert!(h.mock.lock().unwrap().proofs() == 0, "nothing may be written for a moved session");
        }
    }

    // 8. A dispatched write holds both the checkout deletion fence and the session fence until it
    //    ends, both after the client leaves and after the route deadline.
    {
        let mut g = h.mock.lock().unwrap();
        g.session_dir = h.workspace_dir.to_string_lossy().into_owned();
        g.move_on_get = None;
        g.pause_write = true;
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
    assert!(futures_util::poll!(&mut deletion).is_pending(), "deletion fence must wait for the write");
    release.notify_one();
    assert!(tokio::time::timeout(Duration::from_secs(5), deletion).await.unwrap().is_ok());

    let ws = h.app.workspace(&h.workspace_id).unwrap();
    let ep = h.app.native.endpoint().unwrap();
    let parsed_direct = super::super::contract::ParsedInput {
        session_id: "ses_guard".into(),
        kind: super::super::contract::Kind::Write(Arc::new(sessions::history::cleanup::Write::Prune {
            message: "m".into(),
            revision: revision.clone(),
            indexes: vec![0],
        })),
    };
    let short_deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
    let principal_direct = auth::Principal(CancellationToken::new());
    let (write_hit, timed_out_err) = {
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
    assert!(write_hit, "the write must have started before the deadline");
    assert!(timed_out_err, "caller must time out at route deadline");
    let deletion_after_timeout = fence::block(&ws_fence_keys);
    tokio::pin!(deletion_after_timeout);
    assert!(
        futures_util::poll!(&mut deletion_after_timeout).is_pending(),
        "deletion fence must stay held past the route deadline until the write ends"
    );
    release.notify_one();
    assert!(tokio::time::timeout(Duration::from_secs(5), deletion_after_timeout).await.unwrap().is_ok());

    // A read-only preview does not hold the deletion fence once its caller left.
    {
        let mut g = h.mock.lock().unwrap();
        g.pause_write = false;
        g.pause_location = true;
    }
    let preview_in_flight = tokio::spawn({
        let client = h.client.clone();
        let url = h.url("/session-pruning/preview");
        let body = preview_payload.clone();
        async move { client.post(url).json(&body).send().await }
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified()).await.unwrap();
    assert!(fence::try_block(&ws_fence_keys).is_none(), "in-flight preview must hold the deletion fence");
    preview_in_flight.abort();
    let _ = preview_in_flight.await;
    assert!(
        tokio::time::timeout(Duration::from_secs(2), fence::block(&ws_fence_keys)).await.unwrap().is_ok(),
        "an aborted preview must release the deletion fence at once"
    );
    release.notify_one();
}

#[tokio::test]
async fn a_cleanup_that_waited_past_its_deadline_deletes_nothing() {
    let h = Harness::new(true).await;
    h.seed("ses_first", &["m1"]);
    h.seed("ses_waiting", &["m2"]);
    let first = h.revision("ses_first", "m1").await;
    let waiting = h.revision("ses_waiting", "m2").await;
    let (started, release) = {
        let mut g = h.mock.lock().unwrap();
        g.pause_write = true;
        (g.rpc_started.clone(), g.rpc_release.clone())
    };
    // The first holds this server's writes while OpenCode is slow to store its proof.
    let holding = tokio::spawn({
        let client = h.client.clone();
        let url = h.url("/session-pruning/prune");
        let body = json!({ "sessionID": "ses_first", "messageID": "m1", "revision": first, "indexes": [0] });
        async move { client.post(url).json(&body).send().await.unwrap().json::<Value>().await.unwrap() }
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified()).await.unwrap();

    let ws = h.app.workspace(&h.workspace_id).unwrap();
    let ep = h.app.native.endpoint().unwrap();
    let parsed = super::super::contract::ParsedInput {
        session_id: "ses_waiting".into(),
        kind: super::super::contract::Kind::Write(Arc::new(sessions::history::cleanup::Write::Prune {
            message: "m2".into(),
            revision: waiting,
            indexes: vec![0],
        })),
    };
    let principal = auth::Principal(CancellationToken::new());
    let deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
    let action = super::super::contract::Action::Prune;
    let second = super::super::execute(&h.app, &principal, &ws, &ep, &parsed, action, Vec::new(), deadline);
    assert!(tokio::time::timeout_at(deadline, second).await.is_err(), "the second must wait for the first");

    release.notify_one();
    assert_eq!(holding.await.unwrap()["status"], "pruned");
    // Its task has ended once nothing holds its session.
    let held = [fence::session("ses_waiting")];
    let ended = fence::block(&held);
    assert!(tokio::time::timeout(Duration::from_secs(5), ended).await.is_ok(), "the second must not write");
    let kept = "SELECT data FROM session_message WHERE id='m2'";
    let kept: String = h.database().query_row(kept, [], |row| row.get(0)).unwrap();
    assert!(kept.contains("thought") && kept.contains("\"tool\""), "{kept}");
}
