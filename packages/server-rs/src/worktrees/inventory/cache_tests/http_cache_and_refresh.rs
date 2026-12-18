use super::*;

#[tokio::test]
async fn http_cache_hits_within_ttl_and_lazy_refreshes_after_expiry() {
    let _git = crate::git::test_git_serial().await;
    let mut h = Harness::new("inv-ttl").await;

    // Cold GET /worktrees populates the 10 s cache once.
    let first = h.list_json(None).await;
    assert_eq!(first["worktrees"].as_array().unwrap().len(), 1);
    assert_eq!(h.gets(), 1);
    assert_eq!(h.refreshes(), 1);
    assert_eq!(h.drain_worktrees_changed(), 0);

    // Subsequent Cached, Validated, and git::repo reads inside the 10 s TTL hit cache (0 new scans).
    let second = h.list_json(None).await;
    assert_eq!(second, first);
    let _ = crate::git::repo(&h.app, &h.id.to_string(), "root").await.unwrap();
    let hit = http_read(&h.app, &h.ws, ReadMode::Validated).await.unwrap();
    assert!(hit.from_cache);
    assert_eq!(h.gets(), 1);
    assert_eq!(h.refreshes(), 1);

    // Add a linked worktree and expire the 10 s TTL.
    let _linked = h.add_linked("wt-after-ttl").await;
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));

    // Hold the background refresh to prove Cached returns immediately while Validated waits.
    h.native.gate.arm();
    let stale_display = h.list_json(None).await;
    assert_eq!(stale_display["worktrees"].as_array().unwrap().len(), 1);
    h.native.gate.wait_entered().await;
    assert_eq!(h.refreshes(), 2, "expired Cached read starts one background refresh");

    let app_for_val = h.app.clone();
    let ws_for_val = h.ws.clone();
    let validated = tokio::spawn(async move { http_read(&app_for_val, &ws_for_val, ReadMode::Validated).await });
    wait_for("Validated join", || h.app.linked_events.lock().unwrap().test_joins > 0).await;
    assert!(!validated.is_finished(), "Validated must wait for the in-flight refresh, not return expired data");

    h.native.gate.open();
    let val_res = validated.await.unwrap().unwrap();
    assert_eq!(val_res.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(h.gets(), 2, "Validated joined the background refresh without spawning a duplicate scan");
    assert_eq!(h.drain_worktrees_changed(), 1, "changed snapshot emits workspace.worktreesChanged once");

    // An explicit ?fresh=true that sees the same snapshot must NOT re-emit workspace.worktreesChanged.
    let fresh = h.list_json(Some("true")).await;
    assert_eq!(fresh["worktrees"].as_array().unwrap().len(), 2);
    assert_eq!(h.gets(), 3);
    assert_eq!(h.drain_worktrees_changed(), 0, "unchanged scan must not cause an SSE reload loop");
}

#[tokio::test]
async fn lazy_invalidation_keeps_display_snapshot_while_blocking_invalidation_waits() {
    let _git = crate::git::test_git_serial().await;
    let mut h = Harness::new("inv-lazy-blocking").await;

    let initial = h.list_json(None).await;
    assert_eq!(initial["worktrees"].as_array().unwrap().len(), 1);
    assert_eq!(h.gets(), 1);

    // Lazy invalidation (`worktree.updated`): Cached returns the retained snapshot immediately
    // while triggering one background scan.
    let _wt1 = h.add_linked("wt-lazy").await;
    invalidate(&h.app);
    h.native.gate.arm();
    let cached_after_lazy = h.list_json(None).await;
    assert_eq!(cached_after_lazy["worktrees"].as_array().unwrap().len(), 1);
    h.native.gate.wait_entered().await;
    h.native.gate.open();
    // Wait for background scan to settle via Validated.
    let after_lazy = http_read(&h.app, &h.ws, ReadMode::Validated).await.unwrap();
    assert_eq!(after_lazy.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(h.drain_worktrees_changed(), 1);

    // Blocking invalidation (`create`/`remove`/`place`/`git-init`): even Cached waits for the
    // post-mutation scan instead of returning the pre-mutation display snapshot.
    let _wt2 = h.add_linked("wt-blocking").await;
    invalidate_blocking(&h.app);
    h.native.gate.arm();
    let app_clone = h.app.clone();
    let id_str = h.id.to_string();
    let blocked_cached = tokio::spawn(async move {
        let res = list(State(app_clone), Path(id_str), Ok(Query(Input { fresh: None }))).await.unwrap();
        let bytes = axum::body::to_bytes(res.into_body(), 128 * 1024).await.unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    });
    h.native.gate.wait_entered().await;
    assert!(!blocked_cached.is_finished(), "blocking invalidation must hold even Cached display reads");
    h.native.gate.open();
    let post_mutation = blocked_cached.await.unwrap();
    assert_eq!(post_mutation["worktrees"].as_array().unwrap().len(), 3);
    assert_eq!(h.drain_worktrees_changed(), 1);
}

#[tokio::test]
async fn coalesces_concurrent_reads_fences_invalidated_flight_and_respects_forget() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("inv-coalesce-fence").await;

    // 1. Concurrent cold reads deterministically enter Step::Join and share one native scan.
    h.native.gate.arm();
    let (a1, w1) = (h.app.clone(), h.ws.clone());
    let r1 = tokio::spawn(async move { http_list(&a1, &w1, ReadMode::Cached).await });
    h.native.gate.wait_entered().await;
    let (a2, w2) = (h.app.clone(), h.ws.clone());
    let (a3, w3) = (h.app.clone(), h.ws.clone());
    let r2 = tokio::spawn(async move { http_read(&a2, &w2, ReadMode::Validated).await });
    let r3 = tokio::spawn(async move { http_read(&a3, &w3, ReadMode::Validated).await });
    wait_for("concurrent Join count", || h.app.linked_events.lock().unwrap().test_joins >= 2).await;
    h.native.gate.open();
    assert!(r1.await.unwrap().is_ok());
    assert!(r2.await.unwrap().is_ok());
    assert!(r3.await.unwrap().is_ok());
    assert_eq!(h.gets(), 1, "concurrent cold reads must share one scan");

    // 2. An invalidation mid-flight puts a late reader into Step::WaitPrevious and serializes
    //    one trailing validated scan after the overtaken flight completes.
    h.native.gate.arm();
    let (af, wf) = (h.app.clone(), h.ws.clone());
    let fresh_task = tokio::spawn(async move { http_list(&af, &wf, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;
    let _wt = h.add_linked("wt-midflight").await;
    invalidate_blocking(&h.app);
    let (aw, ww) = (h.app.clone(), h.ws.clone());
    let wait_prev_task = tokio::spawn(async move { http_read(&aw, &ww, ReadMode::Validated).await });
    wait_for("WaitPrevious count", || h.app.linked_events.lock().unwrap().test_wait_previous >= 1).await;
    h.native.gate.open();
    let fresh_snap = fresh_task.await.unwrap().unwrap();
    let waited_snap = wait_prev_task.await.unwrap().unwrap();
    assert_eq!(fresh_snap.catalogue().unwrap().trees.len(), 2, "must not return the overtaken pre-invalidation scan");
    assert_eq!(waited_snap.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(h.gets(), 3, "initial + overtaken + trailing validated scan");

    // 3. Aborting the inline leader clears `loading` via HttpFlightGuard so a joined follower
    //    recovers and completes the scan on its own.
    let joins_before_abort = h.app.linked_events.lock().unwrap().test_joins;
    h.native.gate.arm();
    let (al, wl) = (h.app.clone(), h.ws.clone());
    let leader = tokio::spawn(async move { http_read(&al, &wl, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;
    let (aj, wj) = (h.app.clone(), h.ws.clone());
    let follower = tokio::spawn(async move { http_read(&aj, &wj, ReadMode::Fresh).await });
    wait_for("follower Join before abort", || h.app.linked_events.lock().unwrap().test_joins > joins_before_abort)
        .await;
    leader.abort();
    let _ = leader.await;
    h.native.gate.open();
    let recovered = follower.await.unwrap().unwrap();
    assert_eq!(recovered.snapshot.catalogue().unwrap().trees.len(), 2);

    // 4. forget() while a scan is in flight prevents post-disposal publication.
    h.native.gate.arm();
    let (ad, wd) = (h.app.clone(), h.ws.clone());
    let disposed_task = tokio::spawn(async move { http_list(&ad, &wd, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;
    h.app.inner.lock().unwrap().workspaces.retain(|w| w.id != h.id);
    forget(&h.app, h.id);
    h.native.gate.open();
    let err = match disposed_task.await.unwrap() {
        Err(err) => err,
        Ok(_) => panic!("disposed workspace read must fail"),
    };
    assert_eq!(err.0, Status::NOT_FOUND);
    assert!(!h.app.linked_events.lock().unwrap().http_entries.contains_key(&(h.id, HttpLane::Discovery)));
}

#[tokio::test]
async fn refreshed_on_miss_is_atomic_and_passive_refresh_retries_after_invalidation() {
    let _git = crate::git::test_git_serial().await;
    let mut h = Harness::new("inv-miss-passive").await;
    let linked = h.add_linked("wt-live").await;
    let foreign1 = h._dir.0.join("foreign-1");
    let foreign2 = h._dir.0.join("foreign-2");
    std::fs::create_dir(&foreign1).unwrap();
    std::fs::create_dir(&foreign2).unwrap();

    // Warm HTTP cache with root + linked.
    assert!(owns(&h.app, &h.ws, linked.to_str().unwrap()).await);
    assert_eq!(h.gets(), 1);
    let warm = http_read(&h.app, &h.ws, ReadMode::Validated).await.unwrap();
    assert!(warm.from_cache && !warm.refreshed_on_miss);
    let obs_gen = warm.generation;

    // 1. A RefreshOnMiss joining an in-flight ordinary Validated scan marks `refreshed_on_miss`
    //    atomically on publication, and concurrent RefreshOnMiss calls share one scan.
    let joins_before = h.app.linked_events.lock().unwrap().test_joins;
    h.native.gate.arm();
    let (a1, w1) = (h.app.clone(), h.ws.clone());
    let m1 = tokio::spawn(async move { http_read(&a1, &w1, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;
    let (a2, w2) = (h.app.clone(), h.ws.clone());
    let m2 = tokio::spawn(async move { http_read(&a2, &w2, ReadMode::RefreshOnMiss(obs_gen)).await });
    wait_for("RefreshOnMiss joining ordinary scan", || h.app.linked_events.lock().unwrap().test_joins > joins_before)
        .await;
    h.native.gate.open();
    let r1 = m1.await.unwrap().unwrap();
    let r2 = m2.await.unwrap().unwrap();
    assert_eq!(h.gets(), 2, "RefreshOnMiss joining an ordinary scan must share that scan");
    assert!(r1.refreshed_on_miss && r2.refreshed_on_miss);
    assert_eq!(r1.generation, r2.generation);
    assert_ne!(r1.generation, obs_gen);

    // Subsequent RefreshOnMiss with either the old or new generation must NOT scan again.
    let r3 = http_read(&h.app, &h.ws, ReadMode::RefreshOnMiss(obs_gen)).await.unwrap();
    assert!(r3.from_cache && r3.refreshed_on_miss);
    assert!(!owns(&h.app, &h.ws, foreign1.to_str().unwrap()).await);
    assert!(!owns(&h.app, &h.ws, foreign2.to_str().unwrap()).await);
    assert_eq!(h.gets(), 2, "repeated misses inside one TTL must not repeat scans");

    // 2. Passive refresh invalidated mid-flight AFTER capturing the older 2-worktree snapshot
    //    must discard the stale 2-worktree response and automatically run a follow-up scan
    //    that publishes 3 worktrees with no new caller.
    let gets_before_passive = h.gets();
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    h.native.post_get_gate.arm_once();
    let stale_display = h.list_json(None).await;
    assert_eq!(stale_display["worktrees"].as_array().unwrap().len(), 2);
    h.native.post_get_gate.wait_entered().await;
    let _wt3 = h.add_linked("wt-passive-retry").await;
    invalidate(&h.app);
    h.native.post_get_gate.open();
    // Wait for the background follow-up scan to publish the 3-worktree snapshot with no caller.
    // Acquire `app.inner` before `app.linked_events` so observing the published snapshot also
    // orders strictly after `finish_http_scan`'s `workspace.worktreesChanged` emission.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !{
        let _workspaces = h.app.inner.lock().unwrap();
        let cache = h.app.linked_events.lock().unwrap();
        cache.http_entries.get(&(h.id, HttpLane::Discovery)).is_some_and(|e| {
            e.loading.is_none()
                && !e.expired
                && matches!(&e.value, Some(HttpSnapshot::Git(cat)) if cat.trees.len() == 3)
        })
    } {
        tokio::time::timeout_at(deadline, h.events.ready.notified())
            .await
            .expect("passive refresh did not follow up after mid-flight invalidation");
    }
    assert_eq!(h.gets(), gets_before_passive + 2, "must execute both the overtaken scan and the follow-up scan");
    assert_eq!(h.drain_worktrees_changed(), 1);

    // 3. Local live() check detects removed checkout AND invalid HEAD on the opened root even
    //    while the 10 s cache entry is still warm.
    std::fs::remove_file(linked.join(".git")).unwrap();
    assert!(!owns(&h.app, &h.ws, linked.to_str().unwrap()).await);

    // Corrupting HEAD on the root causes `Step::VerifyRoot` in `http_read(Validated)` to reject
    // the warm cached Git snapshot immediately (without manual invalidation), and replacing `.git`
    // with an incomplete directory leaves strict `resolve_checked` on an internal subfolder
    // returning `Err(())` (unverifiable) through the cached `NonGit` path rather than `Ok(None)`.
    let inside = h.ws.path.join("inside-sub");
    std::fs::create_dir(&inside).unwrap();
    std::fs::write(h.ws.path.join(".git").join("HEAD"), "not-a-valid-head\n").unwrap();
    let after_corrupt_head = http_read(&h.app, &h.ws, ReadMode::Validated).await;
    assert!(
        !matches!(&after_corrupt_head, Ok(hit) if hit.from_cache && matches!(hit.snapshot, HttpSnapshot::Git(_))),
        "Step::VerifyRoot must never serve a warm cached Git snapshot after root HEAD corruption"
    );
    std::fs::remove_dir_all(h.ws.path.join(".git")).unwrap();
    std::fs::create_dir(h.ws.path.join(".git")).unwrap();
    invalidate_blocking(&h.app);
    // Warm the cache with the display `NonGit` classification of the incomplete `.git` dir.
    let display = h.list_json(None).await;
    assert_eq!(display["isGitRepo"], false);
    assert!(
        crate::worktrees::ownership::resolve_checked(&h.app, &h.ws, inside.to_str().unwrap(), true).await.is_err(),
        "strict resolve_checked must treat a cached NonGit over an incomplete .git dir as unverifiable Err(())"
    );
}

#[tokio::test]
async fn discovery_refresh_self_invalidation_does_not_restart_scan() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("refresh-self-invalidation").await;
    let sibling = h._dir.0.join("wt-discovered");
    git_ok(&h.root, &["worktree", "add", "--quiet", "--detach", sibling.to_str().unwrap()]).await;
    let sibling = dunce::canonicalize(&sibling).unwrap();
    h.native.discover_on_refresh.lock().unwrap().push(sibling);
    // Simulate OpenCode emitting `worktree.updated` (which calls `invalidate(&app)`) during
    // `POST /api/worktree/refresh` before HTTP 204 returns.
    *h.native.invalidate_on_refresh.lock().unwrap() = Some(h.app.clone());

    // 1. Cold Fresh scan with a joined follower must complete in a single refresh + GET.
    h.native.gate.arm_once();
    let (a1, w1) = (h.app.clone(), h.ws.clone());
    let leader = tokio::spawn(async move { http_read(&a1, &w1, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;
    let (a2, w2) = (h.app.clone(), h.ws.clone());
    let follower = tokio::spawn(async move { http_read(&a2, &w2, ReadMode::Validated).await });
    wait_for("follower Join before self-invalidation", || h.app.linked_events.lock().unwrap().test_joins >= 1).await;
    h.native.gate.open();
    let r1 = leader.await.unwrap().unwrap();
    let r2 = follower.await.unwrap().unwrap();
    assert_eq!(r1.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(r2.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(h.refreshes(), 1, "self-invalidation during POST /api/worktree/refresh must not restart refresh");
    assert_eq!(h.gets(), 1, "self-invalidation during POST /api/worktree/refresh must not repeat GET /api/worktree");

    // 2. Passive Cached refresh after TTL expiry must also complete in a single scan without
    //    spawning a spurious follow-up scan.
    let refreshes_before = h.refreshes();
    let gets_before = h.gets();
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    let _display = h.list_json(None).await;
    wait_for("passive refresh settles", || {
        let cache = h.app.linked_events.lock().unwrap();
        cache
            .http_entries
            .get(&(h.id, HttpLane::Discovery))
            .is_some_and(|e| e.loading.is_none() && !e.expired && e.at.elapsed() < MAX_AGE)
    })
    .await;
    assert_eq!(h.refreshes(), refreshes_before + 1);
    assert_eq!(h.gets(), gets_before + 1);

    // 3. An external invalidation arriving AFTER GET /api/worktree must still invalidate and
    //    restart the scan so the newly added worktree is observed.
    *h.native.invalidate_on_refresh.lock().unwrap() = None;
    h.native.post_get_gate.arm_once();
    let (a3, w3) = (h.app.clone(), h.ws.clone());
    let read = tokio::spawn(async move { http_read(&a3, &w3, ReadMode::Fresh).await });
    h.native.post_get_gate.wait_entered().await;
    h.add_linked("wt-external-after-get").await;
    invalidate(&h.app);
    h.native.post_get_gate.open();
    let settled = read.await.unwrap().unwrap();
    assert_eq!(
        settled.snapshot.catalogue().unwrap().trees.len(),
        3,
        "external invalidation after GET /api/worktree must still trigger a restart"
    );
}

#[tokio::test]
async fn post_refresh_error_after_self_invalidation_returns_immediately_and_arms_backoff() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("refresh-error-backoff").await;

    // Seed warm cache so `retry_at` and passive refresh behavior can be observed on the retained entry.
    let warm = h.list_json(None).await;
    assert_eq!(warm["worktrees"].as_array().unwrap().len(), 1);
    assert_eq!(h.refreshes(), 1);
    assert_eq!(h.gets(), 1);

    // 1. Explicit Fresh scan + joined Validated follower: `POST /api/worktree/refresh` emits
    //    `worktree.updated` (via `invalidate_on_refresh`), then `GET /api/worktree` fails after
    //    `advance_refresh_epoch`. Both callers must receive the real scan error immediately
    //    without restarting, and `retry_at` must be armed.
    *h.native.invalidate_on_refresh.lock().unwrap() = Some(h.app.clone());
    h.native.fail_worktree_get.store(true, Ordering::SeqCst);
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    h.native.gate.arm_once();
    let (a1, w1) = (h.app.clone(), h.ws.clone());
    let leader = tokio::spawn(async move { http_read(&a1, &w1, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;
    let (a2, w2) = (h.app.clone(), h.ws.clone());
    let follower = tokio::spawn(async move { http_read(&a2, &w2, ReadMode::Validated).await });
    wait_for("follower Join before failing GET", || h.app.linked_events.lock().unwrap().test_joins >= 1).await;
    h.native.gate.open();

    let upstream_msg = crate::opencode::upstream_error().1.0["error"].clone();
    let leader_err = leader.await.unwrap().err().expect("leader must fail on failing GET /api/worktree");
    let follower_err = follower.await.unwrap().err().expect("joined follower must receive the same failure");
    assert_ne!(leader_err.1.0["error"], upstream_msg, "error must not be masked by RESTART_LIMIT exhaustion");
    assert_eq!(follower_err.1.0["error"], leader_err.1.0["error"]);
    assert_eq!(h.refreshes(), 2, "must not restart POST /api/worktree/refresh on post-refresh error");
    assert_eq!(h.gets(), 2, "must not restart GET /api/worktree on post-refresh error");
    assert!(
        h.app
            .linked_events
            .lock()
            .unwrap()
            .http_entries
            .get(&(h.id, HttpLane::Discovery))
            .is_some_and(|entry| entry.retry_at.is_some() && entry.loading.is_none()),
        "valid post-refresh error must arm retry_at backoff"
    );

    // 2. Passive Cached refresh after backoff expires must also stop after one attempt and re-arm
    //    `retry_at` instead of spinning in an unbounded follow-up loop.
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    let retained = h.list_json(None).await;
    assert_eq!(retained["worktrees"].as_array().unwrap().len(), 1);
    wait_for("passive refresh error settles with retry_at", || {
        let cache = h.app.linked_events.lock().unwrap();
        cache
            .http_entries
            .get(&(h.id, HttpLane::Discovery))
            .is_some_and(|entry| entry.loading.is_none() && entry.retry_at.is_some_and(|t| t > Instant::now()))
    })
    .await;
    assert_eq!(h.refreshes(), 3, "passive refresh error must not spin in follow-up retries");
    assert_eq!(h.gets(), 3, "passive refresh error must execute GET /api/worktree once");
}

#[tokio::test]
async fn error_between_self_invalidating_refresh_and_native_get_arms_backoff_without_looping() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("refresh-pre-get-error").await;

    let warm = h.list_json(None).await;
    assert_eq!(warm["worktrees"].as_array().unwrap().len(), 1);
    assert_eq!(h.refreshes(), 1);
    assert_eq!(h.gets(), 1);

    // Trigger an error after `POST /api/worktree/refresh` succeeds (and emits `worktree.updated`)
    // but before `fetch_worktree_candidates` / `GET /api/worktree` executes.
    *h.native.invalidate_on_refresh.lock().unwrap() = Some(h.app.clone());
    h.app.linked_events.lock().unwrap().test_fail_after_refresh = true;
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));

    // 1. Explicit Fresh scan + joined Validated follower must surface the real error immediately
    //    without restarting and must arm `retry_at` without calling `GET /api/worktree`.
    h.native.gate.arm_once();
    let (a1, w1) = (h.app.clone(), h.ws.clone());
    let leader = tokio::spawn(async move { http_read(&a1, &w1, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;
    let (a2, w2) = (h.app.clone(), h.ws.clone());
    let follower = tokio::spawn(async move { http_read(&a2, &w2, ReadMode::Validated).await });
    wait_for("follower Join before pre-GET error", || h.app.linked_events.lock().unwrap().test_joins >= 1).await;
    h.native.gate.open();

    let upstream_msg = crate::opencode::upstream_error().1.0["error"].clone();
    let leader_err = leader.await.unwrap().err().expect("leader must fail on pre-GET error");
    let follower_err = follower.await.unwrap().err().expect("joined follower must receive pre-GET error");
    assert_ne!(leader_err.1.0["error"], upstream_msg, "pre-GET error must not be masked by RESTART_LIMIT");
    assert_eq!(follower_err.1.0["error"], leader_err.1.0["error"]);
    assert_eq!(h.refreshes(), 2, "must not restart POST /api/worktree/refresh on pre-GET error");
    assert_eq!(h.gets(), 1, "GET /api/worktree must not run when scan fails before fetch_worktree_candidates");
    assert!(
        h.app
            .linked_events
            .lock()
            .unwrap()
            .http_entries
            .get(&(h.id, HttpLane::Discovery))
            .is_some_and(|entry| entry.retry_at.is_some() && entry.loading.is_none()),
        "pre-GET error after self-invalidating refresh must arm retry_at"
    );

    // 2. Passive Cached refresh must also stop after one refresh and re-arm `retry_at`.
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    let retained = h.list_json(None).await;
    assert_eq!(retained["worktrees"].as_array().unwrap().len(), 1);
    wait_for("passive pre-GET error settles with retry_at", || {
        let cache = h.app.linked_events.lock().unwrap();
        cache
            .http_entries
            .get(&(h.id, HttpLane::Discovery))
            .is_some_and(|entry| entry.loading.is_none() && entry.retry_at.is_some_and(|t| t > Instant::now()))
    })
    .await;
    assert_eq!(h.refreshes(), 3, "passive pre-GET error must not spin in follow-up retries");
    assert_eq!(h.gets(), 1);
}
