use super::super::{TEST_GIT_PROBE_COUNT, host_git_available};
use super::*;

#[tokio::test]
async fn live_host_git_probe_succeeds_and_respects_cancellation() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-git-probe").await;
    let endpoint = h.app.native.acquire(tokio::time::Instant::now() + Duration::from_secs(5)).await.unwrap();
    let live_principal = Principal(CancellationToken::new());
    let available = tokio::time::timeout(
        Duration::from_secs(10),
        host_git_available(&h.app, &endpoint, &live_principal, &h.ws.id.to_string(), &h.ws),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(available, "host git --version probe should succeed in the test environment");

    let cancelled_token = CancellationToken::new();
    cancelled_token.cancel();
    let cancelled_principal = Principal(cancelled_token);
    let err =
        host_git_available(&h.app, &endpoint, &cancelled_principal, &h.ws.id.to_string(), &h.ws).await.unwrap_err();
    assert_eq!(err.0, Status::UNAUTHORIZED);
}

#[tokio::test]
async fn non_root_session_list_requests_probe_host_git_once_per_request() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-git-probe-dedup").await;
    let root = h.root.to_string_lossy().into_owned();
    let linked = h.linked.to_string_lossy().into_owned();

    let count_probes = |suffix: String| {
        let h = &h;
        async move {
            let probes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let (status, _) = TEST_GIT_PROBE_COUNT.scope(Arc::clone(&probes), h.get(&suffix, true)).await;
            (status, probes.load(std::sync::atomic::Ordering::Relaxed))
        }
    };

    let (status, probes) = count_probes(format!("/api/session?directory={}", enc(&root))).await;
    assert_eq!(status, Status::OK);
    assert_eq!(probes, 0, "exact root directory must not probe host git");

    for suffix in [
        format!("/api/session?directory={}", enc(&linked)),
        format!("/api/session?project=global&directory={}", enc(&linked)),
        format!("/api/session?project=proj_owned&directory={}", enc(&linked)),
        "/api/session?project=proj_owned".to_owned(),
    ] {
        let (status, probes) = count_probes(suffix.clone()).await;
        assert_eq!(status, Status::OK, "{suffix}");
        assert_eq!(probes, 1, "each request must probe host git at most once: {suffix}");
    }
}

#[tokio::test]
async fn host_git_cache_keeps_newer_checkout_proof_for_waiters_and_future_reads() {
    use super::super::HostGitLookup::{Hit, InFlight};

    let cache = Arc::new(super::super::HostGitCache::new(super::super::HOST_GIT_CACHE_TTL));
    let (release, held) = tokio::sync::oneshot::channel();
    let InFlight(first) = cache.get_or_start(move || async move {
        held.await.unwrap();
        Ok(false)
    }) else {
        panic!("cold cache must start a probe");
    };
    let InFlight(second) = cache.get_or_start(|| async { unreachable!("must share the probe") }) else {
        panic!("second reader must join the probe");
    };

    let generation = cache.generation();
    cache.record_available_if_current(generation);
    release.send(()).unwrap();
    assert_eq!(first.await, Some(Ok(true)));
    assert_eq!(second.await, Some(Ok(true)));
    assert!(matches!(cache.get_or_start(|| async { unreachable!() }), Hit(true)));

    cache.invalidate();
    cache.record_available_if_current(generation);
    assert_eq!(cache.cached(), None, "invalidation must fence earlier checkout proofs");
}

#[tokio::test]
async fn host_git_cache_reuses_probe_coalesces_concurrent_callers_and_invalidates() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let cache = Arc::new(super::super::HostGitCache::new(Duration::from_secs(10)));
    let runs = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());

    // 1. Concurrent callers coalesce onto a single probe flight.
    let mut flights = Vec::new();
    for _ in 0..6 {
        let runs = Arc::clone(&runs);
        let entered = Arc::clone(&entered);
        let release = Arc::clone(&release);
        let super::super::HostGitLookup::InFlight(flight) = cache.get_or_start(move || async move {
            runs.fetch_add(1, Ordering::SeqCst);
            entered.notify_one();
            release.notified().await;
            Ok(true)
        }) else {
            panic!("cold cache must start or join a flight");
        };
        flights.push(flight);
    }
    tokio::time::timeout(Duration::from_secs(2), entered.notified()).await.unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 1, "concurrent callers must share one probe");
    release.notify_waiters();
    for flight in flights {
        assert_eq!(flight.await, Some(Ok(true)));
    }
    assert_eq!(cache.cached(), Some(true));
    assert!(matches!(
        cache.get_or_start(|| async { unreachable!("cache hit must not probe") }),
        super::super::HostGitLookup::Hit(true)
    ));
    assert_eq!(runs.load(Ordering::SeqCst), 1);

    // 2. Explicit invalidation clears the cached value and forces a fresh probe.
    cache.invalidate();
    assert_eq!(cache.cached(), None);
    let runs_after = Arc::clone(&runs);
    let super::super::HostGitLookup::InFlight(fresh_flight) = cache.get_or_start(move || async move {
        runs_after.fetch_add(1, Ordering::SeqCst);
        Ok(false)
    }) else {
        panic!("invalidated cache must re-probe");
    };
    assert_eq!(fresh_flight.await, Some(Ok(false)));
    assert_eq!(cache.cached(), Some(false));
    assert_eq!(runs.load(Ordering::SeqCst), 2);

    // 3. Invalidation mid-flight discards stale completion without poisoning the cache.
    cache.invalidate();
    let entered_mid = Arc::new(tokio::sync::Notify::new());
    let release_mid = Arc::new(tokio::sync::Notify::new());
    let entered_probe = Arc::clone(&entered_mid);
    let release_probe = Arc::clone(&release_mid);
    let super::super::HostGitLookup::InFlight(stale_flight) = cache.get_or_start(move || async move {
        entered_probe.notify_one();
        release_probe.notified().await;
        Ok(true)
    }) else {
        panic!("invalidated cache must start a flight");
    };
    tokio::time::timeout(Duration::from_secs(2), entered_mid.notified()).await.unwrap();
    cache.invalidate();
    release_mid.notify_waiters();
    assert_eq!(stale_flight.await, None, "superseded flight must signal retry instead of publishing stale data");
    assert_eq!(cache.cached(), None, "superseded flight must not populate cache");

    // 4. Transient probe errors are never cached.
    let super::super::HostGitLookup::InFlight(err_flight) = cache.get_or_start(|| async { Err(()) }) else {
        panic!("empty cache must start a flight");
    };
    assert_eq!(err_flight.await, Some(Err(())));
    assert_eq!(cache.cached(), None, "transient probe failure must not be cached");

    // 5. Short TTL expiry clears the cache hit.
    let short = Arc::new(super::super::HostGitCache::new(Duration::from_millis(25)));
    let super::super::HostGitLookup::InFlight(short_flight) = short.get_or_start(|| async { Ok(true) }) else {
        panic!("empty short cache must start a flight");
    };
    assert_eq!(short_flight.await, Some(Ok(true)));
    assert_eq!(short.cached(), Some(true));
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(short.cached(), None);

    // 6. A panicked probe cleans up `inflight` via RAII guard so later callers can recover.
    let panic_cache = Arc::new(super::super::HostGitCache::new(Duration::from_secs(10)));
    let super::super::HostGitLookup::InFlight(panicked) = panic_cache.get_or_start(|| async {
        panic!("simulated probe panic");
    }) else {
        panic!("empty panic cache must start a flight");
    };
    assert_eq!(panicked.await, Some(Err(())));
    assert_eq!(panic_cache.cached(), None);
    let super::super::HostGitLookup::InFlight(recovered) = panic_cache.get_or_start(|| async { Ok(true) }) else {
        panic!("inflight slot must be cleared after panic");
    };
    assert_eq!(recovered.await, Some(Ok(true)));
    assert_eq!(panic_cache.cached(), Some(true));
}

#[tokio::test]
async fn live_host_git_probe_caches_spawns_and_invalidation_forces_reprobe() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-git-cache-live").await;
    let endpoint = h.app.native.acquire(tokio::time::Instant::now() + Duration::from_secs(5)).await.unwrap();
    let principal = Principal(CancellationToken::new());
    let ws_id = h.ws.id.to_string();

    super::super::invalidate_host_git_cache();
    let before = super::super::test_host_git_spawn_count();

    let first = host_git_available(&h.app, &endpoint, &principal, &ws_id, &h.ws).await.unwrap();
    let second = host_git_available(&h.app, &endpoint, &principal, &ws_id, &h.ws).await.unwrap();
    assert!(first && second);
    assert_eq!(
        super::super::test_host_git_spawn_count() - before,
        1,
        "repeated host_git_available calls within TTL must reuse cached result without spawning git again"
    );

    super::super::invalidate_host_git_cache();
    let third = host_git_available(&h.app, &endpoint, &principal, &ws_id, &h.ws).await.unwrap();
    assert!(third);
    assert_eq!(
        super::super::test_host_git_spawn_count() - before,
        2,
        "invalidation must force a fresh git --version spawn"
    );
}

#[tokio::test]
async fn cold_project_session_list_avoids_redundant_git_version_and_warms_host_git_cache() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-cold-project-no-git-version").await;

    super::super::invalidate_host_git_cache();
    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws), "inventory cache must start cold");
    let spawns_before = super::super::test_host_git_spawn_count();

    let send_live = |suffix: &str| {
        let app = h.app.clone();
        let uri = format!("{}{suffix}", h.ws.proxy_path);
        async move {
            let mut req = Request::builder().method(Method::GET).uri(uri).body(Body::empty()).unwrap();
            req.extensions_mut().insert(Principal(CancellationToken::new()));
            let resp = match super::super::super::relay(State(app), req).await {
                Ok(resp) => resp,
                Err(err) => err.into_response(),
            };
            resp.status()
        }
    };

    // 1. Cold `GET /api/session?project=proj_owned` proves Git via the fresh worktree scan
    //    without spawning a separate `git --version`, and populates `HOST_GIT_CACHE`.
    assert_eq!(send_live("/api/session?project=proj_owned").await, Status::OK);
    assert_eq!(
        super::super::test_host_git_spawn_count(),
        spawns_before,
        "cold project session list must not spawn a redundant git --version"
    );
    assert_eq!(
        super::super::HOST_GIT_CACHE.cached(),
        Some(true),
        "successful worktree Git probe must warm HOST_GIT_CACHE"
    );

    // 2. If `HOST_GIT_CACHE` is explicitly invalidated while the worktree cache stays warm,
    //    the next project session list still probes live host Git availability.
    let _ = crate::worktrees::linked::http_read(&h.app, &h.ws, crate::worktrees::linked::ReadMode::Validated)
        .await
        .unwrap();
    super::super::invalidate_host_git_cache();
    assert!(crate::worktrees::is_inventory_warm(&h.app, &h.ws));
    assert_eq!(send_live("/api/session?project=proj_owned").await, Status::OK);
    assert_eq!(
        super::super::test_host_git_spawn_count(),
        spawns_before + 1,
        "invalidated HOST_GIT_CACHE with warm worktree snapshot must re-probe live host Git"
    );
}

#[tokio::test]
async fn fallback_non_git_probes_host_git_available_instead_of_returning_fresh_foreign() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-fallback-non-git").await;
    let broken_dir = h._dir.0.join("broken-gitfile");
    std::fs::create_dir_all(&broken_dir).unwrap();
    std::fs::write(broken_dir.join(".git"), "not-a-gitdir-header\n").unwrap();
    let broken_canon = dunce::canonicalize(&broken_dir).unwrap();
    let broken_id = Uuid::new_v4();
    let broken_ws = crate::Workspace {
        id: broken_id,
        request_id: None,
        path: broken_canon.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{broken_id}/instance"),
        binary_id: PathBuf::from("opencode"),
        binary_label: "opencode".into(),
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
        location: json!({"directory": broken_canon}),
        temporary: None,
    };
    h.app.inner.lock().unwrap().workspaces.push(broken_ws.clone());

    super::super::invalidate_host_git_cache();
    let status = crate::worktrees::native_project_with_git_status(&h.app, &broken_ws, "proj_owned").await;
    assert!(
        matches!(status, crate::worktrees::NativeProjectStatus::NeedsHostGitProbe { cached_match: Some(false) }),
        "FallbackNonGit must require host_git_available instead of claiming FreshForeign"
    );

    // Cold project session list against FallbackNonGit must invoke host_git_available (`git --version`),
    // ensuring a broken host Git binary/shim surfaces 503 rather than collapsing into 403.
    crate::worktrees::linked::invalidate_blocking(&h.app);
    super::super::invalidate_host_git_cache();
    let spawns_before = super::super::test_host_git_spawn_count();
    let mut req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session?project=proj_owned", broken_ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(Principal(CancellationToken::new()));
    let resp = match super::super::super::relay(State(h.app.clone()), req).await {
        Ok(resp) => resp,
        Err(err) => err.into_response(),
    };
    assert_eq!(resp.status(), Status::FORBIDDEN);
    assert_eq!(
        super::super::test_host_git_spawn_count(),
        spawns_before + 1,
        "FallbackNonGit with cold HOST_GIT_CACHE must probe host_git_available"
    );
}
