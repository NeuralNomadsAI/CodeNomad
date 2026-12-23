use super::*;

// --- 403-aware backoff: the reset hint rides the fetch error to the monitor's sleep ---

/// A 403 carrying the given rate-limit header.
fn forbidden_403(headers: [(&'static str, String); 1]) -> Response {
    (StatusCode::FORBIDDEN, headers).into_response()
}

/// A 429 carrying the given rate-limit header — the other rate-limit status.
fn too_many_requests_429(headers: [(&'static str, String); 1]) -> Response {
    (StatusCode::TOO_MANY_REQUESTS, headers).into_response()
}

#[test]
fn backoff_sleep_bounds_reset_jitter() {
    assert_eq!(backoff_sleep(None), INTERVAL);
    // A near-term reset never shortens the poll below the regular interval.
    assert_eq!(backoff_sleep(Some(Duration::from_secs(120))), INTERVAL);
    assert_eq!(backoff_sleep(Some(Duration::from_secs(60))), INTERVAL);
    // A far reset is clamped to 3900 s, jittered by less than another 60 s.
    let bounded = backoff_sleep(Some(Duration::from_secs(7200))).as_secs();
    assert!((3900..3960).contains(&bounded), "clamped reset backoff, got {bounded}s");
}

#[tokio::test]
async fn rate_limited_fetch_reports_reset_wait() {
    let client = Client::builder().no_proxy().build().unwrap();
    let now_epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();

    // Flavor 1: `x-ratelimit-reset` epoch seconds — the wait counts down to the reset. Both
    // API endpoints answer 403 so `latest_stable_only` propagates the error (nothing succeeds).
    let reset = (now_epoch + 1800).to_string();
    let latest_reset = reset.clone();
    let routes = Router::new()
        .route(
            "/repos/NeuralNomadsAI/CodeNomad/releases/latest",
            get(async move || forbidden_403([("x-ratelimit-reset", latest_reset.clone())])),
        )
        .route(
            "/repos/NeuralNomadsAI/CodeNomad/releases",
            get(async move || forbidden_403([("x-ratelimit-reset", reset.clone())])),
        );
    let (base, server) = serve(routes).await;
    let error = latest_stable_only(&client, base.clone(), "NeuralNomadsAI/CodeNomad", "1.2.1")
        .await
        .err()
        .expect("rate limited");
    server.abort();
    let wait = error.wait.expect("x-ratelimit-reset hint");
    assert!((1790..=1800).contains(&wait.as_secs()), "wait until reset: {wait:?}");

    // Flavor 2: `retry-after` seconds.
    let routes = Router::new().route(
        "/repos/NeuralNomadsAI/CodeNomad/releases",
        get(|| async { forbidden_403([("retry-after", "45".to_owned())]) }),
    );
    let (base, server) = serve(routes).await;
    let error =
        latest_stable_only(&client, base, "NeuralNomadsAI/CodeNomad", "1.2.1").await.err().expect("rate limited");
    server.abort();
    let wait = error.wait.expect("retry-after hint");
    assert!((44..=45).contains(&wait.as_secs()), "retry-after wait: {wait:?}");

    // Flavor 3: HTTP 429 (not only 403) carries the same reset hint.
    let routes = Router::new().route(
        "/repos/NeuralNomadsAI/CodeNomad/releases",
        get(|| async { too_many_requests_429([("retry-after", "45".to_owned())]) }),
    );
    let (base, server) = serve(routes).await;
    let error =
        latest_stable_only(&client, base, "NeuralNomadsAI/CodeNomad", "1.2.1").await.err().expect("rate limited");
    server.abort();
    let wait = error.wait.expect("retry-after hint");
    assert!((44..=45).contains(&wait.as_secs()), "retry-after wait: {wait:?}");
}

#[tokio::test]
async fn rate_limited_by_tag_probe_carries_the_reset_wait_out_of_the_atom_walk() {
    let client = Client::builder().no_proxy().build().unwrap();
    // The atom walk matches a rune candidate, the installed tag is outside the feed window,
    // and the by-tag API probe answers 403 with a retry-after: the failure must carry the
    // reset hint out of `latest()` so the monitor waits for the reset instead of the fixed
    // interval (the quota-exhaustion scenario).
    let routes = Router::new()
        .route("/NeuralNomadsAI/CodeNomad/releases.atom", get(|| async { ATOM_CANDIDATE_ONLY }))
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261217-aaaaaaaa/latest-rune.json",
            get(|| async { Json(json!({})) }),
        )
        .route(
            "/repos/NeuralNomadsAI/CodeNomad/releases/tags/v0.9.0-dev-20261101-aaaa1111",
            get(|| async { forbidden_403([("retry-after", "45".to_owned())]) }),
        );
    let (routes, hits) = counting(routes);
    let (base, server) = serve(routes).await;
    let error = latest(&client, base, "NeuralNomadsAI/CodeNomad", "v0.9.0-dev-20261101-aaaa1111", "preview")
        .await
        .err()
        .expect("the rate-limited by-tag probe fails the cycle");
    server.abort();
    let wait = error.wait.expect("retry-after hint must ride the failure");
    assert!((44..=45).contains(&wait.as_secs()), "retry-after wait: {wait:?}");
    assert!(hits.load(Ordering::Relaxed) >= 1, "the by-tag route must be hit");
}

#[tokio::test]
async fn rate_limited_by_tag_probe_in_the_compatible_branch_keeps_offers_and_hints_the_wait() {
    let client = Client::builder().no_proxy().build().unwrap();
    // A legacy-only preview primary with a rune compatible candidate, the installed tag
    // outside the window, and a 403-ing by-tag probe: the offers fail non-fatally (Err(())
    // keeps the monitor's previous values) while the reset hint still rides `Offers::wait`.
    const ATOM_COMPATIBLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.3.1-dev-20261216-bbbb2222</id>
  <updated>2026-12-16T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.1-dev-20261216-bbbb2222"/>
  <content type="html">&lt;p&gt;Legacy&lt;/p&gt;</content>
 </entry>
 <entry>
  <id>tag:github.com,2008:Repository/1/v1.3.0-dev-20261215-aaaaaaaa</id>
  <updated>2026-12-15T09:00:00Z</updated>
  <link rel="alternate" type="text/html" href="https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0-dev-20261215-aaaaaaaa"/>
  <content type="html">&lt;p&gt;Rune&lt;/p&gt;</content>
 </entry>
</feed>"#;
    let routes = Router::new()
        .route("/NeuralNomadsAI/CodeNomad/releases.atom", get(|| async { ATOM_COMPATIBLE }))
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.1-dev-20261216-bbbb2222/latest.json",
            get(|| async { Json(json!({})) }),
        )
        .route(
            "/NeuralNomadsAI/CodeNomad/releases/download/v1.3.0-dev-20261215-aaaaaaaa/latest-rune.json",
            get(|| async { Json(json!({})) }),
        )
        .route(
            "/repos/NeuralNomadsAI/CodeNomad/releases/tags/v0.9.0-dev-20261101-aaaa1111",
            get(|| async { forbidden_403([("retry-after", "45".to_owned())]) }),
        );
    let (routes, hits) = counting(routes);
    let (base, server) = serve(routes).await;
    let offers =
        latest(&client, base, "NeuralNomadsAI/CodeNomad", "v0.9.0-dev-20261101-aaaa1111", "preview").await.unwrap();
    server.abort();
    assert_eq!(offers.update, Err(()));
    assert_eq!(offers.rune_update, Err(()));
    let wait = offers.wait.expect("non-fatal probe failure still carries the reset hint");
    assert!((44..=45).contains(&wait.as_secs()), "retry-after wait: {wait:?}");
    assert!(hits.load(Ordering::Relaxed) >= 1, "the by-tag route must be hit");
}

#[tokio::test]
async fn rate_limited_monitor_waits_for_reset_before_next_cycle() {
    let now_epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let reset = (now_epoch + 1800).to_string();
    // Every API-shaped hit is rate limited; the free endpoints miss (no routes registered).
    let routes = Router::new().route(
        "/repos/NeuralNomadsAI/CodeNomad/releases",
        get(async move || forbidden_403([("x-ratelimit-reset", reset.clone())])),
    );
    let (routes, hits) = counting(routes);
    let (base, server) = serve(routes).await;

    let dir = crate::shared::test_dir("monitor-rate-limit");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.yaml"), "server:\n  updateFeed: preview\n").unwrap();
    let binary = dir.join("unavailable");
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        skip: true,
        managed_local: false,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let app = Arc::new(crate::App::new(
        auth,
        0,
        dir.clone(),
        dir.clone(),
        false,
        Settings::new(crate::settings::document::Location::resolve(dir.to_str().unwrap())),
        json!({}),
        crate::opencode::Native::connect(binary.to_str().unwrap()).unwrap(),
        binary.clone(),
        None,
        crate::files::watch::Watches::new(tokio::sync::mpsc::channel(1).0),
    ));
    let stop = CancellationToken::new();
    let monitor = tokio::spawn(run_with_base(app.clone(), stop.clone(), base, "NeuralNomadsAI/CodeNomad".into()));

    // The first failed cycle: wait for the 403 to land.
    tokio::time::timeout(Duration::from_secs(5), async {
        while hits.load(Ordering::Relaxed) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await; // the monitor enters its backoff sleep
    let after_first_cycle = hits.load(Ordering::Relaxed);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(hits.load(Ordering::Relaxed), after_first_cycle, "no busy retry inside the backoff window");
    stop.cancel();
    monitor.await.unwrap();
    server.abort();
    // Windows keeps the settings/native handles inside `dir` open while the
    // app is alive (sharing violation), so release it before cleanup and
    // tolerate a straggler lock instead of failing the run (tests.rs does the
    // same for its temp dirs).
    drop(app);
    let _ = std::fs::remove_dir_all(dir);
}
