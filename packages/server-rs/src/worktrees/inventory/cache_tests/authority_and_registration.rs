use super::*;

#[tokio::test]
async fn registered_capture_does_not_wait_for_discovery_and_preserves_inventory_errors() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("registered-capture").await;
    let sibling = h.add_linked("sibling").await;
    h.native.gate.arm();
    let (app, ws) = (h.app.clone(), h.ws.clone());
    let discovery = tokio::spawn(async move { http_read(&app, &ws, ReadMode::Fresh).await });
    h.native.gate.wait_entered().await;

    let proof =
        tokio::time::timeout(Duration::from_secs(10), capture_directory_with_refresh(&h.app, &h.ws, &sibling, true))
            .await
            .expect("registered ownership must finish while refresh is held")
            .unwrap()
            .unwrap();
    assert!(proof.live(&sibling));
    assert_eq!(h.refreshes(), 1);
    assert_eq!(h.gets(), 1);
    h.native.gate.open();
    discovery.await.unwrap().unwrap();

    invalidate(&h.app);
    h.native.fail_worktree.store(true, Ordering::SeqCst);
    let failure = capture_directory_with_refresh(&h.app, &h.ws, &sibling, true).await.err().unwrap();
    assert_eq!(failure.0, Status::BAD_GATEWAY);
    assert_eq!(h.refreshes(), 1, "a failed registration read must not start discovery");
    let foreign = h.root.parent().unwrap().join("foreign");
    std::fs::create_dir(&foreign).unwrap();
    assert!(capture_directory_with_refresh(&h.app, &h.ws, &foreign, true).await.unwrap().is_none());
}

#[tokio::test]
async fn missing_root_registration_retries_through_discovery() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("root-not-registered").await;
    let sibling = h.add_linked("sibling").await;
    h.native.root_unregistered.store(true, Ordering::SeqCst);
    let proof = capture_directory_with_refresh(&h.app, &h.ws, &sibling, true).await.unwrap().unwrap();
    assert!(proof.live(&sibling) && proof.current(&h.app));
    assert_eq!(h.gets(), 2);
    assert_eq!(h.refreshes(), 1);
}

#[tokio::test]
async fn discovery_revokes_issued_authority_when_checkout_is_still_on_disk() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("revoke-registered-proof").await;
    let sibling = h.add_linked("sibling").await;
    let proof = capture_directory_with_refresh(&h.app, &h.ws, &sibling, true).await.unwrap().unwrap();
    assert!(proof.current(&h.app));
    http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert!(proof.current(&h.app), "the first discovery agrees with registered authority");
    h.native.extra.lock().unwrap().clear();
    http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert!(proof.live(&sibling));
    assert!(!proof.current(&h.app));
    assert!(capture_directory_with_refresh(&h.app, &h.ws, &sibling, false).await.unwrap().is_none());
}

#[tokio::test]
async fn git_changes_follow_checkout_registration_and_removal_across_inventory_reads() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("git-change-projection").await;
    http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    let sibling = h.add_linked("sibling").await;
    let changes = || {
        emit_git_changed(&h.app, &sibling, &sibling, &sibling);
        let mut directories = Vec::new();
        while let crate::events::Next::Frame(frame) = h.app.events.pop(&h.events) {
            let event: Value = serde_json::from_str(&frame).unwrap();
            if event["type"] == "workspace.filesChanged" {
                assert_eq!(event["workspaceId"], json!(h.id));
                directories.push(event["changes"][0]["directory"].clone());
            }
        }
        directories
    };

    http_read(&h.app, &h.ws, ReadMode::Registered).await.unwrap();
    assert_eq!(changes(), [json!(sibling)]);
    http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert_eq!(changes(), [json!(sibling)]);
    h.native.extra.lock().unwrap().clear();
    http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert!(changes().is_empty());
}

#[tokio::test]
async fn delayed_discovery_cannot_republish_an_older_registration() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("overtaken-discovery").await;
    h.add_linked("sibling").await;
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let barrier = std::cell::RefCell::new(Some((entered.clone(), release.clone())));
    let (a, w) = (h.app.clone(), h.ws.clone());
    let discovery = tokio::spawn(async move {
        AFTER_NATIVE_LIST.scope(barrier, async { http_read(&a, &w, ReadMode::Fresh).await }).await
    });
    tokio::time::timeout(Duration::from_secs(12), entered.notified()).await.unwrap();
    h.native.extra.lock().unwrap().clear();
    let newest = http_read(&h.app, &h.ws, ReadMode::Registered).await.unwrap();
    assert_eq!(newest.snapshot.catalogue().unwrap().trees.len(), 1);
    release.notify_one();
    let settled = discovery.await.unwrap().unwrap();
    assert_eq!(settled.snapshot.catalogue().unwrap().trees.len(), 1);
    let cached = http_read(&h.app, &h.ws, ReadMode::Validated).await.unwrap();
    assert_eq!(cached.snapshot.catalogue().unwrap().trees.len(), 1);
}

#[tokio::test]
async fn evicting_a_catalogue_does_not_revoke_an_unchanged_authority() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("authority-after-eviction").await;
    let sibling = h.add_linked("sibling").await;
    let proof = capture_directory_with_refresh(&h.app, &h.ws, &sibling, true).await.unwrap().unwrap();
    h.app.linked_events.lock().unwrap().http_entries.remove(&(h.id, HttpLane::Registered));
    http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert!(proof.current(&h.app));
}

#[tokio::test]
async fn pre_dispatch_recheck_falls_back_to_validated_without_refresh_on_miss() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("recheck-validated-fallback").await;
    let sibling = h._dir.0.join("discovered-only");
    git_ok(&h.root, &["worktree", "add", "--quiet", "--detach", sibling.to_str().unwrap()]).await;
    let sibling = dunce::canonicalize(&sibling).unwrap();
    // Native only knows `sibling` after discovery (`POST /api/worktree/refresh`), so the
    // initial `ReadMode::Registered` pass misses while `ReadMode::Validated` succeeds.
    h.native.discover_on_refresh.lock().unwrap().push(sibling.clone());

    let proof = capture_directory_with_refresh(&h.app, &h.ws, &sibling, false)
        .await
        .unwrap()
        .expect("pre-dispatch recheck must fall back to ReadMode::Validated on Registered miss");
    assert!(proof.live(&sibling) && proof.current(&h.app));
    assert_eq!(h.refreshes(), 1);
    // GET 1: cold Registered miss ([root]); GET 2: Validated discovery ([root, sibling])
    // bumps authority revision; GET 3: Registered re-read binds proof to the new authority.
    assert_eq!(h.gets(), 3);

    // When both Registered and a warm Validated snapshot with a live root miss,
    // `refresh_on_miss = false` must NOT trigger a RefreshOnMiss scan.
    let missing = h._dir.0.join("unregistered");
    git_ok(&h.root, &["worktree", "add", "--quiet", "--detach", missing.to_str().unwrap()]).await;
    let missing = dunce::canonicalize(&missing).unwrap();
    let refreshes_before = h.refreshes();
    assert!(capture_directory_with_refresh(&h.app, &h.ws, &missing, false).await.unwrap().is_none());
    assert_eq!(h.refreshes(), refreshes_before, "refresh_on_miss = false must not refresh a live Validated cache");
}

#[tokio::test]
async fn cross_lane_same_fingerprint_observation_does_not_restart_scan() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("same-fingerprint-overtake").await;
    h.add_linked("sibling").await;
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let barrier = std::cell::RefCell::new(Some((entered.clone(), release.clone())));
    let (a, w) = (h.app.clone(), h.ws.clone());
    let discovery = tokio::spawn(async move {
        AFTER_NATIVE_LIST.scope(barrier, async { http_read(&a, &w, ReadMode::Fresh).await }).await
    });
    tokio::time::timeout(Duration::from_secs(12), entered.notified()).await.unwrap();

    // Registered completes with a higher observation and the exact same authority fingerprint.
    let reg = http_read(&h.app, &h.ws, ReadMode::Registered).await.unwrap();
    assert_eq!(reg.snapshot.catalogue().unwrap().trees.len(), 2);
    let gets_before_release = h.gets();
    let refreshes_before_release = h.refreshes();
    let latest_obs_before =
        h.app.linked_events.lock().unwrap().http_authority.get(&h.id).unwrap().latest.as_ref().unwrap().observation;

    release.notify_one();
    let settled = discovery.await.unwrap().unwrap();
    assert_eq!(settled.snapshot.catalogue().unwrap().trees.len(), 2);
    assert_eq!(h.gets(), gets_before_release, "same-fingerprint overtaking must not restart the discovery scan");
    assert_eq!(
        h.refreshes(),
        refreshes_before_release,
        "same-fingerprint overtaking must not repeat native worktree refresh"
    );
    let latest_obs_after =
        h.app.linked_events.lock().unwrap().http_authority.get(&h.id).unwrap().latest.as_ref().unwrap().observation;
    assert_eq!(
        latest_obs_after, latest_obs_before,
        "older same-fingerprint publication must not regress latest observation"
    );
}

#[tokio::test]
async fn forget_removes_and_prevents_http_authority_reinsertion() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("forget-http-authority").await;
    let hit = http_read(&h.app, &h.ws, ReadMode::Validated).await.unwrap();
    assert_eq!(hit.snapshot.catalogue().unwrap().trees.len(), 1);
    assert!(
        h.app.linked_events.lock().unwrap().http_authority.contains_key(&h.id),
        "cold HTTP scan must populate http_authority"
    );

    // Removing the workspace and forgetting it clears http_authority.
    h.app.inner.lock().unwrap().workspaces.retain(|w| w.id != h.id);
    forget(&h.app, h.id);
    assert!(
        !h.app.linked_events.lock().unwrap().http_authority.contains_key(&h.id),
        "forget must remove the workspace's http_authority entry"
    );

    // A late spawned scan obtaining native_list_gate after forget must not re-insert a leaked entry.
    let _gate = super::super::native_list_gate(&h.app, h.id);
    assert!(
        !h.app.linked_events.lock().unwrap().http_authority.contains_key(&h.id),
        "native_list_gate for a forgotten workspace must not leak an http_authority entry"
    );

    // Completing an in-flight scan after workspace removal also prunes any remaining http_authority entry.
    let h2 = Harness::new("forget-http-authority-inflight").await;
    h2.native.gate.arm();
    let (app2, ws2) = (h2.app.clone(), h2.ws.clone());
    let inflight = tokio::spawn(async move { http_read(&app2, &ws2, ReadMode::Fresh).await });
    h2.native.gate.wait_entered().await;
    assert!(
        h2.app.linked_events.lock().unwrap().http_authority.contains_key(&h2.id),
        "in-flight scan must have created http_authority before removal"
    );
    h2.app.inner.lock().unwrap().workspaces.retain(|w| w.id != h2.id);
    h2.native.gate.open();
    let err = match inflight.await.unwrap() {
        Err(err) => err,
        Ok(_) => panic!("removed workspace scan must fail with 404"),
    };
    assert_eq!(err.0, Status::NOT_FOUND);
    assert!(
        !h2.app.linked_events.lock().unwrap().http_authority.contains_key(&h2.id),
        "finishing an in-flight scan for a removed workspace must prune http_authority"
    );
}
