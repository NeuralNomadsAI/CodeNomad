use super::*;

fn add_sibling_workspace(app: &Shared, path: &StdPath) -> Workspace {
    let id = Uuid::new_v4();
    let canon = dunce::canonicalize(path).unwrap();
    let ws = Workspace {
        id,
        request_id: None,
        path: canon.clone(),
        name: None,
        status: "running",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory": canon}),
        temporary: None,
    };
    app.inner.lock().unwrap().workspaces.push(ws.clone());
    ws
}

#[test]
fn adaptive_ttl_backoff_and_event_fresh_scale_within_bounds() {
    assert_eq!(adaptive_ttl(Duration::from_millis(200)), Duration::from_secs(10));
    assert_eq!(adaptive_ttl(Duration::from_secs(3)), Duration::from_secs(36));
    assert_eq!(adaptive_ttl(Duration::from_secs(30)), Duration::from_secs(180));

    assert_eq!(adaptive_retry_backoff(Duration::from_secs(1)), Duration::from_secs(10));
    assert_eq!(adaptive_retry_backoff(Duration::from_secs(8)), Duration::from_secs(32));
    assert_eq!(adaptive_retry_backoff(Duration::from_secs(30)), Duration::from_secs(60));

    assert_eq!(adaptive_event_fresh(Duration::from_secs(10)), Duration::from_secs(4));
    assert_eq!(adaptive_event_fresh(Duration::from_secs(36)), Duration::from_millis(14_400));
    assert_eq!(adaptive_event_fresh(Duration::from_secs(180)), Duration::from_secs(72));
}

#[tokio::test]
async fn shared_repo_scan_coalesces_workspaces_and_reuses_discovery_for_sse() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("inv-repo-shared").await;
    let wt_a = h.add_linked("wt-a").await;
    let ws_a = add_sibling_workspace(&h.app, &wt_a);
    let wt_b = h.add_linked("wt-b").await;
    let ws_b = add_sibling_workspace(&h.app, &wt_b);

    // Emit project invalidation during refresh to confirm sibling workspaces do not ping-pong.
    *h.native.invalidate_on_refresh.lock().unwrap() = Some(h.app.clone());
    h.native.gate.arm();
    let (app1, w1) = (h.app.clone(), h.ws.clone());
    let (app2, w2) = (h.app.clone(), ws_a.clone());
    let (app3, w3) = (h.app.clone(), ws_b.clone());
    let f1 = tokio::spawn(async move { http_read(&app1, &w1, ReadMode::Validated).await });
    h.native.gate.wait_entered().await;
    let f2 = tokio::spawn(async move { http_read(&app2, &w2, ReadMode::Validated).await });
    let f3 = tokio::spawn(async move { http_read(&app3, &w3, ReadMode::Validated).await });
    wait_for("repo waiters coalesced", || {
        h.app
            .linked_events
            .lock()
            .unwrap()
            .repo_scans
            .values()
            .any(|e| e.loading.as_ref().is_some_and(|f| f.waiters() >= 3))
    })
    .await;
    tokio::time::sleep(Duration::from_millis(40)).await;
    h.native.gate.open();

    let r1 = f1.await.unwrap().unwrap();
    let r2 = f2.await.unwrap().unwrap();
    let r3 = f3.await.unwrap().unwrap();
    assert_eq!(r1.snapshot.catalogue().unwrap().trees.len(), 3);
    assert_eq!(r2.snapshot.catalogue().unwrap().trees.len(), 3);
    assert_eq!(r3.snapshot.catalogue().unwrap().trees.len(), 3);
    assert_eq!(h.refreshes(), 1, "concurrent workspaces on one repo must share one refresh");
    assert_eq!(h.gets(), 1, "concurrent workspaces on one repo must share one GET /api/worktree");

    // SSE scan reuses the fresh Discovery shared repo scan with zero extra native GETs/refreshes.
    assert!(
        !h.app.linked_events.lock().unwrap().sse_entries.contains_key(&h.id),
        "HTTP scans must keep sse_entries empty"
    );
    let sse = event_catalogue(&h.app, &h.ws).await.expect("SSE catalogue");
    assert_eq!(sse.trees.len(), 3);
    let sse_b = event_catalogue(&h.app, &ws_b).await.expect("SSE sibling catalogue");
    assert_eq!(sse_b.trees.len(), 3);
    assert_eq!(h.refreshes(), 1);
    assert_eq!(h.gets(), 1);

    // Forgetting one workspace keeps the shared repo scan warm for its sibling.
    forget(&h.app, ws_a.id);
    invalidate_project(&h.app, "other_project");
    let after_forget = http_read(&h.app, &ws_b, ReadMode::Validated).await.unwrap();
    assert_eq!(after_forget.snapshot.catalogue().unwrap().trees.len(), 3);
    assert_eq!(h.refreshes(), 1);
    assert_eq!(h.gets(), 1);

    // Registered lane keeps its own repository scan and coalesces concurrent sibling workspaces.
    h.native.post_get_gate.arm();
    let (ar1, wr1) = (h.app.clone(), h.ws.clone());
    let (ar2, wr2) = (h.app.clone(), ws_b.clone());
    let reg1 = tokio::spawn(async move { http_read(&ar1, &wr1, ReadMode::Registered).await });
    h.native.post_get_gate.wait_entered().await;
    let reg2 = tokio::spawn(async move { http_read(&ar2, &wr2, ReadMode::Registered).await });
    wait_for("registered repo waiters coalesced", || {
        h.app
            .linked_events
            .lock()
            .unwrap()
            .repo_scans
            .iter()
            .any(|(k, e)| k.kind == RepoScanKind::Registered && e.loading.as_ref().is_some_and(|f| f.waiters() >= 2))
    })
    .await;
    h.native.post_get_gate.open();
    let reg1 = reg1.await.unwrap().unwrap();
    let reg2 = reg2.await.unwrap().unwrap();
    assert_eq!(reg1.snapshot.catalogue().unwrap().trees.len(), 3);
    assert_eq!(reg2.snapshot.catalogue().unwrap().trees.len(), 3);
    assert!(reg1.registered_only && reg2.registered_only);
    assert_eq!(h.refreshes(), 1, "Registered lane must not trigger discovery refresh");
    assert_eq!(h.gets(), 2, "concurrent Registered reads must share one GET /api/worktree");

    // Cold Discovery with a warm Registered entry returns the Registered snapshot immediately
    // for Cached display reads and schedules at most one background Discovery refresh.
    let wt_c = h.add_linked("wt-c").await;
    let ws_c = add_sibling_workspace(&h.app, &wt_c);
    invalidate_project(&h.app, "project_cache");
    let reg_c = http_read(&h.app, &ws_c, ReadMode::Registered).await.unwrap();
    assert_eq!(reg_c.snapshot.catalogue().unwrap().trees.len(), 4);
    assert_eq!(h.refreshes(), 1);
    let cached_c = http_list(&h.app, &ws_c, ReadMode::Cached).await.unwrap();
    assert_eq!(cached_c.catalogue().unwrap().trees.len(), 4);
    // Let the background Discovery refresh settle cleanly before dropping Harness.
    let _ = http_read(&h.app, &ws_c, ReadMode::Validated).await.unwrap();
    assert!(h.refreshes() >= 2);
}

#[tokio::test]
async fn registered_lane_does_not_keep_expired_discovery_or_hide_invalidation() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("inv-repo-invalidate").await;
    let wt = h.add_linked("wt-inv").await;
    let ws_linked = add_sibling_workspace(&h.app, &wt);

    let _ = http_read(&h.app, &h.ws, ReadMode::Validated).await.unwrap();
    assert_eq!(h.refreshes(), 1);

    invalidate_project(&h.app, "project_cache");
    let _ = http_read(&h.app, &ws_linked, ReadMode::Validated).await.unwrap();
    assert_eq!(h.refreshes(), 2, "project invalidation must expire the shared repo scan immediately");
    assert_eq!(h.gets(), 2);
}

#[tokio::test]
async fn cold_discovery_failure_retains_backoff_while_registered_stays_warm() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("inv-cold-disc-backoff").await;
    let _wt = h.add_linked("wt-reg").await;

    let reg = http_read(&h.app, &h.ws, ReadMode::Registered).await.unwrap();
    assert_eq!(reg.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(h.refreshes(), 0);

    // Fail the background Discovery refresh triggered by Cached display read while Registered is warm.
    h.native.fail_worktree.store(true, Ordering::SeqCst);
    h.native.gate.arm();
    let display = http_list(&h.app, &h.ws, ReadMode::Cached).await.unwrap();
    assert_eq!(display.catalogue().unwrap().trees.len(), 2);
    h.native.gate.wait_entered().await;
    h.native.gate.open();
    wait_for("cold discovery retry_at retained", || {
        h.app
            .linked_events
            .lock()
            .unwrap()
            .http_entries
            .get(&(h.id, HttpLane::Discovery))
            .is_some_and(|e| e.loading.is_none() && e.retry_at.is_some())
    })
    .await;
    let refreshes_after_fail = h.refreshes();
    assert_eq!(refreshes_after_fail, 1);

    // A second Cached read inside the backoff window must reuse Registered without respawning Discovery.
    let display_again = http_list(&h.app, &h.ws, ReadMode::Cached).await.unwrap();
    assert_eq!(display_again.catalogue().unwrap().trees.len(), 2);
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(h.refreshes(), refreshes_after_fail, "cold Discovery backoff must suppress refresh storms");
}

#[tokio::test]
async fn blocking_invalidation_clears_inflight_sse_root_proof() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("inv-sse-blocking-proof").await;

    let sse = event_catalogue(&h.app, &h.ws).await.expect("initial SSE catalogue");
    assert_eq!(sse.trees.len(), 1);
    assert!(
        h.app.linked_events.lock().unwrap().sse_entries.get(&h.id).is_some_and(|e| e.root_proof.is_some()),
        "initial SSE entry should hold reusable root_proof"
    );

    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    h.native.post_get_gate.arm_once();
    let (app_sse, ws_sse) = (h.app.clone(), h.ws.clone());
    let task = tokio::spawn(async move { event_catalogue(&app_sse, &ws_sse).await });
    h.native.post_get_gate.wait_entered().await;

    invalidate_blocking(&h.app);
    assert!(
        h.app.linked_events.lock().unwrap().sse_entries.get(&h.id).is_some_and(|e| e.root_proof.is_none()),
        "blocking invalidation must clear root_proof even on retained in-flight SSE entries"
    );
    h.native.post_get_gate.open();
    let _ = task.await.unwrap();
}

#[tokio::test]
async fn repo_waiter_cancellation_keeps_flight_for_sibling_and_aborts_when_last_waiter_drops() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("inv-repo-waiter-cancel").await;
    let wt_a = h.add_linked("wt-cancel-a").await;
    let ws_a = add_sibling_workspace(&h.app, &wt_a);

    // 1. Aborting the leader while a sibling waits keeps the shared repo flight alive for the sibling.
    h.native.gate.arm();
    let (a1, w1) = (h.app.clone(), h.ws.clone());
    let (a2, w2) = (h.app.clone(), ws_a.clone());
    let leader = tokio::spawn(async move { http_read(&a1, &w1, ReadMode::Validated).await });
    h.native.gate.wait_entered().await;
    let follower = tokio::spawn(async move { http_read(&a2, &w2, ReadMode::Validated).await });
    wait_for("follower joined repo flight", || {
        h.app
            .linked_events
            .lock()
            .unwrap()
            .repo_scans
            .values()
            .any(|e| e.loading.as_ref().is_some_and(|f| f.waiters() >= 2))
    })
    .await;
    leader.abort();
    let _ = leader.await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        h.app.linked_events.lock().unwrap().repo_scans.values().any(|e| e.loading.is_some()),
        "flight must stay alive while follower still waits"
    );
    h.native.gate.open();
    let follower_res = follower.await.unwrap().unwrap();
    assert_eq!(follower_res.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(h.refreshes(), 1);

    // 2. Dropping the sole waiter clears the repo flight cleanly.
    invalidate_project(&h.app, "project_cache");
    h.native.gate.arm();
    let (a3, w3) = (h.app.clone(), h.ws.clone());
    let solo = tokio::spawn(async move { http_read(&a3, &w3, ReadMode::Validated).await });
    h.native.gate.wait_entered().await;
    solo.abort();
    let _ = solo.await;
    wait_for("solo cancelled flight cleared", || {
        h.app.linked_events.lock().unwrap().repo_scans.values().all(|e| e.loading.is_none())
    })
    .await;
    h.native.gate.open();
}

#[tokio::test]
async fn terminal_worktree_add_and_remove_work_immediately_under_long_ttl() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("inv-term-long-ttl").await;
    let set_long_ttl = |app: &Shared, id: Uuid| {
        let mut cache = app.linked_events.lock().unwrap();
        let entry = cache.http_entries.get_mut(&(id, HttpLane::Discovery)).expect("warm discovery entry");
        entry.ttl = Duration::from_secs(180);
    };

    // Warm Discovery cache with a 180 s TTL and trigger one foreign miss so refreshed_on_miss = true.
    let _ = http_read(&h.app, &h.ws, ReadMode::Validated).await.unwrap();
    set_long_ttl(&h.app, h.id);
    assert!(crate::worktrees::inventory::is_http_inventory_warm(&h.app, h.id));
    let foreign_a = h._dir.0.join("foreign-a");
    let foreign_b = h._dir.0.join("foreign-b");
    std::fs::create_dir(&foreign_a).unwrap();
    std::fs::create_dir(&foreign_b).unwrap();
    assert!(!owns(&h.app, &h.ws, foreign_a.to_str().unwrap()).await);
    assert!(
        h.app.linked_events.lock().unwrap().http_entries.get(&(h.id, HttpLane::Discovery)).unwrap().refreshed_on_miss
    );
    let gets_after_foreign_a = h.gets();
    assert!(!owns(&h.app, &h.ws, foreign_b.to_str().unwrap()).await);
    assert_eq!(h.gets(), gets_after_foreign_a, "unchanged admin dir must not rescan repeated foreign misses");

    // 1. First terminal `git worktree add` (no worktree.updated, not yet in OpenCode's GET /api/worktree).
    let wt1_raw = h._dir.0.join("wt-term-1");
    git_ok(&h.root, &["worktree", "add", "--quiet", "--detach", wt1_raw.to_str().unwrap()]).await;
    let wt1 = dunce::canonicalize(&wt1_raw).unwrap();
    let wt1_str = wt1.to_str().unwrap().to_owned();
    std::fs::write(wt1.join("hello.txt"), b"hello").unwrap();
    h.native.discover_on_refresh.lock().unwrap().push(wt1.clone());
    let phys1 = crate::worktrees::inventory::layout::checkout(&wt1).await.unwrap();
    let slug1 = crate::worktrees::inventory::checkout_slug(&phys1).unwrap();

    set_long_ttl(&h.app, h.id);
    assert!(crate::worktrees::inventory::is_http_inventory_warm(&h.app, h.id));
    assert_eq!(crate::worktrees::owns_registered_checkout(&h.app, &h.ws, &wt1_str).await, None);
    let refreshes_before_wt1 = h.refreshes();
    assert_eq!(crate::worktrees::owns_checked(&h.app, &h.ws, &wt1_str).await, Ok(true));
    assert!(h.refreshes() > refreshes_before_wt1, "terminal git worktree add must trigger refresh under 180 s TTL");
    assert!(capture_directory_with_refresh(&h.app, &h.ws, &wt1, true).await.unwrap().is_some());
    assert!(crate::worktrees::placement_for(&h.app, &h.ws, &json!({"directory": wt1_str}), true).await.is_ok());
    let batch1 =
        crate::worktrees::verify_session_list_batch(&h.app, &h.ws, "project_cache", &[wt1_str.clone()]).await.unwrap();
    assert_eq!(batch1.get(&wt1_str), Some(&true));
    let preview_q: crate::files::Input =
        serde_json::from_value(json!({"path": "hello.txt", "directory": wt1_str})).unwrap();
    let resp = crate::files::preview(State(h.app.clone()), Path(h.id.to_string()), Query(preview_q)).await.unwrap();
    let body = axum::body::to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
    let preview_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(STANDARD.decode(preview_json["contents"].as_str().unwrap()).unwrap(), b"hello");
    assert!(crate::git::repo(&h.app, &h.id.to_string(), &slug1).await.is_ok());

    // Normal Git index/commit activity inside an existing worktree must not trigger a rescan on foreign misses.
    set_long_ttl(&h.app, h.id);
    std::fs::write(wt1.join("hello.txt"), b"hello-updated").unwrap();
    git_ok(&wt1, &["add", "hello.txt"]).await;
    git_ok(&wt1, &["-c", "user.name=Fixture", "-c", "user.email=fixture@invalid", "commit", "--quiet", "-m", "update"])
        .await;
    let gets_before_commit_probe = h.gets();
    let foreign_c = h._dir.0.join("foreign-c");
    std::fs::create_dir(&foreign_c).unwrap();
    assert!(!owns(&h.app, &h.ws, foreign_c.to_str().unwrap()).await);
    assert_eq!(h.gets(), gets_before_commit_probe, "normal git commit in linked worktree must not rescan");

    // 2. Second terminal `git worktree add` under 180 s TTL with refreshed_on_miss = true, entered via slug-only git::repo first.
    let wt2_raw = h._dir.0.join("wt-term-2");
    git_ok(&h.root, &["worktree", "add", "--quiet", "--detach", wt2_raw.to_str().unwrap()]).await;
    let wt2 = dunce::canonicalize(&wt2_raw).unwrap();
    let wt2_str = wt2.to_str().unwrap().to_owned();
    std::fs::write(wt2.join("second.txt"), b"second").unwrap();
    h.native.discover_on_refresh.lock().unwrap().push(wt2.clone());
    let phys2 = crate::worktrees::inventory::layout::checkout(&wt2).await.unwrap();
    let slug2 = crate::worktrees::inventory::checkout_slug(&phys2).unwrap();

    set_long_ttl(&h.app, h.id);
    assert!(
        h.app.linked_events.lock().unwrap().http_entries.get(&(h.id, HttpLane::Discovery)).unwrap().refreshed_on_miss
    );
    let refreshes_before_wt2 = h.refreshes();
    assert!(crate::git::repo(&h.app, &h.id.to_string(), &slug2).await.is_ok());
    assert!(h.refreshes() > refreshes_before_wt2, "second terminal add must refresh even on slug-only git::repo");
    assert_eq!(crate::worktrees::owns_checked(&h.app, &h.ws, &wt2_str).await, Ok(true));
    let batch2 =
        crate::worktrees::verify_session_list_batch(&h.app, &h.ws, "project_cache", &[wt2_str.clone()]).await.unwrap();
    assert_eq!(batch2.get(&wt2_str), Some(&true));
    let preview2_q: crate::files::Input =
        serde_json::from_value(json!({"path": "second.txt", "directory": wt2_str})).unwrap();
    let resp2 = crate::files::preview(State(h.app.clone()), Path(h.id.to_string()), Query(preview2_q)).await.unwrap();
    let body2 = axum::body::to_bytes(resp2.into_body(), 64 * 1024).await.unwrap();
    let preview2_json: Value = serde_json::from_slice(&body2).unwrap();
    assert_eq!(STANDARD.decode(preview2_json["contents"].as_str().unwrap()).unwrap(), b"second");

    // 3. Terminal `git worktree remove --force` (no worktree.updated, left in OpenCode's stale `extra` list).
    set_long_ttl(&h.app, h.id);
    git_ok(&h.root, &["worktree", "remove", "--force", wt1.to_str().unwrap()]).await;
    assert_eq!(crate::worktrees::owns_checked(&h.app, &h.ws, &wt1_str).await, Ok(false));
    assert!(capture_directory_with_refresh(&h.app, &h.ws, &wt1, true).await.unwrap().is_none());
    let batch_removed =
        crate::worktrees::verify_session_list_batch(&h.app, &h.ws, "project_cache", &[wt1_str.clone()]).await.unwrap();
    assert_eq!(batch_removed.get(&wt1_str), Some(&false));
    let removed_q: crate::files::Input =
        serde_json::from_value(json!({"path": "hello.txt", "directory": wt1_str})).unwrap();
    assert!(crate::files::preview(State(h.app.clone()), Path(h.id.to_string()), Query(removed_q)).await.is_err());
    assert!(crate::git::repo(&h.app, &h.id.to_string(), &slug1).await.is_err());

    // 4. Recreating a worktree at the same path under 180 s TTL must work immediately.
    set_long_ttl(&h.app, h.id);
    git_ok(&h.root, &["worktree", "add", "--quiet", "--detach", wt1_raw.to_str().unwrap()]).await;
    std::fs::write(wt1.join("recreated.txt"), b"recreated").unwrap();
    assert_eq!(crate::worktrees::owns_checked(&h.app, &h.ws, &wt1_str).await, Ok(true));
    let recreated_q: crate::files::Input =
        serde_json::from_value(json!({"path": "recreated.txt", "directory": wt1_str})).unwrap();
    let resp3 = crate::files::preview(State(h.app.clone()), Path(h.id.to_string()), Query(recreated_q)).await.unwrap();
    let body3 = axum::body::to_bytes(resp3.into_body(), 64 * 1024).await.unwrap();
    let preview3_json: Value = serde_json::from_slice(&body3).unwrap();
    assert_eq!(STANDARD.decode(preview3_json["contents"].as_str().unwrap()).unwrap(), b"recreated");
}
