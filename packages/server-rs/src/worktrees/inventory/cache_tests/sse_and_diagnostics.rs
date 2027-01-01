use super::*;

#[tokio::test]
async fn fresh_inventory_restores_event_ownership_after_linked_config_change() {
    use crate::worktrees::{EventOwnership, event_ownership};

    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("sse-linked-config").await;
    let linked = h.add_linked("sibling").await;
    git_ok(&h.root, &["config", "extensions.worktreeConfig", "true"]).await;
    let endpoint = h.app.native.endpoint().unwrap();
    let event = || event_ownership(&h.app, &h.ws, &endpoint, linked.to_str().unwrap());
    assert_eq!(event().await, EventOwnership::Owned);

    git_ok(&linked, &["config", "--worktree", "fixture.local", "true"]).await;
    let fresh = http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap().snapshot.catalogue().unwrap();
    assert!(fresh.by_directory(linked.to_str().unwrap()).is_some());
    assert_eq!(event().await, EventOwnership::Owned);
}

#[tokio::test]
async fn backoff_retains_last_display_snapshot_and_sse_cache_stays_isolated() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("inv-backoff-sse").await;

    // Seed HTTP cache and verify SSE cache stays empty (strict separation).
    let first = h.list_json(None).await;
    assert_eq!(first["worktrees"].as_array().unwrap().len(), 1);
    assert!(
        !h.app.linked_events.lock().unwrap().sse_entries.contains_key(&h.id),
        "HTTP scans must never populate the non-refresh SSE cache"
    );

    // Seed SSE cache independently (no /api/worktree/refresh call).
    let refreshes_before_sse = h.refreshes();
    let sse = event_catalogue(&h.app, &h.ws).await.expect("SSE catalogue");
    assert_eq!(sse.trees.len(), 1);
    assert_eq!(h.refreshes(), refreshes_before_sse, "SSE scan must never call /api/worktree/refresh");

    // Expire HTTP cache and make native fail: Cached retains the last good snapshot with 10 s backoff.
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    h.native.fail_worktree.store(true, Ordering::SeqCst);
    let retained = h.list_json(None).await;
    assert_eq!(retained, first);
    // Validated joins or sees the failure and sets retry_at backoff.
    let val_err = http_read(&h.app, &h.ws, ReadMode::Validated).await;
    assert!(val_err.is_err());
    {
        let cache = h.app.linked_events.lock().unwrap();
        let entry = cache.http_entries.get(&(h.id, HttpLane::Discovery)).expect("retained display entry");
        assert!(entry.loading.is_none());
        assert!(entry.retry_at.is_some(), "failed scan must arm 10 s backoff");
    }
    let refreshes_after_fail = h.refreshes();
    // Cached inside the 10 s backoff window returns the last good snapshot without starting a flight.
    let retained_again = h.list_json(None).await;
    assert_eq!(retained_again, first);
    assert!(
        h.app
            .linked_events
            .lock()
            .unwrap()
            .http_entries
            .get(&(h.id, HttpLane::Discovery))
            .is_some_and(|e| e.loading.is_none()),
        "Cached inside backoff must not spawn a background flight"
    );
    assert_eq!(h.refreshes(), refreshes_after_fail, "Cached must respect the 10 s failure retry backoff");

    // Advance past backoff and recover with a new worktree -> also invalidates SSE cache.
    h.native.fail_worktree.store(false, Ordering::SeqCst);
    let _wt = h.add_linked("wt-recovered").await;
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    let recovered = http_read(&h.app, &h.ws, ReadMode::Validated).await.unwrap();
    assert_eq!(recovered.snapshot.catalogue().unwrap().trees.len(), 2);
    assert!(
        !h.app.linked_events.lock().unwrap().sse_entries.contains_key(&h.id),
        "HTTP snapshot change must invalidate the stale SSE entry"
    );

    // Cold HTTP/SSE race with empty HTTP cache: an in-flight SSE scan that captured 2 worktrees
    // before the first HTTP scan publishes 3 worktrees (with no prior HTTP snapshot to trigger
    // `http_changed`) must be revoked via the cold-loading SSE branch and never publish stale data.
    forget(&h.app, h.id);
    h.native.post_get_gate.arm_once();
    let (as_sse, ws_sse) = (h.app.clone(), h.ws.clone());
    let sse_task = tokio::spawn(async move { event_catalogue(&as_sse, &ws_sse).await });
    h.native.post_get_gate.wait_entered().await;
    let _wt_cold = h.add_linked("wt-cold-http-sse").await;
    let fresh_http = http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert_eq!(fresh_http.snapshot.catalogue().unwrap().trees.len(), 3);
    h.native.post_get_gate.open();
    let sse_after = sse_task.await.unwrap().expect("SSE catalogue retries after HTTP revocation");
    assert_eq!(
        sse_after.trees.len(),
        3,
        "revoked cold SSE flight must not return or publish the stale 2-worktree snapshot"
    );
}

#[test]
fn worktree_error_wrappers_report_real_caller_line() {
    let capture = crate::diagnostics::TestCapture::new();
    let (direct_line, closure_line, probe_line) = capture.scope_sync(|| {
        let direct_line = line!() + 1;
        let _ = crate::worktrees::linked::native_error();
        let closure_line = line!() + 1;
        let _: Result<(), Error> = None.ok_or_else(|| crate::worktrees::linked::native_error());
        let probe_line = line!() + 1;
        let _ = crate::worktrees::probe_error();
        (direct_line, closure_line, probe_line)
    });
    let added = capture.snapshot();
    let file = file!();
    assert_eq!(
        added,
        vec![
            format!("Rust server error 502 at {file}:{direct_line}: Native worktree operation could not be verified"),
            format!("Rust server error 502 at {file}:{closure_line}: Native worktree operation could not be verified"),
            format!("Rust server error 503 at {file}:{probe_line}: Git ownership could not be verified"),
        ],
        "wrapper diagnostics must point to exact caller lines"
    );
}

#[tokio::test]
async fn swallowed_worktree_probes_do_not_pollute_diagnostics() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("quiet-worktree-probes").await;
    let live_sibling = h.add_linked("live-sibling").await;
    let gone_sibling = h.add_linked("gone-sibling").await;
    let non_git = h._dir.0.join("plain-dir");
    std::fs::create_dir(&non_git).unwrap();

    // Capture a live Physical layout before tampering with it so we can test Physical::live() failure.
    let layout = super::super::super::layout::checkout(&gone_sibling).await.unwrap();
    assert!(layout.live());

    let capture = crate::diagnostics::TestCapture::new();
    capture
        .scope(async {
            // 1. ROOT_REGISTRATION_MISSING sentinel caught and retried via discovery.
            h.native.root_unregistered.store(true, Ordering::SeqCst);
            let proof = capture_directory_with_refresh(&h.app, &h.ws, &live_sibling, true).await.unwrap().unwrap();
            assert!(proof.live(&live_sibling));

            // 2. Physical::live() failure and layout_gone omission during sibling scan.
            std::fs::remove_file(gone_sibling.join(".git")).unwrap();
            assert!(!layout.live());
            let fresh = http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
            let cat = fresh.snapshot.catalogue().unwrap();
            assert_eq!(cat.trees.len(), 2, "gone sibling must be omitted cleanly");

            // 3. readable_checkout on a non-Git directory.
            assert!(super::super::super::readable_checkout(&non_git).await);

            let swallowed_diags = capture.take();
            assert!(swallowed_diags.is_empty(), "swallowed probes must not record diagnostics: {swallowed_diags:?}");

            // 4. Real 502 error returned to caller still records with its real call site (not linked.rs:42).
            h.native.fail_worktree.store(true, Ordering::SeqCst);
            let err = http_read(&h.app, &h.ws, ReadMode::Fresh).await.err().unwrap();
            assert_eq!(err.0, Status::BAD_GATEWAY);
            let real_diags: Vec<String> = capture
                .take()
                .into_iter()
                .filter(|t| t.contains("Native worktree operation could not be verified"))
                .collect();
            assert!(!real_diags.is_empty(), "real HTTP 502 failure must still record in diagnostics");
            assert!(
                real_diags.iter().all(|t| !t.contains("linked.rs:42:") && !t.contains("function.rs:")),
                "track_caller must point to the failing site, not native_error's definition or core::ops::FnOnce: {real_diags:?}"
            );
        })
        .await;
}

#[tokio::test]
async fn sse_catalogue_backs_off_after_failure_and_retries_after_invalidation() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("sse-failure-backoff").await;
    let _sibling = h.add_linked("sibling").await;
    let endpoint = h.app.native.endpoint().unwrap();

    let capture = crate::diagnostics::TestCapture::new();
    capture
        .scope(async {
            h.native.fail_worktree.store(true, Ordering::SeqCst);
            assert!(event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_none());
            let gets_after_first = h.gets();
            assert!(gets_after_first >= 1);

            // Burst of subsequent SSE events during backoff must NOT trigger additional scans.
            for _ in 0..8 {
                assert!(event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_none());
            }
            assert_eq!(
                h.gets(),
                gets_after_first,
                "failing SSE scan must back off instead of rescanning on every event"
            );

            // Invalidation clears backoff so the next SSE event retries immediately.
            invalidate(&h.app);
            h.native.fail_worktree.store(false, Ordering::SeqCst);
            let cat =
                event_catalogue_at(&h.app, &h.ws, &endpoint).await.expect("must retry immediately after invalidate");
            assert_eq!(cat.trees.len(), 2);
            assert_eq!(h.gets(), gets_after_first + 1);

            // Stale-hit background refresh failure also backs off instead of rescanning on every event.
            h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(5));
            h.native.fail_worktree.store(true, Ordering::SeqCst);
            let stale = event_catalogue_at(&h.app, &h.ws, &endpoint).await;
            assert!(stale.is_some(), "stale cache entry should still be served during background refresh");
            wait_for("failed SSE background refresh settles", || {
                h.app.linked_events.lock().unwrap().sse_entries.get(&h.id).is_some_and(|e| e.loading.is_none())
            })
            .await;
            let gets_after_bg_fail = h.gets();
            assert!(event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_some());
            assert_eq!(h.gets(), gets_after_bg_fail, "failed background refresh must not respawn on next event");

            // Advancing past MAX_AGE expires backoff and allows recovery.
            h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
            h.native.fail_worktree.store(false, Ordering::SeqCst);
            let recovered =
                event_catalogue_at(&h.app, &h.ws, &endpoint).await.expect("must recover after backoff expires");
            assert_eq!(recovered.trees.len(), 2);
            assert_eq!(h.gets(), gets_after_bg_fail + 1);

            let sse_diags = capture.take();
            assert!(
                sse_diags.is_empty(),
                "swallowed SSE catalogue failures must not pollute diagnostics: {sse_diags:?}"
            );
        })
        .await;
}

#[tokio::test]
async fn sse_backoff_clears_on_http_recovery_with_unchanged_snapshot() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("sse-http-recovery-same-snapshot").await;
    let _sibling = h.add_linked("sibling").await;
    let endpoint = h.app.native.endpoint().unwrap();

    // Prime HTTP discovery cache so subsequent unchanged HTTP discovery yields `http_changed == false`.
    let initial_http = http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert_eq!(initial_http.snapshot.catalogue().unwrap().trees.len(), 2);

    // Case 1: SSE succeeds -> expires -> SSE refresh fails (enters backoff and clears expired value)
    // -> HTTP discovery succeeds with the same unchanged snapshot -> SSE recovers immediately.
    let initial_sse = event_catalogue_at(&h.app, &h.ws, &endpoint).await.expect("initial SSE catalogue");
    assert_eq!(initial_sse.trees.len(), 2);
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(11));
    h.native.fail_worktree.store(true, Ordering::SeqCst);
    assert!(event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_none());
    {
        let cache = h.app.linked_events.lock().unwrap();
        let entry = cache.sse_entries.get(&h.id).expect("backed-off SSE entry");
        assert!(entry.value.is_none(), "expired SSE entry must clear stale snapshot on refresh failure");
        assert!(entry.retry_at.is_some(), "failed SSE refresh must record backoff");
    }
    let gets_while_backed_off = h.gets();
    assert!(event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_none());
    assert_eq!(h.gets(), gets_while_backed_off, "SSE must remain backed off before HTTP recovery");

    h.native.fail_worktree.store(false, Ordering::SeqCst);
    let recovered_http = http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert_eq!(recovered_http.snapshot.catalogue().unwrap().trees.len(), 2);
    assert!(h.app.linked_events.lock().unwrap().sse_entries.get(&h.id).is_none_or(|e| e.retry_at.is_none()));
    let gets_after_http = h.gets();
    let recovered_sse =
        event_catalogue_at(&h.app, &h.ws, &endpoint).await.expect("HTTP recovery must clear SSE backoff immediately");
    assert_eq!(recovered_sse.trees.len(), 2);
    assert!(
        h.app
            .linked_events
            .lock()
            .unwrap()
            .sse_entries
            .get(&h.id)
            .is_some_and(|e| e.value.is_some() && e.retry_at.is_none())
    );
    assert_eq!(
        h.gets(),
        gets_after_http,
        "SSE recovery reuses the fresh HTTP repository scan without an extra GET /api/worktree"
    );

    // Case 2: SSE succeeds -> stale background refresh fails (retains `Some(old)` with `retry_at`)
    // -> entry expires while still in backoff -> HTTP discovery succeeds with the same unchanged snapshot
    // -> `invalidate_sse_for_http_change` still clears backoff and expired entry so SSE recovers immediately.
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(5));
    h.native.fail_worktree.store(true, Ordering::SeqCst);
    assert!(event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_some());
    wait_for("stale SSE background refresh settles", || {
        h.app.linked_events.lock().unwrap().sse_entries.get(&h.id).is_some_and(|e| e.loading.is_none())
    })
    .await;
    // Advance 6 s: `entry.at` is now 11 s old (expired), while `retry_at` is still 4 s in the future
    // and `entry.value` is still `Some(old)` matching the unchanged HTTP snapshot.
    h.app.linked_events.lock().unwrap().advance_for_test(Duration::from_secs(6));
    {
        let cache = h.app.linked_events.lock().unwrap();
        let entry = cache.sse_entries.get(&h.id).expect("expired backed-off SSE entry");
        assert!(entry.value.is_some(), "stale background failure retains snapshot until expiry");
        assert!(entry.retry_at.is_some_and(|t| t > Instant::now()), "backoff must still be active");
    }
    let gets_while_backed_off = h.gets();
    assert!(event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_none());
    assert_eq!(h.gets(), gets_while_backed_off, "expired entry in backoff must stay backed off before HTTP recovery");

    h.native.fail_worktree.store(false, Ordering::SeqCst);
    let recovered_http = http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert_eq!(recovered_http.snapshot.catalogue().unwrap().trees.len(), 2);
    assert!(h.app.linked_events.lock().unwrap().sse_entries.get(&h.id).is_none_or(|e| e.retry_at.is_none()));
    let gets_after_http = h.gets();
    let recovered_sse = event_catalogue_at(&h.app, &h.ws, &endpoint)
        .await
        .expect("HTTP recovery with matching snapshot must still clear SSE backoff");
    assert_eq!(recovered_sse.trees.len(), 2);
    assert!(
        h.app
            .linked_events
            .lock()
            .unwrap()
            .sse_entries
            .get(&h.id)
            .is_some_and(|e| e.value.is_some() && e.retry_at.is_none())
    );
    assert_eq!(
        h.gets(),
        gets_after_http,
        "SSE recovery reuses the fresh HTTP repository scan without an extra GET /api/worktree"
    );
}

#[tokio::test]
async fn sse_join_retries_when_invalidated_during_in_flight_scan() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("sse-join-invalidate-retry").await;
    h.add_linked("sibling").await;
    let endpoint = h.app.native.endpoint().unwrap();

    h.native.post_get_gate.arm_once();
    let (a1, w1, ep1) = (h.app.clone(), h.ws.clone(), endpoint.clone());
    let first = tokio::spawn(async move { event_catalogue_at(&a1, &w1, &ep1).await });
    h.native.post_get_gate.wait_entered().await;

    let (a2, w2, ep2) = (h.app.clone(), h.ws.clone(), endpoint.clone());
    let second = tokio::spawn(async move { event_catalogue_at(&a2, &w2, &ep2).await });
    tokio::task::yield_now().await;

    // Invalidate while the first SSE flight is paused after GET /api/worktree.
    invalidate(&h.app);
    h.native.post_get_gate.open();

    let (r1, r2) = tokio::join!(first, second);
    let cat1 = r1.unwrap().expect("SSE flight overtaken by invalidate must retry instead of returning None");
    let cat2 = r2.unwrap().expect("SSE joiner overtaken by invalidate must retry instead of returning None");
    assert_eq!(cat1.trees.len(), 2);
    assert_eq!(cat2.trees.len(), 2);
}
